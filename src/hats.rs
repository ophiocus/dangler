//! Work hats on the command line: `dangler hats` (what each hat is and which hat
//! a project wears), `dangler hat revoke <hat>` (contract end), and the browser
//! that grants consent for a hat's entries (`dangler auth <server> --open`).
//!
//! The boundary itself lives in `config.rs` (`hat_for_project`, `admits`) and is
//! enforced in `fleet.rs` (`acquire`), where every load and call passes.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow};

use crate::config::{BrowserSpec, Config, PERSONAL, Transport};

/// Chrome's standard install path, used when a hat's browser names no `exe`.
fn default_chrome() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
    } else {
        PathBuf::from("google-chrome")
    }
}

/// The command line that opens `url` in the hat's browser: the executable by
/// path and the profile, never the shell's default handler.
pub fn browser_command(b: &BrowserSpec, url: &str) -> (PathBuf, Vec<String>) {
    let exe = b.exe.clone().unwrap_or_else(default_chrome);
    let mut args = Vec::new();
    if let Some(profile) = &b.profile {
        args.push(format!("--profile-directory={profile}"));
    }
    args.push(url.to_string());
    (exe, args)
}

/// Start the hat's browser on `url`, detached.
pub fn open_in(b: &BrowserSpec, url: &str) -> Result<()> {
    let (exe, args) = browser_command(b, url);
    std::process::Command::new(&exe)
        .args(&args)
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    Ok(())
}

/// "Chrome, profile Profile 9" for the operator.
pub fn describe_browser(b: &BrowserSpec) -> String {
    match &b.profile {
        Some(p) => format!("{}, profile {p}", b.app),
        None => b.app.clone(),
    }
}

