//! OAuth for HTTP downstream servers: dangler holds the tokens, the operator
//! grants them once.
//!
//! An MCP endpoint that answers `401` with a `WWW-Authenticate` challenge wants
//! OAuth 2.1 — discovery, dynamic client registration, authorization code with
//! PKCE, refresh. The library does that dance; this module owns the two things
//! it cannot: **where the tokens live** and **how the operator says yes**.
//!
//! Tokens go to `~/.dangler/oauth/<server>.json` (under the hat's `state_dir` for
//! an entry that wears a hat, see `Config::grant_path`), alongside the fleet config and
//! outside every repo, so the same rule as `env_file` holds: a credential is
//! referenced, never inline, and never printed. Consent happens in the
//! operator's browser against a loopback redirect — `dangler auth <server>` —
//! because an authorization code is theirs to grant, not a thing a session may
//! mint for itself.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use rmcp::transport::auth::{
    AuthClient, AuthError, AuthorizationManager, CredentialStore, OAuthState, OAuthTokenResponse,
    StoredCredentials,
};
use serde::{Deserialize, Serialize};

/// The loopback port the authorization code comes back on. Registered with the
/// provider as the redirect URI, so it has to be stable across runs.
const CALLBACK_PORT: u16 = 8899;

/// The client name sent to dynamic registration. Kaggle echoes it back as the client id and its authorize endpoint
/// refuses an id under 8 characters ("ClientId too small: dangler", 2026-11-09), so it is not the bare crate name.
const CLIENT_NAME: &str = "dangler-mcp";

/// What we persist between runs: the dynamically-registered client id and the
/// token response (access + refresh). Never logged, never echoed.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    client_id: String,
    token: serde_json::Value,
    /// The URL discovery ran against when the grant was made (see [`start`]); a
    /// refresh discovers against the same one. Absent in grants made before
    /// 2026-12-04, which used the issuer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    /// When the provider issued `token` (seconds since the epoch), so an expired
    /// access token is refreshed instead of sent. Grants written before
    /// 2026-12-05 lack it; the file's modification time stands in for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    received_at: Option<u64>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// The grant file as rmcp's credential store. rmcp reads it before each request,
/// refreshes an access token that has expired (by `received_at` + `expires_in`)
/// and saves the refreshed one back here, so the grant on disk is always the
/// latest: a provider that rotates refresh tokens does not strand it.
///
/// Why a store and not `OAuthState::set_credentials`: that call stamps the
/// restored token as received *now*, so a token issued an hour ago passes as
/// fresh, is sent, and the server answers 401 ("Auth required", 2026-12-05 on a
/// provider with one-hour access tokens).
struct GrantFile {
    path: PathBuf,
}

impl GrantFile {
    fn read(&self) -> std::result::Result<Option<Stored>, AuthError> {
        let raw = match std::fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(AuthError::InternalError(format!(
                    "reading {}: {e}",
                    self.path.display()
                )));
            }
        };
        let mut stored: Stored = serde_json::from_str(&raw).map_err(|e| {
            AuthError::InternalError(format!("parsing {}: {e}", self.path.display()))
        })?;
        if stored.received_at.is_none() {
            stored.received_at = std::fs::metadata(&self.path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
        }
        Ok(Some(stored))
    }

    fn write(&self, stored: &Stored) -> std::result::Result<(), AuthError> {
        let io = |e: std::io::Error| {
            AuthError::InternalError(format!("writing {}: {e}", self.path.display()))
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let bytes = serde_json::to_vec_pretty(stored)
            .map_err(|e| AuthError::InternalError(e.to_string()))?;
        // Write beside, then rename over: a crash mid-write never leaves half a grant.
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(io)?;
        std::fs::rename(&tmp, &self.path).map_err(io)?;
        restrict(&self.path);
        Ok(())
    }
}

#[async_trait::async_trait]
impl CredentialStore for GrantFile {
    async fn load(&self) -> std::result::Result<Option<StoredCredentials>, AuthError> {
        let Some(stored) = self.read()? else {
            return Ok(None);
        };
        // The token response's own `scope`, space-separated (RFC 6749 §5.1).
        let scopes: Vec<String> = stored
            .token
            .get("scope")
            .and_then(|v| v.as_str())
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        let token: OAuthTokenResponse = serde_json::from_value(stored.token).map_err(|e| {
            AuthError::InternalError(format!("stored token is not an OAuth token response: {e}"))
        })?;
        Ok(Some(StoredCredentials::new(
            stored.client_id,
            Some(token),
            scopes,
            stored.received_at,
        )))
    }

