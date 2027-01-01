# Where things are

A map of the repo by crate and file. `Grep` finds a symbol faster; this says what each file is *for*.

```
crates/ductus-core     config, yaml (loading project files with places: `Located`, `locate`, `Problem`), pgtls (libpq's sslmode, a URL's TLS parameters, `Security` in words), allow (`allow:` lists: parse, match, cover `about.from.hosts`), tls (`tls:` on listeners, client subject patterns, `ConnectTls` on outbound connections, checks), alerts (`alerts:` settings, rules, owners as recipients, the alert state machine, notification text), formats, environments, secrets, password (argon2id, policy), resources (databases, sftp, apis, ldap; `owner`), ldap (`auth.ldap`, filters, groups → role), retention, docs (company-defined
                       documentation fields: docs-schema.yaml, `custom:` values, checks, the snapshot), monitor
                       (`monitor:` expectations and their time rules), hotspots (backlog by lane and worker), traffic (where the latest messages went: lane, worker, key, member; 1.2.7), about (systems,
                       host/subnet matching), impact, assets (what interfaces share and what uses it; 1.4.1), find (search everything; `SECRET` lists the settings blanked first; 1.4.2), owners (report + in-place reassign), schedule timing, ports,
                       settings (ductus.yaml), deprecated (settings going away, found in a project), keys
                       (`ordering.key`/`dedupe.keys` as written and compiled per format: JSON/XML paths, filters,
                       `{ regex }`; the cases both readers run: sdk/tests/key-paths.json), document (keys read from
                       a message at intake: `Document`, the small XML reader), split (a file's records as a stream);
                       those two read what senders send, so they live here, without V8, for the fuzzers (`fuzz/`)
crates/ductus-hl7      HL7 paths (`PID-3[.5=MR].4.1`), field lookup + ACKs (ingest)
crates/ductus-mllp     MLLP framing/listener/client; examples/soak (the soak test's senders, receiver and judge, not part of
                       `ductus`; scripts/soak/README.md)
crates/ductus-link     the Ductus link's frames (docs/link-protocol.md): encode/decode, stream ids; no I/O
crates/ductus-store    Postgres store + migrations (crates/ductus-store/migrations; migrations.rs: what each does, applied vs
                       carried, table sizes for `upgrade --check`); tls.rs (pg_stat_ssl, refusals in words, `connect_url`); testing.rs (`TestUsers`, `PgTls`); retention.rs (tiers, changes, drops, held area); activity.rs (last activity, pauses);
                       actions.rs (resend, edited copies, message_actions, the quarantine list); users.rs (accounts,
                       sign-in bookkeeping, sessions, appearance); api.rs (tokens, sessions, `Principal`, the message browser);
                       audit.rs (the audit log: `Audit`, `By`, reads, trimming); alerts.rs (alert state, events, the outbox);
                       certificates.rs (certificate_status, doctor_runs); export.rs (`ductus export`/`import`: which
                       tables move, `MOVED`/`NOT_MOVED`, the snapshot read and the one-transaction write); directory.rs (directory accounts: save, refuse, who to check);
                       engines.rs (the engine lock, interface claims, `interface_applied`); lanes.rs (lane generations: read,
                       written, retired, taken back; the key hash a resend uses); releases.rs (releases stored by folder, their checks)
crates/ductus-script   embedded V8, module loader, ops, runaway guard (guard.rs), type checker, errors.rs (an error from interface code as people read it) (+ tests/script.rs)
crates/ductus-runtime  engine: lib.rs (startup, its phases timed), code.rs (code versions), git.rs (the project's commit
                       and uncommitted files, gix; an interface's commits; HEAD's ancestry), deployment.rs (who and why; recording each start's deployment; the folder-mode warning), release.rs (a release's files from git, its id, the manifest, the archive), changes.rs (what a deploy changes per interface, by kind: in place or only by the handover), in_place.rs (each running interface's parts and threads, kept to give it new code and settings while it runs), sources.rs (each interface's MLLP listener, file pickup, schedule or HTTP route, started, changed and stopped alone; when a deploy can't do that in place), accepting.rs (what a listener accepts with, TLS and `allow:`, swapped while it listens; refused open connections closed after their answer), history.rs (one timeline per interface: git, deployments, audit, documentation), ownership.rs (one engine per interface: lock, claims, the
                       watch, refusal texts), lanes.rs (lane generations: the start's decision, which lanes a worker reads
                       and which are held, drained old lanes, retiring, a failed handover's take-back), control.rs (engine state for the API: health, queues, drain, pauses),
                       extensions.rs (1.2.1: the seam the official build plugs into: `Licenses`, `Coordinator`, `Failover`, `Api` (1.2.10: API operations of the build's own, with their access rows), installed once before `ductus_cli::main`), licensing.rs (the license in force: status, banner, `allows`, install), standby.rs (1.2.2: `ductus run --standby`'s wait-then-start loop), cluster.rs (1.2.3: a cluster member following its lane leases, handing lanes over, wakes between members; the store's clusters.rs reads and writes leases),
                       stats.rs (counts and timings in memory: histograms, Prometheus text format),
                       activity.rs (last activity and pauses, kept in the database across restarts),
                       gate.rs (drain gate), retention.rs (applies retention, runs changes, drops partitions),
                       alerts.rs (judging every 15 s, the outbox sender, SMTP and webhooks, the heartbeat), paging.rs
                       (PagerDuty, texts through Twilio or AWS SNS, SigV4),
                       certificates.rs (the engine's own connection checks on `doctor.schedule`, what has a certificate),
                       ldap.rs (directory sign-in: connect, find, bind, groups; the refresh task; tests/ldap.rs against slapd),
                       api/ (REST API: status, messages, actions (resend, edit, quarantine), alerts, assets, find, reports (impact, owners + reassign
                       preview, doctor), retention, releases (stored, listed, checked by running `release check`), tokens, users, me (own account), metrics, hotspots,
                       session (browser sign-in), ui (serves the embedded web UI; build.rs embeds ui/dist)),
                       project.rs (what code uses, via the type checker), ingest.rs (also the receiving
                       side of routes: accept_routed), http.rs, files.rs (file/SFTP sources; records: core's split.rs), sftp.rs,
                       schedule.rs, worker.rs (also `fallback:` and `hold_after` in its send loop, 1.2.8), fallback.rs (a destination's outage as its workers see it: when to send to the fallback, retry the receiver, hold), child.rs (`isolation: process`: the engine's side and `ductus isolate`'s, JSON lines over the pipes), health.rs (stopped interfaces), destination.rs, keys.rs (re-exports
                       core's keys.rs and document.rs), key_functions.rs (`{ script: key.ts }`: the
                       engine's one key thread and isolate, loads and calls, why a key failed),
                       allow.rs (who may connect: admissions per listener, the one task keeping host names
                       resolved, TCP keepalive), systemd.rs (every listener's socket: kept in systemd's
                       store across restarts and crashes, passed on by a handover; READY/STOPPING/MAINPID),
                       handover.rs (`systemctl reload`: the control socket, the successor, the takeover; handover/windows.rs:
                       the same over a named pipe), launcher.rs (the Windows service's launcher in systemd's part),
                       replay.rs + replay/{originals,report}.rs (`ductus replay`: the code over a period's originals, sending
                       nothing; the comparison with the record, kept outputs and another version; the report),
                       tls.rs (our listeners' TLS: certificates loaded and reloaded, client certificates,
                       the HTTP `Listener`, the MLLP handshake, refusals; `self_signed`; outbound: `Trust`,
                       cached client settings, the MLLP TLS client, reqwest clients, refusals in words),
                       services.rs + mssql.rs (DB calls), limiter.rs, doctor.rs (connection checks: also SMTP STARTTLS,
                       the certificate seen, `Mode::Certificates`, `judge_chain`), cert_show.rs (`ductus cert show`'s judgement);
                       examples/cert-server.rs (TLS servers for demos), examples/tls-bench.rs (bench-tls.sh)
crates/ductus-cli      the `ductus` command, a library since 1.2.1 (lib.rs: the commands and `main`; main.rs only calls it, so the official build's binary can too; init.rs: `init`, a new project; dev.rs: `dev`, the engine with an embedded Postgres; project.rs: test/validate/ports/impact/types/secret; spread.rs: interfaces spread over threads, results in order; findings.rs: validate's findings, text or JSON, and their codes; new.rs: `new interface`;
                       admin.rs: `user`, `token`, `drain`, `resume`, `pause`, `retention`, `hotspots` (and `--traffic`), `license`;
                       doctor.rs: runs `doctor` (what to check is runtime's `doctor::plan`); owners.rs: `owners` report and reassign;
                       tools.rs: gen/sink (both `--tls`)/status; sinks.rs: `sink --smtp`/`--http`; cert.rs: `cert request|show|self-signed`;
                       upgrade.rs: `upgrade --check` (runs `validate`/`test --read-only` as child processes for the report);
                       replay.rs: `replay` (the other version as a child, `--emit`; `--baseline` from a Git revision);
                       history.rs: `history` (the project's files now + the database, read-only);
                       moving.rs: `export`/`import` (the file: plain first line, gzip, sealed with core's sealed.rs);
                       release.rs: `release` (refusals, versions from an unpacked copy, tests as a child) and `release check` (the gate);
                       tests/cli.rs runs the binary on temp projects)
crates/ductus-service  `ductus-service.exe`, what the Windows service manager runs: keeps the listening sockets, starts,
                       replaces and restarts the engine (launcher.rs), protocol.rs (its words with the engine), sockets.rs
                       (WSADuplicateSocket), pipe.rs, eventlog.rs; a version of its own (Cargo.toml says why); the engine's
                       side of the service: ductus-cli/src/service/ (run.rs, account.rs, upgrade.rs: the MSI's step)
ui/                    web UI (React + Vite; README.md): src/api (typed client, queries, live updates), src/pages,
                       src/components, src/lib (format, hl7, health, theme, openapi: the API reference's reading of the
                       document); e2e/ (Playwright, run by scripts/demo-ui.sh)
editors/vscode/        the VS Code extension (README.md is its Marketplace page; dev-guide/vscode-extension.md): src/lines.ts
                       (what it reads from the CLI's --json and the runs it plans: no VS Code, unit-tested in test/unit),
                       testing.ts (Test Explorer), problems.ts (validate on save), debug.ts (the `ductus` debug type),
                       binary.ts (finding ductus); test/e2e (a real VS Code, run by scripts/demo-vscode.sh)
sdk/src                TypeScript SDK (embedded via include_str! in ductus-script/src/loader.rs: add new files there)
sdk/tests              SDK tests (TypeScript)
scripts/               demos (end-to-end, PASS/FAIL) and scripts/dev (check.sh, demos.sh)
Dockerfile, packaging/ the image, the .deb/.rpm and the portable .tar.gz from one engine build (packaging/README.md: layout,
                       upgrades; packaging/archive/README.md goes in both archives; windows/archive.ps1 makes the zip);
                       demo-docker.sh, demo-packages.sh (systemd in containers) run in CI's `packaging` job
packaging/helm/ductus  the Helm chart (1.2.6): check-helm.sh (CI's supply-chain job), demo-helm.sh on kind (by hand); tools: k8s-tools.sh
docs/                  architecture.md, nuances/ (one page per subject, index.md by level), schema.md (every table/column; a store test fails if one
                       isn't described), shared-pool.md
examples/adt-relay     example project
examples/guides        the docs' "Write interfaces" project (routes, mappings, FHIR, X12, CSV, XML, lookups, tests)
scripts/dev/tsc.sh     TypeScript 7's native `tsc` for `ductus validate` (pinned + SHA-256; into the per-user cache, or a
                       package's `typescript/` folder); ductus-script/src/tsc.rs finds it, runs it, parses its output
scripts/dev/docs-lab.sh, docs-rerecord.py
                       the docs' outputs re-taken on a new version (lifecycle-and-packaging.md says how)
```
