//! Fleet configuration: `dangler.toml` describes every downstream MCP server
//! dangler can front. Unknown keys are rejected so typos surface at startup
//! instead of silently deserializing to defaults.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// Top-level `dangler.toml` shape.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Reap a warm child after this many seconds unused (default 600; 0 = never).
    /// Per-server [`ServerSpec::idle_timeout_secs`] overrides this.
    pub idle_timeout_secs: Option<u64>,
    /// Where first-party extensions live, so `<extensions_dir>/<server>/SKILL.md`
    /// is the default skill of every entry. Defaults to the checkout the running
    /// binary was built in; `DANGLER_EXTENSIONS` overrides both.
    pub extensions_dir: Option<PathBuf>,
    /// Where skills are installed (default `~/.claude/skills`; `DANGLER_SKILLS_DIR` wins).
    pub skills_dir: Option<PathBuf>,
    /// Work hats: accounts that belong to a client job, served only to sessions
    /// rooted in the hat's `scope`. An entry joins one with `hat = "<name>"`;
    /// entries without a `hat` wear the implicit personal hat.
    #[serde(default)]
    pub hats: BTreeMap<String, HatSpec>,
    /// The downstream fleet, keyed by the server name used in every meta-tool.
    #[serde(default)]
    pub servers: BTreeMap<String, ServerSpec>,
    /// Entries removed from `servers` because they carry no usable skill,
    /// with the reason. Filled by `skills::sync`, shown by `list_servers`.
    #[serde(skip)]
    pub disabled: BTreeMap<String, String>,
    /// Server name → installed skill name. Filled by `skills::sync`.
    #[serde(skip)]
    pub skills: BTreeMap<String, String>,
    /// Hat name → installed skill name. Filled by `skills::sync`.
    #[serde(skip)]
    pub hat_skills: BTreeMap<String, String>,
}

/// The name of the hat every entry without `hat` wears. Not a valid `[hats.*]` name.
pub const PERSONAL: &str = "personal";

/// One work hat: who the account is, where its secrets live, which browser
/// grants consent, and which sessions may wear it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HatSpec {
    /// Who the hat is, for `list_servers` (e.g. "Acme work account me@acme.example").
    pub label: Option<String>,
    /// The account a consent screen should open on; handed to children as `DANGLER_LOGIN_HINT`.
    pub login_hint: Option<String>,
    /// The browser that grants consent for this hat's entries (`dangler auth --open`).
    pub browser: Option<BrowserSpec>,
    /// Every credential of the hat lives under this folder: OAuth grants in
    /// `<state_dir>/oauth/`, and whatever token files its stdio entries keep.
    /// Deleting it removes the hat's credentials from this seat.
    pub state_dir: PathBuf,
    /// Where the hat's downloads land; handed to children as `DANGLER_FILES_DIR`.
    pub files_dir: Option<PathBuf>,
    /// Sessions whose project root lies inside one of these folders wear this hat.
    pub scope: Vec<PathBuf>,
    /// The hat's skill: its name tag and the rules every one of its entries follows.
    pub skill: Option<PathBuf>,
    /// Entries of other hats (usually personal ones) this hat's sessions may still use.
    /// Written on the operator's word; there is no call-time override.
    #[serde(default)]
    pub allow: Vec<String>,
}

/// A browser to open a consent URL in, by path, never through the shell's default handler.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserSpec {
    /// Only `chrome` is supported.
    pub app: String,
    /// The Chrome profile directory (e.g. "Profile 9").
    pub profile: Option<String>,
    /// The browser executable; defaults to Chrome's standard install path.
    pub exe: Option<PathBuf>,
}

