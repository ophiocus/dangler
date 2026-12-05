//! The upstream face of dangler: a five-meta-tool MCP server over the fleet.
//!
//! Implemented as a manual [`ServerHandler`] (no `#[tool]` macros) because the
//! whole point is that the real tool surface lives downstream and is discovered
//! at runtime — dangler's own schema must stay tiny and static.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, Implementation, JsonObject,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler};
use serde::Deserialize;
use serde_json::json;

use crate::fleet::Fleet;

// Meta-tool names — the single source of truth shared by the advertised tool
// list and the dispatch match below.
const TOOL_LIST_SERVERS: &str = "list_servers";
const TOOL_SEARCH_TOOLS: &str = "search_tools";
const TOOL_LOAD_SERVER: &str = "load_server";
const TOOL_CALL_TOOL: &str = "call_tool";
const TOOL_DROP_SERVER: &str = "drop_server";

/// MCP server handler exposing the meta-tools; all real work delegates to [`Fleet`].
#[derive(Clone)]
pub struct Dangler {
    fleet: Arc<Fleet>,
    /// Whether the client has been asked for its roots (once per session, only
    /// when the environment named no project).
    roots_asked: Arc<AtomicBool>,
}

/// A `file://` root URI as a local path (`file:///D:/Work` → `D:/Work`).
fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::with_capacity(rest.len());
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            bytes.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        bytes.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&bytes).into_owned();
    // "/D:/Work" on Windows: the slash before the drive letter is not part of the path.
    let s = match s.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() => s[1..].to_string(),
        _ => s,
    };
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Arguments for meta-tools addressing one server by name (`load_server`, `drop_server`).
#[derive(Deserialize)]
struct ServerNameArgs {
    name: String,
}

/// Arguments for `search_tools`.
#[derive(Deserialize)]
struct SearchArgs {
    query: String,
}

/// Arguments for `call_tool`: which downstream tool to invoke, and with what.
#[derive(Deserialize)]
struct CallArgs {
    server: String,
    tool: String,
    #[serde(default)]
    arguments: Option<JsonObject>,
}

/// Wrap a `json!` object literal as the `Arc<JsonObject>` a [`Tool`] schema wants.
fn schema(literal: serde_json::Value) -> Arc<JsonObject> {
    Arc::new(
        literal
            .as_object()
            .expect("schema literal is an object")
            .clone(),
    )
}

/// Deserialize meta-tool arguments, mapping failures to an MCP invalid-params error.
fn parse_args<T: for<'de> Deserialize<'de>>(args: Option<JsonObject>) -> Result<T, McpError> {
    serde_json::from_value(serde_json::Value::Object(args.unwrap_or_default()))
        .map_err(|e| McpError::invalid_params(format!("bad arguments: {e}"), None))
}

/// Render a JSON value as a successful text tool result (pretty-printed).
fn text_result(value: serde_json::Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()),
    )])
}

/// Map a fleet error (spawn/handshake/downstream failure) to an MCP internal error.
fn internal_error(e: anyhow::Error) -> McpError {
    McpError::internal_error(format!("{e:#}"), None)
}

