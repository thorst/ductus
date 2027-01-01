# REST API

Status, messages, drain mode and reports of a running Ductus engine. Every call but `health` and `ready` needs `Authorization: Bearer <token>` (create one with `ductus token create`). Browsers sign in instead (`POST /session`) and send the session cookie; their changes also carry `X-Ductus: 1`.

The API is served by the engine at `/api/v1`, where `api.listen` in ductus.yaml says (`http://127.0.0.1:7700/api/v1` by default; HTTPS with `api.tls`). The web UI uses only this API, so anything it does, a script can do. The machine-readable description (OpenAPI 3.1) is at `/api/v1/openapi.json` on any engine, and `ductus api-spec` prints it without one.

**Who may call what.** Each operation says who may call it:

| | |
|---|---|
| public | anyone, without signing in (`/health`, for load balancers; signing in) |
| signed in | any person or token |
| a person | a person signed in with a password (their own account's settings) |
| operator | the operator or admin role: changes such as resend, pause, drain |
| admin | the admin role: accounts and tokens |
| audit | the `audit` permission (admins have it) |

A token acts with its own role, and a person's token never above that person. Reading a message's payload also needs the `payloads` permission, and is written in the audit log first.

**Errors** come back as JSON, `{"error": "what went wrong, in words"}`, every one of them, with the HTTP status saying what kind: 400 a request that can't be done as asked (or a body that isn't JSON), 401 not signed in, 403 not allowed, 404 nothing there, 405 a method the path doesn't take (`Allow` lists those it does), 409 not now (it changed meanwhile), 413 a body over the limit, 415 a body sent without `Content-Type: application/json`, 422 JSON of the wrong shape (the error names the field), 503 the engine can't do it now (the database is unreachable, or it couldn't write the audit row first). Before 1.0.1, the 405, 413, 415 and 422 answers, and a 400 for a body or query that couldn't be read, were plain text.

**Long lists come a page at a time**: interfaces, messages, the quarantine, the audit log, accounts, tokens, sessions, alerts, certificates, assets, owners, documentation, impact, ports, retention, hotspots, deployments, connection checks and what Find finds (with a `group`). Each takes `limit` (100 by default, at most 1,000; `0` for only the counts) and `before`, and answers with the page, `next_before` (pass it back as `before` for the next page; absent on the last) and counts over every item, whatever the page holds (`matched` for those the filters chose, `total` for all). Treat `next_before` as opaque: what it holds can change between versions. Most also take `q`: only those with every word of it, ignoring case. A list ordered by something that changes (interfaces worst first, hotspots most waiting first, alerts open first) can show an item twice or skip it once if it moves between two pages ([the nuance](../../nuances/monitoring.md#a-list-ordered-by-health-or-backlog-can-move-while-you-page-it-level-3)); `ductus status` and the other commands read every page for you.

| Part | What it covers |
|---|---|
| [Engine](engine.md) | The engine, its interfaces and live updates. |
| [Session](session.md) | Signing a browser in and out. |
| [Your account](me.md) | The signed-in user's own account: password, second factor, sessions, tokens, appearance. |
| [Users](users.md) | People who sign in (admin). |
| [Messages](messages.md) | The message browser, the quarantine, and resending or correcting messages. |
| [Drain](drain.md) | Stop taking messages and deliver what's stored. |
| [Reports](reports.md) | Impact, owners, connection checks and the database's health. |
| [Alerts](alerts.md) | Alerts: what is wrong, acknowledging and silencing, and where notifications go. |
| [Audit](audit.md) | Who did what: the audit log (the `audit` permission) and your own activity. |
| [Retention](retention.md) | How long messages are kept, and changes to it. |
| [Releases](releases.md) | Releases made by `ductus release`: stored here, and checked against this engine's environment (the `deploy` permission). |
| [Tokens](tokens.md) | API tokens (admin). |
| [License](license.md) | Which build runs, and the license file it reads (the official build's paid features). |