    async fn save(&self, credentials: StoredCredentials) -> std::result::Result<(), AuthError> {
        let base = self.read()?.and_then(|s| s.base);
        let Some(token) = credentials.token_response else {
            return Ok(());
        };
        self.write(&Stored {
            client_id: credentials.client_id,
            token: serde_json::to_value(token)
                .map_err(|e| AuthError::InternalError(e.to_string()))?,
            base,
            received_at: credentials.token_received_at.or_else(|| Some(now_secs())),
        })
    }

    /// rmcp clears a grant the server has rejected for good. The file stays, so
    /// `dangler auth` can replace it and `dangler hat revoke` can still revoke it.
    async fn clear(&self) -> std::result::Result<(), AuthError> {
        Ok(())
    }
}

/// Start an authorization against `base`: discovery, dynamic registration, PKCE.
async fn start(base: &str, scopes: &[&str], redirect: &str) -> Result<OAuthState> {
    let mut state = OAuthState::new(base, None)
        .await
        .map_err(|e| anyhow!("OAuth discovery at {base}: {e}"))?;
    state
        .start_authorization(scopes, redirect, Some(CLIENT_NAME))
        .await
        .map_err(|e| anyhow!("registering dangler at {base}: {e}"))?;
    Ok(state)
}

/// `~/.dangler/oauth/<server>.json`.
pub fn store_path(server: &str) -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".dangler")
        .join("oauth")
        .join(format!("{server}.json"))
}

/// An HTTP client that carries (and refreshes) the stored bearer.
///
/// `path` is where the grant lives: [`store_path`] for a personal entry, under
/// the hat's `state_dir` for a work entry (`Config::grant_path` decides).
/// Fails with the exact command to run when nothing is stored yet — the same
/// contract as a missing `env_file`: explain, name the fix, do not half-start.
pub async fn client(
    server: &str,
    url: &str,
    path: &std::path::Path,
) -> Result<AuthClient<reqwest::Client>> {
    let store = GrantFile {
        path: path.to_path_buf(),
    };
    let stored = store
        .read()
        .map_err(|e| anyhow!("{e}"))?
        .ok_or_else(|| anyhow!("'{server}' has no OAuth grant yet — run: dangler auth {server}"))?;
    let base = match stored.base {
        Some(b) => b,
        None => authorization_server(url).await?,
    };
    let mut manager = AuthorizationManager::new(base.as_str())
        .await
        .map_err(|e| anyhow!("OAuth discovery for '{server}': {e}"))?;
    manager.set_credential_store(store);
    if !manager
        .initialize_from_store()
        .await
        .map_err(|e| anyhow!("restoring the '{server}' grant: {e}"))?
    {
        bail!("'{server}': the stored grant holds no token — run: dangler auth {server}");
    }
    Ok(AuthClient::new(reqwest::Client::default(), manager))
}

/// Which authorization server guards this resource (RFC 9728).
///
/// The MCP endpoint and the authorization server are different hosts as often
/// as not — OpenArt's resource is `mcp.openart.ai` while its OAuth lives on
/// `openart.ai` — and discovery run against the resource host looks for
/// `/register` there and fails. The protected-resource document is the pointer,
/// so read it first and discover against what it names.
async fn authorization_server(resource: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(resource).with_context(|| format!("parsing {resource}"))?;
    let well_known = format!(
        "{}://{}/.well-known/oauth-protected-resource{}",
        parsed.scheme(),
        parsed.host_str().unwrap_or_default(),
        parsed.path()
    );
    // A failure here is worth saying out loud: silently falling back to the
    // resource host is how discovery ends up asking the wrong server to register.
    let doc: serde_json::Value = match reqwest::get(&well_known).await {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
        Ok(r) => {
            eprintln!(
                "protected-resource metadata at {well_known}: HTTP {}",
                r.status()
            );
            serde_json::Value::Null
        }
        Err(e) => {
            eprintln!("protected-resource metadata at {well_known}: {e}");
            serde_json::Value::Null
        }
    };
    Ok(doc
        .get("authorization_servers")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "{}://{}",
                parsed.scheme(),
                parsed.host_str().unwrap_or_default()
            )
        }))
}

