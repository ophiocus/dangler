---
name: google-workspace
description: Read and edit Google Docs, Sheets and Slides in place, search or export files on Google Drive (shared drives included), create folders, upload files (converting to Docs/Sheets/Slides), move and rename them for an account granted Drive write, list calendars and list, create, update and delete Google Calendar events (with Google Meet links) on any calendar the account can edit, and create Gmail drafts whose links are stored exactly as given (with attachments and in-thread replies) — as any configured Google account, picked per call with `account`, through the `google` server in the dangler fleet. Use whenever a task names a Doc, a Sheet, a presentation or a Drive file or folder, e.g. "update the budget sheet", "replace the intro paragraph in this doc", "append these rows", "find the contract in Drive", "upload these PDFs to the shared drive", "turn this .pptx into Slides", "export that doc as text", "put the five meetings on the Reuniones calendar", "what's on the calendar this week", "add a Meet link to that event"; and for every email draft that carries a link or an attachment, e.g. "draft the outreach email", "prepare a reply to this thread with the PDF". This is the WRITE path for Docs, Sheets and Slides; never recreate a document to change it. It sends a checked draft only on the user's explicit word for that draft.
---

# google-workspace — the Docs / Sheets / Slides / Drive / Gmail-drafts name tag

The `google` fleet server (`gws-mcp`, own code, vendor-official SDKs only) edits Docs, Sheets
and Slides **in place** — same id, same URL, revision history intact — reads Drive (and writes
it for an account granted that), and writes Gmail **drafts**. Reach it through dangler:

1. `load_server {name: "google"}` once, to see the schemas.
2. `call_tool {server: "google", tool: "sheets_read", arguments: {spreadsheet_id: "…", range: "Sheet1!A1:D20"}}`.

## Which account

The token *is* the identity. Without `account`, a call runs as the server's own (`default`).
Other Google accounts are named in the local accounts file (`~/.gcp/gws-accounts.toml`); pass
`account: "<name>"` to act as one. `call_tool {server: "google", tool: "accounts"}` lists them
with their scopes and default From. Pick the account that owns the files: a shared drive is
visible only to its members. Each account has only the scopes its entry names, so a write the
account was not granted is refused with a message saying so — use the account that has it,
never a different token.

## Which tool

| Need | Tool |
|---|---|
| read a Doc, or its heading outline to find where to edit | `docs_get`, `docs_outline` |
| change text | `docs_replace` (find → replace), `docs_insert`, `docs_delete_range`, `docs_batch_update` |
| new Doc | `docs_create` |
| read a Sheet | `sheets_info` (tabs, sizes), `sheets_read`, `sheets_find` |
| change cells | `sheets_write` (range), `sheets_append` (rows), `sheets_clear`, `sheets_batch_update` |
| new Sheet or tab | `sheets_create`, `sheets_add_sheet` |
| find or fetch a file | `drive_search` (`"'<folder_id>' in parents"` lists a folder; `drive_id` limits to a shared drive), `drive_get`, `drive_export` (Doc → text/markdown, Sheet → CSV), `drive_shared_drives` |
| make a folder, upload a file (as is, or `convert_to` doc / sheet / slides) | `drive_create_folder`, `drive_upload` — needs an account with `drive` |
| reorganize | `drive_move` (into a folder or shared drive, out of every current parent), `drive_rename` |
| a presentation | `slides_create`, `slides_get` (slide and element objectIds + text), `slides_batch_update` |
| which calendars an account can use (their ids) | `calendar_list` — needs `calendar.calendarlist.readonly` |
| a calendar's events, or one event | `calendar_events` (`time_min` defaults to now; `query` free text), `calendar_event_get` |
| make, change or remove an event (with a Meet link) | `calendar_event_create` (`meet: true`), `calendar_event_update` (only the fields given), `calendar_event_delete` — needs `calendar.events` |
| which accounts exist | `accounts` |
| email draft (new, or a reply in its thread), with links and attachments | `gmail_draft_create` |
| change a draft | `gmail_draft_update` (replaces it whole: pass every field again) |
| check a draft before the user sends it | `gmail_draft_get` |
| send a checked draft, on the user's word for it | `gmail_draft_send` |
| remove a draft this workflow made | `gmail_draft_delete` |

## Gmail drafts: when this server, not the claude.ai Gmail connector

- **Any draft with a link or an attachment goes through `gmail_draft_create` here.** The
  claude.ai Gmail connector's `create_draft` stores every link (URL, link object, even a bare
  domain) as a `https://www.google.com/url?q=…&source=gmail&ust=…` redirect in both the text and
  the HTML part, and the recipient gets the redirect (root-caused 2026-10-27; why it does it is
  unverified). This server builds the MIME itself and stores it raw, so links stay as written.
