# The audit table: OWASP ASVS 5.0, level 2

How the REST API, the web console, sessions and tokens meet each requirement of the
[OWASP Application Security Verification Standard](https://owasp.org/www-project-application-security-verification-standard/)
5.0, levels 1 and 2, and which code or test shows it. It's for whoever answers a security
questionnaire about Ductus, and for a penetration tester or reviewer looking for a place to
start. It's the project's own review (December 2026), not an outside certification.

**One requirement is met only when you turn it on: a second factor for everyone** (6.3.3, since
1.0.2): `auth.second_factor: required`. The default leaves it to each person, and `ductus doctor`
warns about admins without one. Two are *deviations*: not met on purpose, with the reason in their
row.

How to read it: `#` is the requirement's number in
[ASVS 5.0](https://github.com/OWASP/ASVS/tree/v5.0.0/5.0/en), `L` its level. *Met, from 0.9.0*: the
audit found it missing or incomplete and fixed it. *n/a*: Ductus has nothing it applies to.
`api/` is `crates/ductus-runtime/src/api/`, `cli.rs` is `crates/ductus-cli/tests/cli.rs`.

Chapters not here: V17 doesn't apply (no WebRTC). V9 and V10 (self-contained tokens, OAuth) didn't
apply to the web UI and API this audit covers; since 1.1.6 the engine checks JWTs on HTTP sources
(`auth.jwt`) and is an OAuth client for `apis:` (`oauth2:`), which aren't audited against them
yet. V1, V2,
V5, V11 and V12 (input, files, cryptography, TLS) were reviewed with the boundaries they belong to:
[the threat model](security.md).

## V3 Web frontend

| # | L | Verdict | Shown by |
|---|---|---|---|
| 3.2.1 | 1 | met, from 0.9.0 | API answers: `Content-Security-Policy: default-src 'none'; … sandbox`, JSON types, `nosniff` (`api/mod.rs` `protect`; `cli.rs` `the_ui_is_served…`) |
| 3.2.2 | 1 | met | React escapes text; no `dangerouslySetInnerHTML`/`innerHTML` in `ui/src` (grep, 2026-12-04) |
| 3.3.1 | 1 | met, from 0.9.0 | `__Host-ductus_session`, `Secure` (`api/session.rs`; `cli.rs`, `ui/e2e/ui.spec.ts`) |
| 3.3.2 | 2 | met | `SameSite=Strict` (one cookie, used only by this engine's own pages) |
| 3.3.3 | 2 | met, from 0.9.0 | `__Host-` prefix, `Path=/`, no `Domain` |
| 3.3.4 | 2 | met | `HttpOnly`; the secret is only ever in `Set-Cookie` (sign-in answers the session's details, not the secret) |
| 3.4.1 | 1 | met, from 0.9.0 | `max-age=31536000; includeSubDomains` on every answer when `api.tls` is on; without it the API must stay on `127.0.0.1` or behind a TLS proxy (documented: threat model, People) |
| 3.4.2 | 1 | met | no CORS layer: no `Access-Control-Allow-*` ever sent |
| 3.4.3 | 2 | met, from 0.9.0 | UI CSP: allowlist `'self'`, `object-src 'none'`, `base-uri 'none'` (`api/ui.rs`); `style-src 'unsafe-inline'` for the component library's style attributes (styles can't run script) |
| 3.4.4 | 2 | met, from 0.9.0 | `nosniff` on every answer, UI and API |
| 3.4.5 | 2 | met, from 0.9.0 | `Referrer-Policy: no-referrer` on both |
| 3.4.6 | 2 | met, from 0.9.0 | `frame-ancestors 'none'` on every answer |
| 3.5.1 | 1 | met | session changes need `X-Ductus: 1` (not CORS-safelisted; `api/mod.rs` `identify`; `cli.rs`) |
| 3.5.2 | 1 | met | as 3.5.1: no preflight-free request can carry the header |
| 3.5.3 | 1 | met | every change is POST/PUT/PATCH/DELETE (`ACCESS`); GETs change nothing but `last_used_at` stamps |
| 3.5.4 | 2 | deviation | the console and the API share the engine's origin by design (one listener, one cookie); there is no other application on it |
| 3.5.5 | 2 | n/a | no `postMessage` listener |
| 3.7.1 | 2 | met | React, no plugins |
| 3.7.2 | 2 | met | no redirects to other hosts (the router's own paths only) |

## V4 API and web service

| # | L | Verdict | Shown by |
|---|---|---|---|
| 4.1.1 | 1 | met | `application/json`, `text/event-stream`; UI text types carry `charset=utf-8` (`api/ui.rs`) |
| 4.1.2 | 2 | met | no HTTP→HTTPS redirect anywhere (TLS or not is the listener's setting) |
| 4.1.3 | 2 | met | no forwarded header is trusted: the audit log's address is the connection's (documented) |
| 4.2.1 | 2 | met | hyper parses HTTP/1.1 and HTTP/2 framing (`serve.rs`, 0.9.3) |
| 4.3.1–2 | 2 | n/a | no GraphQL |
| 4.4.1–4 | 1–2 | n/a | no WebSocket (live updates are Server-Sent Events over the same session) |

## V6 Authentication

| # | L | Verdict | Shown by |
|---|---|---|---|
| 6.1.1 | 1 | met | `docs/configure/people.md#accounts` (lockout by username, the hashing cap of four, malicious lockout and its remedy) |
| 6.1.2 | 2 | met, from 0.9.0 | `password::CONTEXT_WORDS` + `auth.password.words`, listed in the same page |
| 6.1.3 | 2 | met | "The ways in" table, `docs/configure/people.md` |
| 6.2.1 | 1 | met | 12 by default, never below 8 (`password::check_policy`, `settings` test) |
| 6.2.2 | 1 | met | `POST /me/password`, Account page |
| 6.2.3 | 1 | met | `current` required (`api/me.rs`) |
| 6.2.4 | 1 | met, from 0.9.0 | ≥ 5,000 per minimum length 8–16 (`the_common_list_covers_every_minimum_length`) |
| 6.2.5 | 1 | met | no composition rules |
| 6.2.6 | 1 | met | `type=password` fields (sign-in, Account; e2e uses `getByLabel`) |
| 6.2.7 | 1 | met | no paste blocking, `autocomplete` left to the browser |
| 6.2.8 | 1 | met | the password is hashed as typed (only the username is trimmed) |
| 6.2.9 | 2 | met | no maximum below the request's 2 MB (argon2 takes any length) |
| 6.2.10 | 2 | met | no expiry |
| 6.2.11 | 2 | met, from 0.9.0 | `a_context_word_with_decoration_is_refused` |
| 6.2.12 | 2 | met, from 0.9.0 | the list is SecLists' xato-net (breach compilations); no online check (engines often have no internet: offline by design) |
| 6.3.1 | 1 | met | per-username lockout (`record_failed_login`); spraying across usernames meets the breached list instead; no throttling per address yet (roadmap) |
| 6.3.2 | 1 | met | no default account; `ductus dev`'s admin gets a random 24-letter password |
| 6.3.3 | 2 | met, with `auth.second_factor: required` (1.0.2) | a code from an authenticator app after the password ([TOTP](../configure/people.md#a-second-factor), `ductus_core::totp`; each code once, wrong ones count to the lockout); directory accounts use their directory's; tests `a_second_factor_is_set_up_and_asked_for_at_sign_in`, `a_second_factor_s_codes_work_once`, e2e |
| 6.3.4 | 2 | met | four ways in, all listed; the CLI needs the database login |
| 6.4.1 | 1 | met | an admin-chosen password must be changed at first use (`must_change_password`; e2e) |
| 6.4.2 | 1 | met | no hints, no questions |
| 6.4.3 | 2 | met | no self-service reset: an admin resets (forces a change), or `ductus user password` on the server |
| 6.4.4 | 2 | met (1.0.2) | a lost second factor: a recovery code given at set-up, or a reset by an admin (Users page) or on the server (`ductus user reset-second-factor`), each audited; changing one needs the password again |
| 6.5.1 | 2 | met (1.0.2) | an app's code works once (the last 30-second step taken is kept: `take_second_factor_step`), a recovery code once (removed as it's used) |
| 6.5.2 | 2 | met (1.0.2) | recovery codes are 120 random bits (24 base32 characters), kept as SHA-256 only |
| 6.5.3 | 2 | met (1.0.2) | app keys (160 bits) and recovery codes from the OS's random generator (`getrandom`) |
| 6.5.4 | 2 | met (1.0.2) | recovery codes 120 bits |
| 6.5.5 | 2 | met (1.0.2) | a code is taken for its 30 seconds and one step either side, no further |
| 6.6.x | 2 | n/a | no out-of-band codes (SMS, email, push) |
| 6.8.1 | 2 | met | local names checked locally only; a directory account is bound to its directory id (`session.rs` `user_sign_in`, `same_person`) |
| 6.8.2–4 | 2 | n/a | no SAML/OIDC (single sign-on comes after 1.0) |

## V7 Session management

| # | L | Verdict | Shown by |
|---|---|---|---|
| 7.1.1 | 2 | met | people.md: defaults against NIST 800-63B AAL1 |
| 7.1.2 | 2 | met | people.md: unlimited, listed and endable under Account |
| 7.1.3 | 2 | n/a | no federation (LDAP binds per sign-in; no IdP session) |
| 7.2.1 | 1 | met | sessions looked up in the database on every call |
| 7.2.2 | 1 | met | random per sign-in, not a static key |
| 7.2.3 | 1 | met | 256 bits from the OS (`ductus-store/src/api.rs` `random_secret`), stored as SHA-256 |
| 7.2.4 | 1 | met, from 0.9.0 | a new secret per sign-in; the browser's earlier session ends (`cli.rs`) |
| 7.3.1 | 2 | met, from 0.9.0 | `auth.session.idle` (12 h with nobody at the screen; the page's own refreshing doesn't count) |
| 7.3.2 | 2 | met | `auth.session.max` (7 d) |
| 7.4.1 | 1 | met | sign-out deletes the row (`end_session`; `cli.rs`) |
| 7.4.2 | 1 | met | disabling deletes sessions and stops tokens (e2e people.spec) |
| 7.4.3 | 2 | met | a password change ends the others (`password_changes_end_other_sessions`) |
| 7.4.4 | 2 | met | the account menu on every page |
| 7.4.5 | 2 | met, from 0.9.0 | `DELETE /users/{id}/sessions`, Users page (store test, e2e) |
| 7.5.1 | 2 | n/a | nothing used to authenticate or recover can change without the password (email isn't) |
| 7.5.2 | 2 | deviation | sessions are listed and endable, without asking the password again: ending one's own sessions only takes access away |
| 7.6.1–2 | 2 | met / n/a | sessions only by an explicit sign-in; no IdP |

## V8 Authorization

| # | L | Verdict | Shown by |
|---|---|---|---|
| 8.1.1 | 1 | met | `ACCESS` (one row per operation, published in the reference), `docs/configure/people.md#roles-and-permissions` |
| 8.1.2 | 2 | met, from 0.9.0 | field rules: payloads, outputs and ordering keys need `payloads` (people nuance) |
| 8.2.1 | 1 | met, from 0.9.0 | `ACCESS` enforced by a route layer before any extractor (`api::enforce`), handlers check again; `every_operation_refuses_whoever_its_access_row_leaves_out` (each row, the caller just below it) |
| 8.2.2 | 1 | met | per-person objects are scoped in SQL (`end_user_session` by user, `/me/tokens` by owner); interfaces and messages are the engine's, readable by every signed-in caller by design |
| 8.2.3 | 2 | met, from 0.9.0 | ordering keys (`the_api_shows_the_engine…`, e2e) and error texts (`demo-canary.sh`) need `payloads` |
| 8.3.1 | 1 | met | every check is in the handler; the UI only hides buttons |
| 8.4.1 | 2 | n/a | one tenant per engine |

## V13 Configuration (the API's part)

| # | L | Verdict | Shown by |
|---|---|---|---|
| 13.4.1 | 1 | met | the binary embeds the UI; no `.git` served |
| 13.4.2 | 2 | met | no debug mode in the API; `ductus dev` is a separate command |
| 13.4.3 | 2 | met | no listings: unknown paths get the app or a JSON 404 |
| 13.4.4 | 2 | met | `TRACE` isn't routed (405/404) |
| 13.4.5 | 2 | met | `openapi.json` is public on purpose (the reference); `health` and `ready` are public (a load balancer's and Kubernetes' probes; they say only whether the engine is up and ready); `/metrics` needs a token |

(13.1–13.3: the database login and the host, below.)

## V14 Data protection

| # | L | Verdict | Shown by |
|---|---|---|---|
| 14.1.1–2 | 2 | met | the threat model's assets; payloads and keys behind `payloads`, secrets encrypted, payload reads audited |
| 14.2.1 | 1 | met | tokens in headers, never in URLs |
| 14.2.2 | 2 | met, from 0.9.0 | `Cache-Control: no-store` on API answers |
| 14.2.3 | 2 | met | no third-party scripts or trackers (CSP `'self'`) |
| 14.2.4 | 2 | met, from 0.9.0 | payloads, outputs, ordering keys and full error texts need `payloads`; nowhere else has them (`demo-canary.sh`) |
| 14.3.1 | 1 | met, from 0.9.0 | `Clear-Site-Data: "cache"` at sign-out; nothing in storage but the theme |
| 14.3.2 | 2 | met, from 0.9.0 | `no-store` |
| 14.3.3 | 2 | met | localStorage holds the theme and colors only (`ui.spec.ts` checks no token there) |

## V16 Logging and errors (the API's part)

| # | L | Verdict | Shown by |
|---|---|---|---|
| 16.1.1 | 2 | met | `docs/operate/logs.md` and the audit log's pages |
| 16.2.1 | 2 | met | audit rows: when, who, via, address, what, outcome |
| 16.2.2 | 2 | met | `timestamptz`, shown in UTC or with an offset |
| 16.2.3 | 2 | met | the engine log (journal/Event Log/stderr), the audit table, OTLP when configured |
| 16.2.4 | 2 | met | the engine log is `key=value` fields per line (journald, Event Log, any shipper reads it); the audit export is JSON lines. A JSON log format would help SIEMs more: on the roadmap |
| 16.2.5 | 2 | met | no passwords or secrets logged; tokens never (failed ones neither) |
| 16.3.1 | 2 | met, from 0.9.0 | sign-ins, failures, sign-outs, session ends audited; unknown tokens and ended sessions logged once a minute |
| 16.3.2 | 2 | met, from 0.9.0 | 403s logged (`Caller::refused`) |
| 16.3.3 | 2 | met | refused sign-ins, lockouts, refused deploys audited |
| 16.3.4 | 2 | met | TLS handshake failures, directory outages logged |
| 16.4.1 | 2 | met | `tracing` fields are escaped by the formatter; audit details are JSON |
| 16.4.2 | 2 | met (with the database boundary) | no API alters the audit log; the database login can (threat model: the database is inside the boundary) |
| 16.4.3 | 2 | met | `ductus audit export` to a SIEM; journald/Event Log forwarding |
| 16.5.1 | 2 | met, from 0.9.0 | a 500 carries a log reference, not the reason |
| 16.5.2–3 | 2 | met | refuse-when-unaudited (`record_first`), directory outage → 503 |

## The database login and the server

| What | Verdict |
|---|---|
| Non-owner role after migrations | **not possible without a redesign**: the engine creates and drops partitions every hour (DDL needs the owner). The login owns only its database: no superuser, `CREATEDB`, `CREATEROLE` (install docs). A read-only login exists for `upgrade --check`/`replay`. |
| Postgres TLS | `prefer` by default, `verify-full` documented for remote databases (0.6.3); unchanged |
| systemd unit | already strict (no capabilities, `ProtectSystem=strict`, …); 0.9.4 added the system call filter, `RestrictRealtime`, `RemoveIPC`, `ProtectProc`, `UMask`; `systemd-analyze security` checked in `demo-packages.sh` |
| Windows service account | the virtual account `NT SERVICE\Ductus` by default (no password; the data folder granted to it), another account documented (`docs/install/windows.md`): met |
| Installers' file permissions | `ductus.env` 0640 root:ductus, data 0750 (0.9.3 reviewed): met |