/// The one interactive step: register, open consent in the operator's browser,
/// catch the code on loopback, exchange it, and persist the grant at `path`.
/// `on_url` runs once the consent URL is known (after it is printed): `dangler
/// auth --open` uses it to start the hat's browser by path.
pub async fn authorize(
    server: &str,
    url: &str,
    scopes: &[&str],
    path: &std::path::Path,
    on_url: impl FnOnce(&str),
) -> Result<()> {
    let redirect = format!("http://127.0.0.1:{CALLBACK_PORT}/callback");
    // rmcp discovers from the MCP endpoint itself (RFC 9728: the WWW-Authenticate
    // pointer, then the .well-known paths, the root form included) and checks the
    // resource the metadata names against it, so the endpoint is the right base.
    // A server that publishes its metadata only at the root and names its MCP
    // path as the resource fails that check when discovery runs against the
    // issuer ("resource mismatch", 2026-12-04). The issuer stays the fallback for
    // servers that worked that way before.
    let (state, base) =
        match start(url, scopes, &redirect).await {
            Ok(state) => (state, url.to_string()),
            Err(at_resource) => {
                let issuer = authorization_server(url).await?;
                eprintln!(
                    "discovery at the endpoint failed ({at_resource:#}); trying the issuer {issuer}"
                );
                let state = start(&issuer, scopes, &redirect).await.map_err(|at_issuer| {
                anyhow!("registering dangler with '{server}': {at_resource:#}; then {at_issuer:#}")
            })?;
                (state, issuer)
            }
        };
    let mut state = state;
    eprintln!("authorization for '{server}' discovered at {base}");

    let auth_url = match &state {
        OAuthState::Session(session) => session.get_authorization_url().to_string(),
        _ => bail!("'{server}': authorization did not start"),
    };
    println!("\nOpen this URL and approve dangler for '{server}':\n\n{auth_url}\n");
    println!("Waiting for the redirect on {redirect} …");
    on_url(&auth_url);

    let (code, csrf) = wait_for_code()?;
    state
        .handle_callback(&code, &csrf)
        .await
        .map_err(|e| anyhow!("exchanging the authorization code: {e}"))?;

    let (client_id, token) = state
        .get_credentials()
        .await
        .map_err(|e| anyhow!("reading the granted credentials: {e}"))?;
    let token = token.ok_or_else(|| anyhow!("'{server}' granted no token"))?;

    std::fs::create_dir_all(path.parent().expect("store path has a parent"))?;
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&Stored {
            client_id,
            token: serde_json::to_value(token)?,
            base: Some(base),
            received_at: Some(now_secs()),
        })?,
    )?;
    restrict(path);
    println!(
        "granted — token stored at {} (value not shown)",
        path.display()
    );
    Ok(())
}

/// Block on loopback for the provider's redirect, and answer the browser.
fn wait_for_code() -> Result<(String, String)> {
    let listener = TcpListener::bind(("127.0.0.1", CALLBACK_PORT)).with_context(|| {
        format!("listening on 127.0.0.1:{CALLBACK_PORT} for the OAuth redirect")
    })?;
    let (mut stream, _) = listener.accept()?;
    let mut line = String::new();
    BufReader::new(stream.try_clone()?).read_line(&mut line)?;
    // "GET /callback?code=…&state=… HTTP/1.1"
    let target = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let mut code = None;
    let mut csrf = None;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("code", v)) => code = Some(urldecode(v)),
            Some(("state", v)) => csrf = Some(urldecode(v)),
            Some(("error", v)) => bail!("the provider refused: {}", urldecode(v)),
            _ => {}
        }
    }
    let body = "<!doctype html><meta charset=utf8><title>dangler</title>\
                <body style=\"font:16px system-ui;padding:3rem\">Granted. You can close this tab.";
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    Ok((
        code.ok_or_else(|| anyhow!("the redirect carried no authorization code"))?,
        csrf.unwrap_or_default(),
    ))
}

/// Percent-decoding, enough for an authorization code and a CSRF token.
fn urldecode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What `revoke` managed for one grant.
#[derive(Debug)]
pub enum Revoked {
    /// The provider accepted the revocation at this endpoint.
    At(String),
    /// No grant is stored, so there is nothing to revoke.
    NoGrant,
    /// The provider publishes no revocation endpoint (or refused); the reason is
    /// for the operator, who revokes the app in the provider's own settings.
    Refused(String),
}