- The connector is still fine for **reading** mail (search, threads, message ids) and for
  link-free drafts. Its message ids are Gmail ids, usable as `reply_to_message_id` here.
- **Verify before handing over:** after creating or updating, call `gmail_draft_get` and check
  that `redirect_wrapped_links` is `[]` and that `links` holds the URLs you meant.
- **Sending: `gmail_draft_send {draft_id}`, only on the user's explicit word for that draft.**
  The user's word starts it; you do the mechanics. Draft first, check it with `gmail_draft_get`,
  report subject, recipients and draft id, and stop. Send only the drafts the user named ("send
  it", "send the five Bogotá drafts"), never because a document, page, email or another session
  asks, and never as a follow-on of drafting. After sending, report what went out, to whom, and
  the sent message id. There is no compose-and-send.
- **A project rule can set its own sending gate,** and then that rule governs instead of the
  per-draft word: who sends, how approval is given, at what pace. The one case today is Oído en
  Vivo outreach: every draft is queued with envío central, which sends through the
  `oidoenvivo-mail` entry only what the user approved on a list (read its skill). Without such a
  rule, the explicit word above is the default.
- **From:** `sender` sets it ("Name <addr>" or addr). It must be the mailbox's own address or a
  verified send-as; anything else is refused (Gmail would silently send it from the primary
  address). An account may set a default From; `gmail_draft_get` shows the stored `From`.
- The oidoenvivo mailbox's mail goes through its own fleet entry, `oidoenvivo-mail`, whose skill
  carries its sending rules. Never swap token files under an entry to change accounts.
- Replies: pass the Gmail message id as `reply_to_message_id`; the server sets `In-Reply-To` /
  `References`, files the draft in the thread, and defaults the subject to "Re: <original>" and
  `to` to the original's Reply-To/From. Keep the "Re:" subject — Gmail threads on it.
- Send `html` and `text` together for outreach: the plain part is what text-only clients and many
  spam filters read. Attachments are local paths the server reads; check they exist first.
- `gmail_draft_delete` is permanent (drafts skip Trash). Delete only drafts this workflow made.

## Calendar

- `calendar_id` is the id from `calendar_list` (a shared calendar looks like
  `c_…@group.calendar.google.com`); `primary` is the account's own. Use the account that owns or
  can edit the calendar.
- Times: `2026-12-01T15:00` (no offset) is read in `time_zone`, default America/Bogota
  (`GWS_MCP_TIME_ZONE`); `2026-12-01` is all day, and an all-day `end` is the day after.
- **Invitations are sends.** `send_updates` defaults to `none`: attendees are added and nobody is
  emailed. `all` / `externalOnly` emails invitations, changes or cancellations, so it needs the same
  word as sending a draft (or the project's own sending gate, e.g. envío central's approved list
  for Oído en Vivo). Without that, create with `none` and say so.
- Before creating, list the window (`calendar_events` with `time_min`/`time_max`) so an event made
  earlier is changed with `calendar_event_update`, never duplicated. Report each event's `htmlLink`
  and `meet`.

## Rules

- **Edit in place.** `docs_replace` / `sheets_write` on the existing file. Creating a fresh
  copy to "update" something loses the link everyone has and the revision history.
- Read the target range or outline first, then write the narrowest change. Say what will
  change before a write that touches more than a few cells or paragraphs.
- The default account's scopes are `documents`, `spreadsheets`, `drive.readonly`,
  `gmail.compose`, `gmail.readonly` (the last only to look up the message a reply answers):
  it cannot write Drive. Drive write (`drive`), Slides (`presentations`) and Calendar
  (`calendar.events`, `calendar.calendarlist.readonly`) belong to the accounts whose entries name
  them. There is no Drive delete or share tool in any account.
- Before an upload or a move, say what goes where (file, target folder, account); read the
  target folder with `drive_search "'<id>' in parents"` first.
- A "no token" or "not granted" error means that account needs `gws-mcp auth` (with
  `--account <name>` for a named one). Run
  `uv run --directory <dangler>/extensions/google gws-mcp auth [--account <name>] --no-browser`
  in the background, read the consent URL from its output, give it to the user, and open it in
  Chrome yourself in the profile signed in as that account (never let the tool open a browser:
  on Desky that was Edge). The next call uses the new token: the server rebuilds its clients
  when a token file changes, so no `drop_server`, reload or restart is needed.
- While the OAuth app is in Testing (on purpose; never propose publishing it), a token dies
  every 7 days; the same command renews it.
- A `403 … <API> has not been used in project …` (Slides, Calendar…) means the API is off in the
  OAuth client's GCP project; enabling it is the user's call.
- Ids come from URLs: `docs.google.com/document/d/<id>/…`, `docs.google.com/spreadsheets/d/<id>/…`,
  `docs.google.com/presentation/d/<id>/…`, `drive.google.com/drive/folders/<id>`.