/// How to reach one downstream MCP server: a stdio child process (`command`)
/// or a streamable-HTTP endpoint (`url`). Exactly one of the two.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSpec {
    /// Executable to spawn (e.g. `npx`, `wsl`, an absolute binary path).
    /// Mutually exclusive with [`ServerSpec::url`].
    pub command: Option<String>,
    /// Streamable-HTTP MCP endpoint, e.g. `https://mcp.example.com/mcp`.
    /// No child process is spawned; dangler is the HTTP client.
    pub url: Option<String>,
    /// Extra HTTP headers for an `url` server (a bearer, an API key).
    /// Prefer [`ServerSpec::header_file`] for anything secret.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// A file of `Header: value` lines merged under `headers`, so a token
    /// stays out of `dangler.toml` exactly as `env_file` keeps env secrets out.
    pub header_file: Option<PathBuf>,
    /// `"oauth"` for an endpoint that answers 401 with an OAuth challenge:
    /// dangler holds the tokens (`~/.dangler/oauth/<server>.json`) and the
    /// operator grants them once with `dangler auth <server>`.
    pub auth: Option<String>,
    /// Arguments passed to `command`.
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment for the child. Remember `WSLENV` when bridging into WSL.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// A dotenv-shaped file of `KEY=VALUE` lines merged into the child's
    /// environment before [`ServerSpec::env`], which wins on a clash.
    ///
    /// This is how a wrapped server's secret stays OUT of `dangler.toml`: the
    /// config references the file, the file holds the value, and neither the
    /// key's value nor the file's contents are ever logged. `#` comments and
    /// blank lines are ignored; surrounding quotes on a value are stripped.
    pub env_file: Option<PathBuf>,
    /// Credential files the child reads once at startup and then keeps in
    /// memory (a token, a key file). When one is created, rewritten or removed,
    /// dangler respawns the idle child on its next call, so a token minted after
    /// dangler started is used without a restart. `env_file`, `header_file` and
    /// an `auth = "oauth"` grant are watched without being listed here. Give
    /// absolute paths; `~` is not expanded.
    #[serde(default)]
    pub watch: Vec<PathBuf>,
    /// Working directory for the child; inherits dangler's when unset.
    pub cwd: Option<PathBuf>,
    /// Per-server idle reap override (seconds; 0 = never reap this server).
    pub idle_timeout_secs: Option<u64>,
    /// Which account/identity this server acts as (e.g. "tecnocratica",
    /// "personal"). Surfaced in list_servers and search_tools so a caller
    /// knows which hat a tool wears *before* invoking it.
    pub identity: Option<String>,
    /// How to provision this server (e.g. "npm run authorize as the
    /// Tecnocrática account"). Shown in list_servers and appended to spawn
    /// failures so an unprovisioned server explains itself.
    pub setup_hint: Option<String>,
    /// The server's skill — its name tag: a `SKILL.md` (or the directory holding
    /// one) whose frontmatter `description` tells a session *when* to reach for
    /// this server, before any schema is loaded. Every entry must have one;
    /// unset means `<--directory>/SKILL.md` for a `uv run`-style command, else
    /// `<extensions_dir>/<server>/SKILL.md`. Installed by dangler at every start.
    pub skill: Option<PathBuf>,
    /// The work hat this entry wears (a `[hats.<name>]` key). Unset: the personal hat.
    pub hat: Option<String>,
    /// A local tool that acts as no account (an editor, a renderer): served in every hat.
    #[serde(default)]
    pub neutral: bool,
}

/// How a server is reached, resolved from the spec once so the fleet does not
/// re-derive it at every touch.
#[derive(Debug, Clone)]
pub enum Transport {
    /// A stdio child process.
    Stdio { command: String },
    /// A streamable-HTTP endpoint, with OAuth when `oauth` is set.
    Http { url: String, oauth: bool },
}

impl ServerSpec {
    /// Stdio or HTTP, with the "exactly one" rule enforced here rather than at
    /// every call site.
    pub fn transport(&self) -> Result<Transport> {
        match (&self.command, &self.url) {
            (Some(_), Some(_)) => anyhow::bail!("set either `command` or `url`, not both"),
            (None, None) => anyhow::bail!("needs a `command` (stdio) or a `url` (HTTP)"),
            (Some(command), None) => Ok(Transport::Stdio {
                command: command.clone(),
            }),
            (None, Some(url)) => Ok(Transport::Http {
                url: url.clone(),
                oauth: self.auth.as_deref() == Some("oauth"),
            }),
        }
    }

