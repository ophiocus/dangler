# Hats: work accounts with a boundary

A **hat** is an account that belongs to one line of work, typically a client job: its own tokens, its own browser for
consent, and a set of project folders whose sessions wear it. Entries without a hat wear the implicit **personal**
hat. Dangler keeps them apart: a session wears exactly one hat, and it is served only that hat's entries and the
neutral local tools. A personal session never reaches a work account, a work session never reaches a personal one,
and the boundary holds even when a call names the wrong server.

Shipped 2026-12-04. Code: `config.rs` (the hat, the rules, `admits`), `fleet.rs` (the check in `acquire`, where every
load and call passes), `server.rs` (the session block in `list_servers`, the roots fallback), `hats.rs` (the CLI),
`skills.rs` (hat skills), `oauth.rs` (grants per hat, revocation).

## Configure a hat

```toml
# ~/.dangler/dangler.toml
[hats.work]
label      = "Acme work account me@acme.example"
login_hint = "me@acme.example"                        # children get DANGLER_LOGIN_HINT
browser    = { app = "chrome", profile = "Profile 9" } # `dangler auth --open` starts it by path
state_dir  = "C:/Users/me/.dangler/hats/work"         # every grant and token of the hat lives under it
files_dir  = "D:/Work/_inbound"                       # where the hat's downloads land (DANGLER_FILES_DIR)
scope      = ["D:/Work"]                              # sessions rooted here wear the hat
skill      = "C:/Users/me/.dangler/hats/work/SKILL.md" # the hat's name tag and rules; required
allow      = []                                       # personal entries this hat may still use, on your word

[servers.work-tracker]
url  = "https://tracker.acme.example/mcp"
auth = "oauth"
hat  = "work"
identity = "Acme's task tracker as me@acme.example"

[servers.work-google]
command = "uv"
args = ["run", "--directory", "<repo>/extensions/google", "gws-mcp"]
hat = "work"
skill = "<repo>/extensions/google/SKILL.md"
[servers.work-google.env]
GWS_MCP_SCOPES = "gmail.compose,gmail.readonly,spreadsheets,drive.readonly"

[servers.krita]
command = "uv"
args = ["run", "--directory", "<repo>/extensions/krita", "krita-mcp"]
neutral = true    # a local tool that acts as no account: served in every hat
```

Rules checked when the file loads (a broken file leaves the previous fleet in force, as always):

- `hat` names a `[hats.*]` block; an entry is either `hat` or `neutral`, never both;
- every hat has a `scope`, and no two hats claim the same folder or one inside another;
- `personal` is not a hat name; `browser.app` is `chrome` (the shell's default handler is never used).

## Which hat a session wears

The hat whose `scope` holds the session's project root. The root comes from, in order:

1. `DANGLER_PROJECT_DIR`, an explicit override (tests, other clients, `dangler warm` from a shell);
2. `CLAUDE_PROJECT_DIR`, which Claude Code sets in every stdio MCP server's environment;
3. MCP `roots/list`, asked once on the first call if the client declares roots. Roots are deprecated in the protocol
   (SEP-2577), so this is only a fallback.

No root, or a root outside every scope, is the **personal** hat: the boundary fails closed. `list_servers` starts with
a `session` block (`hat`, `project`, `project_from`), so a session can always see which hat it wears.

## The boundary

| Session wears | Its hat's entries | Other hats' entries | Neutral entries |
| --- | --- | --- | --- |
| a work hat | served | refused, unless the hat `allow`s them | served |
| personal | served | refused | served |

Refused means: `list_servers` shows the entry with `status: "other_hat"`, its hat and the reason, with no tool count;
`search_tools` does not search it; `load_server` and `call_tool` answer with the reason before anything is spawned or
sent. There is no call-time override. An exception is an `allow` line in the hat, written on the operator's word.

## What a hat gives its entries

- **Grants under `state_dir`.** An `auth = "oauth"` entry of a hat keeps its grant at
  `<state_dir>/oauth/<server>.json` instead of `~/.dangler/oauth/`.
- **Its name, folders and login hint.** A stdio child gets `DANGLER_HAT`, `DANGLER_HAT_DIR`, `DANGLER_LOGIN_HINT` and
  `DANGLER_FILES_DIR` (a personal entry gets `DANGLER_HAT=personal`, a neutral one none). They are set after the entry's
  own `env`, so an entry cannot claim another hat. The `google` extension uses them: it fences its per-call accounts by
  hat, keeps a hat entry's token in the hat's folder and writes exports inside `files_dir`
  (`extensions/google/README.md` → "Hats").
- **A skill.** The hat's `skill` is installed like an entry's. A hat without a usable one disables all its entries, so
  the boundary is never served without the rules that explain it.

## Commands

```text
dangler hats [--project <dir>]      every hat: scope, folders, browser, skill, entries; which hat a folder wears
dangler auth <server> --open        consent for a hat's OAuth entry, opened in the hat's browser by path
dangler hat revoke <hat>            what contract end would do (nothing is changed)
dangler hat revoke <hat> --yes      revoke each OAuth grant at its provider (RFC 7009), then delete state_dir
```

`hat revoke --yes` reports every grant it could not revoke (a provider without a revocation endpoint, a stdio entry
whose tokens its own command revokes, e.g. `gws-mcp revoke`) and exits 1 while any is left. It keeps `files_dir`:
returning or deleting work files is the operator's decision. It refuses a `state_dir` that is a drive root, a home
folder or one of their parents.

`dangler warm` loads only the entries of the hat its shell wears; run it with `DANGLER_PROJECT_DIR` set to a folder in
a hat's scope to warm that hat's entries.

## Rules of thumb

- A hat lives in one seat's `dangler.toml`; its tokens never travel between seats.
- A hat's skill and anything naming the client stay outside this repository, which is public: keep them beside the
  config (`~/.dangler/hats/<hat>/`).
- Per-call accounts (the `google` accounts file) carry `hat` too; a work account without one would be personal.