/// Revoke a stored grant at its provider (RFC 7009), refresh token first. The
/// stored file is left in place; the caller deletes it (with the hat's folder).
pub async fn revoke(url: &str, path: &std::path::Path) -> Result<Revoked> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Ok(Revoked::NoGrant);
    };
    let stored: Stored =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    let issuer = authorization_server(url).await?;
    let base = issuer.trim_end_matches('/');
    let mut endpoint = None;
    for doc in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    ] {
        if let Ok(r) = reqwest::get(format!("{base}{doc}")).await
            && r.status().is_success()
            && let Ok(meta) = r.json::<serde_json::Value>().await
            && let Some(e) = meta.get("revocation_endpoint").and_then(|v| v.as_str())
        {
            endpoint = Some(e.to_string());
            break;
        }
    }
    let Some(endpoint) = endpoint else {
        return Ok(Revoked::Refused(format!(
            "{issuer} publishes no revocation endpoint: remove the app in the provider's own settings"
        )));
    };
    let (token, hint) = match (
        stored.token.get("refresh_token").and_then(|v| v.as_str()),
        stored.token.get("access_token").and_then(|v| v.as_str()),
    ) {
        (Some(t), _) => (t, "refresh_token"),
        (None, Some(t)) => (t, "access_token"),
        (None, None) => {
            return Ok(Revoked::Refused("the stored grant holds no token".into()));
        }
    };
    let body = format!(
        "token={}&token_type_hint={hint}&client_id={}",
        form_encode(token),
        form_encode(&stored.client_id)
    );
    let response = reqwest::Client::new()
        .post(&endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .with_context(|| format!("posting to {endpoint}"))?;
    Ok(if response.status().is_success() {
        Revoked::At(endpoint)
    } else {
        Revoked::Refused(format!("{endpoint} answered HTTP {}", response.status()))
    })
}

/// `application/x-www-form-urlencoded` for one value: unreserved bytes as is, the rest as `%XX`.
fn form_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Owner-only where the platform has a mode bit; a no-op on Windows, where the
/// per-user profile directory is the boundary.
fn restrict(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_values_are_percent_encoded() {
        assert_eq!(form_encode("a.b-c_d~e"), "a.b-c_d~e");
        assert_eq!(form_encode("1//0g+x=y&z"), "1%2F%2F0g%2Bx%3Dy%26z");
        assert_eq!(form_encode("dangler mcp"), "dangler%20mcp");
    }

    const TOKEN: &str = r#"{"access_token":"a1","token_type":"bearer","expires_in":3600,"refresh_token":"r1","scope":"read app:write"}"#;

    #[tokio::test]
    async fn the_grant_file_keeps_when_a_token_was_issued() {
        let dir = std::env::temp_dir().join(format!("dangler-grant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("g.json");
        // A grant written before `received_at` existed: the file's time stands in.
        std::fs::write(
            &path,
            format!(r#"{{"client_id":"c1","token":{TOKEN},"base":"https://x.example/mcp"}}"#),
        )
        .unwrap();
        let store = GrantFile { path: path.clone() };
        let creds = store.load().await.unwrap().unwrap();
        let mtime = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(creds.token_received_at, Some(mtime));
        assert_eq!(creds.client_id, "c1");
        assert_eq!(creds.granted_scopes, ["read", "app:write"]);

        // A refresh rmcp saves keeps the base and records when the new token came.
        let refreshed: OAuthTokenResponse =
            serde_json::from_str(&TOKEN.replace("a1", "a2")).unwrap();
        store
            .save(StoredCredentials::new(
                "c1".into(),
                Some(refreshed),
                vec![],
                Some(1_800_000_000),
            ))
            .await
            .unwrap();
        let back: Stored = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back.base.as_deref(), Some("https://x.example/mcp"));
        assert_eq!(back.received_at, Some(1_800_000_000));
        assert_eq!(back.token["access_token"], "a2");
        assert!(!path.with_extension("json.tmp").exists());

        // clear() leaves the file for `dangler auth` and `hat revoke`.
        store.clear().await.unwrap();
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn revoking_nothing_stored_is_no_grant() {
        let path = std::env::temp_dir().join("dangler-no-such-grant.json");
        let _ = std::fs::remove_file(&path);
        assert!(matches!(
            revoke("https://mcp.example.invalid/mcp", &path)
                .await
                .unwrap(),
            Revoked::NoGrant
        ));
    }
}