/// The value after `--name`, if given.
fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// `dangler hats [--project <dir>]`.
pub fn describe(config: &Config) -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let project = flag(&args, "--project")
        .map(|p| (PathBuf::from(p), "--project"))
        .or_else(crate::fleet::project_from_env);
    if config.hats.is_empty() {
        println!("no hats: every entry wears the personal hat");
    }
    for (name, hat) in &config.hats {
        println!(
            "hat {name}: {}",
            hat.label.as_deref().unwrap_or("(no label)")
        );
        for s in &hat.scope {
            println!("  scope      {}", s.display());
        }
        println!("  state_dir  {}", hat.state_dir.display());
        if let Some(f) = &hat.files_dir {
            println!("  files_dir  {}", f.display());
        }
        if let Some(b) = &hat.browser {
            println!("  browser    {}", describe_browser(b));
        }
        match config.hat_skills.get(name) {
            Some(s) => println!("  skill      {s}"),
            None => println!("  skill      MISSING: its entries are disabled"),
        }
        for (server, spec) in config
            .servers
            .iter()
            .filter(|(_, s)| s.hat.as_deref() == Some(name))
        {
            let via = match spec.transport() {
                Ok(Transport::Http { oauth: true, .. }) => {
                    format!("oauth grant {}", config.grant_path(server).display())
                }
                Ok(Transport::Http { .. }) => "http".to_string(),
                Ok(Transport::Stdio { command }) => format!("stdio {command}"),
                Err(e) => format!("{e:#}"),
            };
            println!("  entry      {server} ({via})");
        }
        for a in &hat.allow {
            println!("  allows     {a}");
        }
    }
    let disabled_of_hat: Vec<&String> = config
        .disabled
        .iter()
        .filter(|(_, why)| why.contains("its hat"))
        .map(|(n, _)| n)
        .collect();
    for d in disabled_of_hat {
        println!("disabled   {d}: {}", config.disabled[d]);
    }
    let neutral: Vec<&String> = config
        .servers
        .iter()
        .filter(|(_, s)| s.neutral)
        .map(|(n, _)| n)
        .collect();
    if !neutral.is_empty() {
        println!(
            "neutral (every hat): {}",
            neutral
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    match &project {
        Some((p, from)) => println!(
            "project {} (from {from}) wears the {} hat",
            p.display(),
            config.hat_for_project(Some(p))
        ),
        None => println!(
            "no project given (--project, DANGLER_PROJECT_DIR or CLAUDE_PROJECT_DIR): the {PERSONAL} hat"
        ),
    }
    ExitCode::SUCCESS
}

/// `dangler hat revoke <hat> [--yes]`.
pub async fn command(config: &Config) -> Result<ExitCode> {
    let args: Vec<String> = std::env::args().collect();
    let (Some("revoke"), Some(name)) = (args.get(2).map(String::as_str), args.get(3)) else {
        eprintln!("usage: dangler hat revoke <hat> [--yes]");
        return Ok(ExitCode::FAILURE);
    };
    let hat = config
        .hats
        .get(name)
        .ok_or_else(|| anyhow!("no [hats.{name}] in the config"))?;
    let yes = args.iter().any(|a| a == "--yes");
    let entries: Vec<(&String, &crate::config::ServerSpec)> = config
        .servers
        .iter()
        .filter(|(_, s)| s.hat.as_deref() == Some(name.as_str()))
        .collect();

    if !yes {
        println!("dangler hat revoke {name} would:");
        for (server, spec) in &entries {
            match spec.transport() {
                Ok(Transport::Http { oauth: true, .. }) => {
                    println!(
                        "  revoke '{server}' at its provider ({})",
                        config.grant_path(server).display()
                    )
                }
                _ => println!(
                    "  leave '{server}' to its own command (a stdio entry keeps its own tokens; revoke them before this)"
                ),
            }
        }
        println!("  delete {} and everything in it", hat.state_dir.display());
        if let Some(f) = &hat.files_dir {
            println!(
                "  keep {} (work files: returning or deleting them is the operator's decision)",
                f.display()
            );
        }
        println!("Nothing was changed. Run again with --yes to do it; it cannot be undone.");
        return Ok(ExitCode::SUCCESS);
    }

    let mut unrevoked = 0;
    for (server, spec) in &entries {
        match spec.transport() {
            Ok(Transport::Http { url, oauth: true }) => {
                match crate::oauth::revoke(&url, &config.grant_path(server)).await {
                    Ok(crate::oauth::Revoked::At(endpoint)) => {
                        println!("  {server}: revoked at {endpoint}")
                    }
                    Ok(crate::oauth::Revoked::NoGrant) => println!("  {server}: no grant stored"),
                    Ok(crate::oauth::Revoked::Refused(why)) => {
                        unrevoked += 1;
                        println!("  {server}: NOT revoked: {why}");
                    }
                    Err(e) => {
                        unrevoked += 1;
                        println!("  {server}: NOT revoked: {e:#}");
                    }
                }
            }
            _ => {
                unrevoked += 1;
                println!(
                    "  {server}: stdio entry, its tokens are revoked with its own command (for the google extension: gws-mcp revoke)"
                );
            }
        }
    }
    remove_state_dir(&hat.state_dir)?;
    println!("  deleted {}", hat.state_dir.display());
    if let Some(f) = &hat.files_dir {
        println!(
            "  kept {}: work files are the operator's to return or delete",
            f.display()
        );
    }
    Ok(if unrevoked > 0 {
        println!(
            "{unrevoked} entr{} left for the operator (see above).",
            if unrevoked == 1 { "y" } else { "ies" }
        );
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Delete a hat's state folder, refusing anything that looks like a drive root
/// or a home folder, the two mistakes a typo in `state_dir` could make costly.
fn remove_state_dir(dir: &Path) -> Result<()> {
    let depth = dir.components().count();
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if depth < 3
        || home
            .as_deref()
            .is_some_and(|h| crate::config::path_within(h, dir))
    {
        anyhow::bail!(
            "refusing to delete {}: a hat's state_dir must be a folder of its own, deeper than a drive or home",
            dir.display()
        );
    }
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("deleting {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_opens_chrome_by_path_in_the_hats_profile() {
        let b = BrowserSpec {
            app: "chrome".into(),
            profile: Some("Profile 9".into()),
            exe: None,
        };
        let (exe, args) = browser_command(&b, "https://auth.example.com/authorize?x=1");
        assert_eq!(exe, default_chrome());
        assert_eq!(
            args,
            [
                "--profile-directory=Profile 9",
                "https://auth.example.com/authorize?x=1"
            ]
        );
        let custom = BrowserSpec {
            exe: Some(PathBuf::from("D:/Chrome/chrome.exe")),
            profile: None,
            ..b
        };
        let (exe, args) = browser_command(&custom, "u");
        assert_eq!(exe, PathBuf::from("D:/Chrome/chrome.exe"));
        assert_eq!(args, ["u"]);
    }

    #[test]
    fn a_state_dir_too_close_to_a_root_or_home_is_never_deleted() {
        assert!(remove_state_dir(Path::new("C:/")).is_err());
        assert!(remove_state_dir(Path::new("C:/Users")).is_err());
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
            assert!(remove_state_dir(Path::new(&home)).is_err());
        }
        let d = std::env::temp_dir()
            .join("dangler-hat-revoke-test")
            .join("state");
        std::fs::create_dir_all(d.join("oauth")).unwrap();
        std::fs::write(d.join("oauth").join("x.json"), "{}").unwrap();
        remove_state_dir(&d).unwrap();
        assert!(!d.exists());
        remove_state_dir(&d).unwrap(); // already gone is fine
    }
}