impl Dangler {
    pub fn new(fleet: Arc<Fleet>) -> Self {
        Self {
            fleet,
            roots_asked: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The fallback for a client that set no project variable: ask it once for
    /// its roots (MCP `roots/list`) and take the first `file://` one. A client
    /// without the roots capability, a timeout or an error leaves the project
    /// unknown, which is the personal hat: the boundary fails closed.
    ///
    /// Roots are deprecated in the protocol (SEP-2577), so this is only the
    /// fallback behind `CLAUDE_PROJECT_DIR`, kept while clients still answer it.
    #[allow(deprecated)]
    async fn ask_for_roots(&self, ctx: &RequestContext<RoleServer>) {
        if self.fleet.project().is_some() || self.roots_asked.swap(true, Ordering::SeqCst) {
            return;
        }
        let supports = ctx
            .peer
            .peer_info()
            .is_some_and(|info| info.capabilities.roots.is_some());
        if !supports {
            tracing::info!("no project variable and the client declares no roots: personal hat");
            return;
        }
        match tokio::time::timeout(Duration::from_secs(3), ctx.peer.list_roots()).await {
            Ok(Ok(result)) => {
                let project = result.roots.iter().find_map(|r| file_uri_to_path(&r.uri));
                self.fleet.set_project(project.map(|p| (p, "roots/list")));
            }
            Ok(Err(e)) => tracing::warn!(error = %e, "roots/list failed: personal hat"),
            Err(_) => tracing::warn!("roots/list timed out: personal hat"),
        }
    }

    /// The static meta-tool surface — the only schemas an MCP client ever pays for up front.
    fn meta_tools() -> Vec<Tool> {
        vec![
            Tool::new(
                TOOL_LIST_SERVERS,
                "List the configured downstream MCP servers: name, warm/cold status, cached \
                 tool count, the account identity each server acts as, the skill (name tag) \
                 that says when to use it, and setup hints for unprovisioned servers. Entries \
                 listed as disabled carry no skill and are not served until they do. Entries \
                 listed as other_hat belong to another hat (a work account or the personal one) \
                 than this session wears and are refused here; `session` says which hat that is.",
                schema(json!({"type": "object", "properties": {}})),
            ),
            Tool::new(
                TOOL_SEARCH_TOOLS,
                "Search tool names and descriptions across all downstream servers whose \
                 schemas are cached. Servers never loaded are not indexed yet — the result \
                 names them so you can load_server them first.",
                schema(json!({
                    "type": "object",
                    "properties": {"query": {"type": "string", "description": "substring, case-insensitive"}},
                    "required": ["query"]
                })),
            ),
            Tool::new(
                TOOL_LOAD_SERVER,
                "Spawn a downstream server (if cold) and return its full tool schemas. \
                 Use this to see exactly how to call its tools via call_tool.",
                schema(json!({
                    "type": "object",
                    "properties": {"name": {"type": "string", "description": "server name from list_servers"}},
                    "required": ["name"]
                })),
            ),
            Tool::new(
                TOOL_CALL_TOOL,
                "Call a tool on a downstream server (spawns it if cold). 'arguments' must \
                 match the tool's schema as returned by load_server.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "server": {"type": "string"},
                        "tool": {"type": "string"},
                        "arguments": {"type": "object", "description": "arguments for the downstream tool"}
                    },
                    "required": ["server", "tool"]
                })),
            ),
            Tool::new(
                TOOL_DROP_SERVER,
                "Stop a running downstream server and free its process. Its cached schemas \
                 remain searchable.",
                schema(json!({
                    "type": "object",
                    "properties": {"name": {"type": "string"}},
                    "required": ["name"]
                })),
            ),
        ]
    }
}