    /// Files whose change means a warm child holds stale credentials:
    /// `env_file`, `header_file` and every `watch` entry. (An OAuth grant is
    /// added by the fleet, which knows where dangler stores it.)
    pub fn credential_files(&self) -> Vec<PathBuf> {
        self.env_file
            .iter()
            .chain(self.header_file.iter())
            .chain(self.watch.iter())
            .cloned()
            .collect()
    }

    /// Headers for an HTTP server: `header_file` first, then `headers` on top.
    /// Values are never logged; a missing file fails loudly, naming the file.
    pub fn http_headers(&self) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        if let Some(path) = &self.header_file {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("reading header_file {}", path.display()))?;
            for line in raw.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once(':') {
                    out.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        out.extend(self.headers.clone());
        Ok(out)
    }

    /// The child's extra environment: `env_file` first, then `env` on top.
    ///
    /// A missing or unreadable `env_file` is an error here rather than a silent
    /// spawn without credentials — the failure then names the file, and the
    /// server's `setup_hint` says how to fill it.
    pub fn child_env(&self) -> Result<BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        if let Some(path) = &self.env_file {
            let raw = std::fs::read_to_string(path)
                .with_context(|| format!("reading env_file {}", path.display()))?;
            for line in raw.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let v = v.trim();
                let v = v
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(v);
                out.insert(k.trim().to_string(), v.to_string());
            }
        }
        out.extend(self.env.clone());
        Ok(out)
    }
}

/// Paths compared the way the filesystem does: separators unified, a trailing
/// separator dropped, and (on Windows) case folded.
fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// Whether `child` is `parent` or lies inside it (by whole path components).
pub fn path_within(child: &Path, parent: &Path) -> bool {
    let (c, p) = (norm(child), norm(parent));
    !p.is_empty() && (c == p || c.starts_with(&format!("{p}/")))
}

/// Why a session may not use an entry, or `None` when it may.
#[derive(Debug, Clone, PartialEq)]
pub enum Admission {
    Admitted,
    /// The entry wears another hat than the session; the text says which and why.
    OtherHat(String),
}