impl ServerHandler for Dangler {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("dangler", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "dangler fronts a fleet of MCP servers so their schemas don't all load up \
                 front. Discover with list_servers/search_tools, inspect with load_server, \
                 then drive real work with call_tool {server, tool, arguments}. Every server \
                 carries a skill (its name tag) that dangler installs into the client's skills \
                 directory; read that skill before loading the server.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult {
            tools: Self::meta_tools(),
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        tracing::debug!(tool = %request.name, "meta-tool call");
        self.ask_for_roots(&_ctx).await;
        // The config is re-read when it changed; a call naming an unknown entry
        // forces a re-read, so a server added to dangler.toml is found at once.
        match request.name.as_ref() {
            TOOL_LIST_SERVERS | TOOL_SEARCH_TOOLS => self.fleet.refresh(false).await,
            _ => {
                let named = request.arguments.as_ref().and_then(|a| {
                    a.get("server")
                        .or_else(|| a.get("name"))
                        .and_then(|v| v.as_str())
                });
                match named {
                    Some(name) => self.fleet.refresh_for(name).await,
                    None => self.fleet.refresh(false).await,
                }
            }
        }
        match request.name.as_ref() {
            TOOL_LIST_SERVERS => {
                let rows: Vec<_> = self
                    .fleet
                    .statuses()
                    .await
                    .iter()
                    .map(|s| {
                        let status = match (&s.disabled, &s.refused, s.warm) {
                            (Some(_), _, _) => "disabled",
                            (None, Some(_), _) => "other_hat",
                            (None, None, true) => "warm",
                            (None, None, false) => "cold",
                        };
                        // Another hat's entry shows its name, hat and why: no tools, no setup.
                        let hint = s
                            .refused
                            .clone()
                            .or_else(|| s.setup_hint.clone())
                            .or_else(|| s.disabled.clone());
                        json!({
                            "name": s.name,
                            "status": status,
                            "hat": s.hat,
                            "cached_tools": if s.refused.is_some() { None } else { s.cached_tools },
                            "identity": s.identity,
                            "skill": s.skill,
                            "setup_hint": hint,
                        })
                    })
                    .collect();
                let project = self.fleet.project();
                let mut out = json!({
                    "session": {
                        "hat": self.fleet.session_hat(),
                        "project": project.as_ref().map(|(p, _)| p.display().to_string()),
                        "project_from": project.as_ref().map(|(_, from)| *from),
                    },
                    "servers": rows,
                });
                if let Some(e) = self.fleet.reload_error() {
                    out["config_error"] = json!(format!(
                        "dangler.toml did not reload, so the fleet above is the last good one: {e}"
                    ));
                }
                Ok(text_result(out))
            }
            TOOL_SEARCH_TOOLS => {
                let args: SearchArgs = parse_args(request.arguments)?;
                let hits: Vec<_> = self
                    .fleet
                    .search(&args.query)
                    .await
                    .iter()
                    .map(|h| json!({"server": h.server, "tool": h.tool, "description": h.description, "identity": h.identity}))
                    .collect();
                Ok(text_result(json!({
                    "hits": hits,
                    "not_indexed_yet": self.fleet.unindexed().await,
                })))
            }
            TOOL_LOAD_SERVER => {
                let args: ServerNameArgs = parse_args(request.arguments)?;
                let tools = self.fleet.load(&args.name).await.map_err(internal_error)?;
                Ok(text_result(json!({
                    "server": args.name,
                    "identity": self.fleet.identity_of(&args.name),
                    "skill": self.fleet.skill_of(&args.name),
                    "tools": tools,
                })))
            }
            TOOL_CALL_TOOL => {
                let args: CallArgs = parse_args(request.arguments)?;
                self.fleet
                    .call(&args.server, &args.tool, args.arguments)
                    .await
                    .map_err(internal_error)
            }
            TOOL_DROP_SERVER => {
                let args: ServerNameArgs = parse_args(request.arguments)?;
                let was_running = self
                    .fleet
                    .drop_server(&args.name)
                    .await
                    .map_err(internal_error)?;
                Ok(text_result(json!({
                    "server": args.name,
                    "dropped": was_running,
                })))
            }
            other => Err(McpError::invalid_params(
                format!("unknown tool '{other}'"),
                None,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_roots_become_local_paths() {
        assert_eq!(
            file_uri_to_path("file:///D:/Work"),
            Some(PathBuf::from("D:/Work"))
        );
        assert_eq!(
            file_uri_to_path("file:///D:/Work/Client%20A"),
            Some(PathBuf::from("D:/Work/Client A"))
        );
        assert_eq!(
            file_uri_to_path("file:///home/c/work"),
            Some(PathBuf::from("/home/c/work"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/srv/x"),
            Some(PathBuf::from("/srv/x"))
        );
        assert_eq!(
            file_uri_to_path("file:///I:/Oído"),
            Some(PathBuf::from("I:/Oído"))
        );
        assert_eq!(file_uri_to_path("https://example.com/x"), None);
        assert_eq!(file_uri_to_path("file://"), None);
    }
}