impl Config {
    /// Read and parse a config file, with the file path in any error.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
        cfg.validate()
            .with_context(|| format!("checking {}", path.display()))?;
        Ok(cfg)
    }

    /// The rules a parse cannot express: every `hat` names a hat, a hat is not
    /// also neutral, hat names are not `personal`, every hat has a scope, and no
    /// two hats claim the same folder (a session must resolve to exactly one).
    pub fn validate(&self) -> Result<()> {
        for (name, hat) in &self.hats {
            if name == PERSONAL {
                anyhow::bail!(
                    "`{PERSONAL}` is the implicit hat of entries without one; name the hat otherwise"
                );
            }
            if hat.scope.is_empty() {
                anyhow::bail!("hat '{name}' has no `scope`: say which project folders wear it");
            }
            if let Some(b) = &hat.browser
                && b.app != "chrome"
            {
                anyhow::bail!(
                    "hat '{name}': browser app '{}' is not supported (only `chrome`)",
                    b.app
                );
            }
            for unknown in hat.allow.iter().filter(|a| !self.servers.contains_key(*a)) {
                tracing::warn!(hat = %name, entry = %unknown, "`allow` names an entry that is not in the fleet");
            }
        }
        let scopes: Vec<(&String, &PathBuf)> = self
            .hats
            .iter()
            .flat_map(|(n, h)| h.scope.iter().map(move |s| (n, s)))
            .collect();
        for (i, (a, sa)) in scopes.iter().enumerate() {
            for (b, sb) in &scopes[i + 1..] {
                if a != b && (path_within(sa, sb) || path_within(sb, sa)) {
                    anyhow::bail!(
                        "hats '{a}' and '{b}' both claim {} / {}: a session must wear exactly one hat",
                        sa.display(),
                        sb.display()
                    );
                }
            }
        }
        for (server, spec) in &self.servers {
            if let Some(h) = &spec.hat {
                if !self.hats.contains_key(h) {
                    anyhow::bail!(
                        "server '{server}' wears hat '{h}', which no [hats.{h}] block defines"
                    );
                }
                if spec.neutral {
                    anyhow::bail!(
                        "server '{server}' wears hat '{h}' and is `neutral`: an entry is one or the other"
                    );
                }
            }
        }
        Ok(())
    }

    /// The hat a session wears: the hat whose scope holds its project root.
    /// No project, or a project outside every scope, is the personal hat.
    pub fn hat_for_project(&self, project: Option<&Path>) -> String {
        project
            .and_then(|p| {
                self.hats
                    .iter()
                    .find(|(_, h)| h.scope.iter().any(|s| path_within(p, s)))
                    .map(|(n, _)| n.clone())
            })
            .unwrap_or_else(|| PERSONAL.to_string())
    }

    /// The hat an entry wears.
    pub fn hat_of(&self, server: &str) -> Option<String> {
        self.servers
            .get(server)
            .map(|s| s.hat.clone().unwrap_or_else(|| PERSONAL.to_string()))
    }

    /// Whether a session wearing `session_hat` may use `server`. Neutral entries
    /// serve every hat; otherwise the hats must match, unless the session's hat
    /// lists the entry in its `allow`. Unknown entries are left to the caller's
    /// "no server" error.
    pub fn admits(&self, server: &str, session_hat: &str) -> Admission {
        let Some(spec) = self.servers.get(server) else {
            return Admission::Admitted;
        };
        if spec.neutral {
            return Admission::Admitted;
        }
        let entry_hat = spec.hat.as_deref().unwrap_or(PERSONAL);
        if entry_hat == session_hat {
            return Admission::Admitted;
        }
        if self
            .hats
            .get(session_hat)
            .is_some_and(|h| h.allow.iter().any(|a| a == server))
        {
            return Admission::Admitted;
        }
        Admission::OtherHat(format!(
            "'{server}' wears the {entry_hat} hat and this session wears the {session_hat} hat \
             (a session wears the hat whose scope holds its project). Work and personal accounts \
             never mix; an exception is an `allow` line in the hat, written on the operator's word"
        ))
    }

    /// Where dangler keeps an `auth = "oauth"` entry's grant: under its hat's
    /// `state_dir`, else `~/.dangler/oauth/`.
    pub fn grant_path(&self, server: &str) -> PathBuf {
        match self
            .servers
            .get(server)
            .and_then(|s| s.hat.as_ref())
            .and_then(|h| self.hats.get(h))
        {
            Some(hat) => hat.state_dir.join("oauth").join(format!("{server}.json")),
            None => crate::oauth::store_path(server),
        }
    }

    /// The `DANGLER_*` variables a stdio child receives: its hat's name, folders
    /// and login hint, or `DANGLER_HAT=personal` for an entry without a hat.
    /// Neutral entries get none.
    pub fn hat_env(&self, server: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let Some(spec) = self.servers.get(server) else {
            return out;
        };
        if spec.neutral {
            return out;
        }
        match spec
            .hat
            .as_ref()
            .and_then(|h| self.hats.get(h).map(|s| (h, s)))
        {
            Some((name, hat)) => {
                out.insert("DANGLER_HAT".into(), name.clone());
                out.insert(
                    "DANGLER_HAT_DIR".into(),
                    hat.state_dir.display().to_string(),
                );
                if let Some(hint) = &hat.login_hint {
                    out.insert("DANGLER_LOGIN_HINT".into(), hint.clone());
                }
                if let Some(files) = &hat.files_dir {
                    out.insert("DANGLER_FILES_DIR".into(), files.display().to_string());
                }
            }
            None => {
                out.insert("DANGLER_HAT".into(), PERSONAL.into());
            }
        }
        out
    }

    /// `DANGLER_CONFIG` env var, else `./dangler.toml`.
    pub fn default_path() -> PathBuf {
        std::env::var_os("DANGLER_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("dangler.toml"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_stdio_or_http_but_not_both() {
        let cfg: Config = toml::from_str(
            r#"
            [servers.child]
            command = "npx"

            [servers.remote]
            url = "https://mcp.example.com/mcp"
            auth = "oauth"

            [servers.bearer]
            url = "https://mcp.example.com/mcp"

            [servers.both]
            command = "npx"
            url = "https://mcp.example.com/mcp"

            [servers.neither]
            identity = "nobody"
            "#,
        )
        .unwrap();

        assert!(matches!(
            cfg.servers["child"].transport().unwrap(),
            Transport::Stdio { .. }
        ));
        assert!(matches!(
            cfg.servers["remote"].transport().unwrap(),
            Transport::Http { oauth: true, .. }
        ));
        assert!(matches!(
            cfg.servers["bearer"].transport().unwrap(),
            Transport::Http { oauth: false, .. }
        ));
        assert!(
            cfg.servers["both"]
                .transport()
                .unwrap_err()
                .to_string()
                .contains("not both")
        );
        assert!(
            cfg.servers["neither"]
                .transport()
                .unwrap_err()
                .to_string()
                .contains("`url`")
        );
    }

    #[test]
    fn header_file_is_merged_under_the_inline_headers() {
        let dir = std::env::temp_dir().join("dangler-header-file-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("headers");
        std::fs::write(
            &path,
            "# bus token\nAuthorization: Bearer abc123\nX-Kept: from-file\n",
        )
        .unwrap();

        let cfg: Config = toml::from_str(&format!(
            r#"
            [servers.remote]
            url = "https://mcp.example.com/mcp"
            header_file = "{}"
            [servers.remote.headers]
            X-Kept = "from-config"
            "#,
            path.display().to_string().replace('\\', "/")
        ))
        .unwrap();

        let h = cfg.servers["remote"].http_headers().unwrap();
        assert_eq!(h["Authorization"], "Bearer abc123");
        assert_eq!(h["X-Kept"], "from-config");
    }

    #[test]
    fn env_file_is_merged_under_the_inline_env() {
        let dir = std::env::temp_dir().join("dangler-env-file-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("creds");
        std::fs::write(
            &path,
            "# a comment\n\nSECRET=mongodb://host/db\nQUOTED=\"with spaces\"\nOVERRIDDEN=from-file\n",
        )
        .unwrap();

        let cfg: Config = toml::from_str(&format!(
            r#"
            [servers.alpha]
            command = "npx"
            env_file = "{}"
            [servers.alpha.env]
            OVERRIDDEN = "from-config"
            "#,
            path.display().to_string().replace('\\', "/")
        ))
        .unwrap();

        let env = cfg.servers["alpha"].child_env().unwrap();
        assert_eq!(env["SECRET"], "mongodb://host/db");
        assert_eq!(env["QUOTED"], "with spaces");
        // the inline map wins, so a config can override one key of a shared file
        assert_eq!(env["OVERRIDDEN"], "from-config");
        assert!(!env.contains_key("# a comment"));
    }

    #[test]
    fn missing_env_file_names_the_file() {
        let cfg: Config = toml::from_str(
            r#"
            [servers.alpha]
            command = "npx"
            env_file = "/no/such/credentials"
            "#,
        )
        .unwrap();
        let err = cfg.servers["alpha"].child_env().unwrap_err().to_string();
        assert!(err.contains("credentials"), "{err}");
    }

    #[test]
    fn parses_full_server_spec() {
        let cfg: Config = toml::from_str(
            r#"
            [servers.alpha]
            command = "npx"
            args = ["-y", "some-mcp-server"]
            cwd = "/tmp"
            identity = "tecnocratica"
            setup_hint = "run npm run authorize as the right account"
            [servers.alpha.env]
            FOO = "bar"

            [servers.beta]
            command = "beta.exe"
            idle_timeout_secs = 0
            "#,
        )
        .unwrap();
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.servers["beta"].idle_timeout_secs, Some(0));
        assert_eq!(cfg.servers["alpha"].idle_timeout_secs, None);
        assert_eq!(cfg.idle_timeout_secs, None);
        let alpha = &cfg.servers["alpha"];
        assert_eq!(alpha.command.as_deref(), Some("npx"));
        assert_eq!(alpha.args, vec!["-y", "some-mcp-server"]);
        assert_eq!(alpha.env["FOO"], "bar");
        assert_eq!(alpha.identity.as_deref(), Some("tecnocratica"));
        assert!(alpha.setup_hint.as_deref().unwrap().contains("authorize"));
        assert!(cfg.servers["beta"].identity.is_none());
        assert_eq!(alpha.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
        let beta = &cfg.servers["beta"];
        assert!(beta.args.is_empty() && beta.env.is_empty() && beta.cwd.is_none());
    }

    #[test]
    fn credential_files_are_env_file_header_file_and_watch() {
        let cfg: Config = toml::from_str(
            r#"
            [servers.mail]
            command = "uv"
            env_file = "/s/env"
            watch = ["/s/token.json", "/s/key"]

            [servers.plain]
            command = "uv"
            "#,
        )
        .unwrap();
        let files: Vec<String> = cfg.servers["mail"]
            .credential_files()
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        assert_eq!(files, ["/s/env", "/s/token.json", "/s/key"]);
        assert!(cfg.servers["plain"].credential_files().is_empty());
    }

    const HATS: &str = r#"
        [hats.work]
        label = "Work account w@example.com"
        login_hint = "w@example.com"
        browser = { app = "chrome", profile = "Profile 9" }
        state_dir = "C:/s/hats/work"
        files_dir = "C:/Work/_inbound"
        scope = ["C:/Work", "D:/Clients/Work"]
        allow = ["shared"]

        [servers.work-mail]
        command = "uv"
        hat = "work"

        [servers.work-bench]
        url = "https://bench.example.com/mcp"
        auth = "oauth"
        hat = "work"

        [servers.mail]
        command = "uv"

        [servers.bus]
        url = "https://bus.example.com/mcp"
        auth = "oauth"

        [servers.shared]
        command = "uv"

        [servers.editor]
        command = "editor.exe"
        neutral = true
    "#;

    fn hats() -> Config {
        let cfg: Config = toml::from_str(HATS).unwrap();
        cfg.validate().unwrap();
        cfg
    }

    #[test]
    fn a_session_wears_the_hat_whose_scope_holds_its_project() {
        let cfg = hats();
        let hat = |p: &str| cfg.hat_for_project(Some(Path::new(p)));
        assert_eq!(hat("C:/Work"), "work");
        assert_eq!(hat("C:/Work/campaigns/a"), "work");
        assert_eq!(hat("D:/Clients/Work/x"), "work");
        assert_eq!(
            hat("C:/Workshop"),
            PERSONAL,
            "a sibling sharing a prefix is not inside"
        );
        assert_eq!(hat("C:/Other"), PERSONAL);
        assert_eq!(
            cfg.hat_for_project(None),
            PERSONAL,
            "an unknown project is personal"
        );
        if cfg!(windows) {
            assert_eq!(
                hat(r"c:\work\Notes"),
                "work",
                "Windows paths fold case and separators"
            );
        }
    }

    #[test]
    fn the_boundary_table_holds_case_by_case() {
        let cfg = hats();
        let ok = |s: &str, h: &str| cfg.admits(s, h) == Admission::Admitted;
        // a work session: its own entries, neutral ones, and what its hat allows
        assert!(ok("work-mail", "work"));
        assert!(ok("work-bench", "work"));
        assert!(ok("editor", "work"));
        assert!(ok("shared", "work"), "allowed by the hat");
        assert!(!ok("mail", "work"));
        assert!(!ok("bus", "work"));
        // a personal session: personal and neutral entries, never the hat's
        assert!(ok("mail", PERSONAL));
        assert!(ok("bus", PERSONAL));
        assert!(ok("shared", PERSONAL));
        assert!(ok("editor", PERSONAL));
        assert!(!ok("work-mail", PERSONAL));
        assert!(!ok("work-bench", PERSONAL));
        // the refusal says which hats and why
        match cfg.admits("mail", "work") {
            Admission::OtherHat(why) => {
                assert!(
                    why.contains("personal hat") && why.contains("work hat"),
                    "{why}"
                )
            }
            Admission::Admitted => panic!("mail admitted to a work session"),
        }
    }

    #[test]
    fn a_hat_keeps_its_grants_and_tells_its_children() {
        let cfg = hats();
        assert_eq!(
            cfg.grant_path("work-bench"),
            Path::new("C:/s/hats/work")
                .join("oauth")
                .join("work-bench.json")
        );
        assert_eq!(cfg.grant_path("bus"), crate::oauth::store_path("bus"));

        let env = cfg.hat_env("work-mail");
        assert_eq!(env["DANGLER_HAT"], "work");
        assert_eq!(env["DANGLER_HAT_DIR"], "C:/s/hats/work");
        assert_eq!(env["DANGLER_LOGIN_HINT"], "w@example.com");
        assert_eq!(env["DANGLER_FILES_DIR"], "C:/Work/_inbound");
        assert_eq!(cfg.hat_env("mail")["DANGLER_HAT"], PERSONAL);
        assert!(
            cfg.hat_env("editor").is_empty(),
            "neutral tools wear no hat"
        );
        assert_eq!(cfg.hat_of("work-mail").as_deref(), Some("work"));
        assert_eq!(cfg.hat_of("mail").as_deref(), Some(PERSONAL));
    }

    #[test]
    fn hat_rules_a_parse_cannot_express_are_refused() {
        let bad = |extra: &str| {
            let cfg: Config = toml::from_str(&format!("{HATS}\n{extra}")).unwrap();
            cfg.validate().unwrap_err().to_string()
        };
        assert!(bad("[servers.x]\ncommand = \"x\"\nhat = \"nope\"").contains("no [hats.nope]"));
        assert!(
            bad("[servers.x]\ncommand = \"x\"\nhat = \"work\"\nneutral = true")
                .contains("one or the other")
        );
        assert!(
            bad("[hats.other]\nstate_dir = \"C:/s/o\"\nscope = [\"C:/Work/sub\"]")
                .contains("exactly one hat")
        );
        assert!(bad("[hats.empty]\nstate_dir = \"C:/s/e\"\nscope = []").contains("no `scope`"));
        assert!(
            bad("[hats.personal]\nstate_dir = \"C:/s/p\"\nscope = [\"C:/P\"]")
                .contains("implicit hat")
        );
        assert!(
            bad("[hats.ff]\nstate_dir = \"C:/s/f\"\nscope = [\"C:/F\"]\nbrowser = { app = \"edge\" }")
                .contains("not supported")
        );
    }

    #[test]
    fn empty_config_is_valid() {
        let cfg: Config = toml::from_str("").unwrap();
        assert!(cfg.servers.is_empty());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        // Catches config typos (e.g. `idle_timeout_sec`) at startup.
        assert!(toml::from_str::<Config>("idle_timeout_sec = 60").is_err());
        assert!(
            toml::from_str::<Config>(
                r#"
                [servers.x]
                command = "npx"
                arg = ["typo"]
                "#
            )
            .is_err()
        );
    }
}
