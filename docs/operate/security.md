# Security: the threat model

What Ductus protects, from whom, where the lines between them run, and what each side of each line
is responsible for: what the engine defends, and what it expects of the server, the database and
the people around it. It's written for the people who decide whether Ductus may carry patient
data (a security officer, an architect filling in a vendor questionnaire) and for anyone reviewing
the code, who can check each claim here against it.

**Where this stands:** Ductus is before 1.0 and its security audit (v0.9) is under way: this page
is the audit's starting point, and [the audit](#the-audit) below says what has been reviewed so
far. Until it's done, don't put real patient data through Ductus. To report a vulnerability, see
[`SECURITY.md`](https://github.com/thorst/ductus/blob/main/SECURITY.md): privately, never in a
public issue.

## What's worth protecting

| Asset | Where it lives | Why it matters |
|---|---|---|
| **Messages** (PHI: names, MRNs, diagnoses) | The message store in Postgres (`messages`, `deliveries`, saved outputs), in flight on every connection, in interface code's memory while it runs | A leak is a breach to report; a change is a wrong record in a chart |
| **Secrets and private keys** | `secrets/<env>.json` (each value encrypted), `DUCTUS_SECRET_KEY` in the engine's environment file, certificate key files, the engine's memory | Each opens a system Ductus connects to: a database, an SFTP server, an API |
| **Accounts, tokens and sessions** | `users` (argon2id hashes), `api_tokens` and `api_sessions` (SHA-256 hashes), the directory | Whoever holds one acts with its role: resends, edits, reads payloads with `payloads` |
| **The audit log** | `audit_log`, `message_actions` | The record of who read and changed what; worth nothing if it can be edited or skipped |
| **Availability** | The engine, its listeners, Postgres | A feed that stops is a clinical risk of its own: orders and results that don't arrive |
| **What runs** | The project in Git, the release store, the binary | Whoever changes the code decides where every message goes |

## Who it's protected from

| Actor | What they can reach | What Ductus does | What it expects of you |
|---|---|---|---|
| **Someone on the network** | Every port the engine listens on, every connection it makes | TLS on every listener and outbound connection ([TLS and certificates](../configure/tls.md)); `allow:` lists checked before anything is read ([who may connect](../nuances/allow.md#its-defence-in-depth-next-to-the-firewall-level-2)); the API on `127.0.0.1` unless you say otherwise ([`api.listen`](../reference/config/ductus.md#apilisten)) | A firewall in front; TLS turned on wherever the partner supports it |
| **A sender** (an EHR, a lab system, a partner's file drop) | One source: its MLLP port, HTTP path, folder or SFTP account | Stores before it acknowledges; never runs what it sends, only parses it; client certificates and `allow:` say which senders count | To be the system it says it is: MLLP has no sign-in of its own, so a sender is known by its address and certificate |
| **A receiver** | What the engine sends it, and what it answers | Verifies its certificate against the system's roots and the `ca:` you name; an answer is read, never run | To verify what it receives |
| **An interface developer** | The project's code, which runs inside the engine | Code runs in V8, reaching the outside only through the engine's services (`db()`, `api()`, `fetch()`, `env()`, `secret()`); no file system, no remote imports; a runaway guard and a heap limit per isolate | To review code before it's deployed, as with any change that touches patient data: a developer decides where messages go |
| **An operator or viewer** in the console or API | What their role and permissions allow | Roles (viewer, operator, admin) and permissions (`payloads`, `audit`) checked on every call, payload reads written to the audit log before they're shown ([roles and permissions](../configure/people.md#roles-and-permissions)) | To give each person the least role that does their job, and `payloads` only to those who need it |
| **The DBA** (or anyone with the database login) | Everything in the store | Nothing: Postgres's own access control is the line here | To treat the engine's login as a production secret, and its database as holding PHI |
| **Someone with the server** (root, the engine's user, a backup of its disk) | Everything: the key, the environment file, memory | Nothing: no software defends against the account it runs as | To keep the server patched, its disk encrypted, its backups protected; on Linux the package's systemd unit limits what the engine itself can touch |
| **The supply chain** (a library, the build, the download) | The binary | Checksums, a signed build attestation and an SBOM per release ([downloading and checking a release](../install/download.md#check-who-built-it-the-attestation)) | To check a download before installing it |

## Where the lines run

```text
                 ┌──────────────────────── the server (trusted: root owns everything) ─────────────────────────┐
                 │                                                                                             │
 senders ─── TLS? allow: ──►  listeners ──► intake ──►  ┌───────────────┐ ──► workers ──► senders ─── TLS ──►  receivers
 (MLLP, HTTP, files, SFTP)    (parse only)              │   Postgres    │       │                          (MLLP, HTTP, SFTP, files)
                 │                                      │ message store │   ┌───┴──────────── V8 sandbox ─────┐  │
 people ──── TLS? allow: ──►  API + console ──────────► │ accounts,     │   │ interface code:                  │  │
 (browser, scripts)           roles, permissions,       │ audit log     │   │ only db() api() fetch() env()    │  │
                 │            audit log                 └───────────────┘   │ secret(), no files, no imports   │  │
                 │                                             ▲            │ from outside the project         │  │
                 │   secrets/<env>.json + DUCTUS_SECRET_KEY ───┘ (decrypted at start, in the engine's memory)     │
                 └─────────────────────────────────────────────────────────────────────────────────────────────┘
```

Each arrow that crosses into the box is a boundary, and each has a section below: what crosses
it, what the engine checks, and what's left to the site.

### Senders: the listeners

- **What crosses:** bytes from anyone who can reach the port: MLLP frames, HTTP requests, files
  in a folder or on an SFTP server.
- **What the engine does:** with `allow:`, a connection from an address not on the list is closed
  before anything is read from it; with `tls.clients`, a sender without a certificate from the
  named CA (and subject) is refused in the handshake. A message is parsed for its keys and stored;
  nothing in it is ever executed. Malformed input gets an error answer (`AE`, `400`) and nothing
  else, checked by fuzzing every parser a sender reaches (0.9.2). What a sender can make the
  engine hold is bounded (0.9.3): a message up to its source's `max_message_mb` (16 MB by
  default; larger closes the connection or is answered `413`), up to
  `listeners.max_connections` connections per port (1,000), an HTTP request's head within 30
  seconds, and XML nested at most 256 deep ([listeners' limits](../nuances/listeners.md)).
- **What's left to you:** a firewall. MLLP itself has no authentication: on a network where
  anyone can reach the port, `allow:` and client certificates are what say who a sender is. A
  sender that's let in can still use its share of those limits: a port reachable by anyone can be
  kept full by anyone, so `allow:` is what keeps a flood on one port from one source.

### Receivers: the connections the engine makes

- **What crosses:** messages out, answers (ACKs, HTTP responses) back.
- **What the engine does:** TLS is verified with the server's own trust store plus the `ca:` you
  name, the name checked against the host; nothing in an answer is run. `fetch()` and `api()`
  responses are capped at 16 MB.
- **What's left to you:** turn on TLS wherever the receiver supports it (a plain MLLP connection
  sends PHI in the clear, as it does from every engine).

### Interface code: the sandbox

- **What crosses:** your project's TypeScript, which the engine runs on every message.
- **What the engine does:** code runs in V8 with no file system, no network and no process access
  of its own. It reaches the outside only through the engine's services: `db("name")` and
  `api("name")` to resources named in `resources.yaml` (their passwords and tokens never enter
  V8), `fetch()`, `env()` and `secret()`. Modules load only from the project folder (a path,
  `..` or a link leading out of it is refused) and the built-in SDK; remote imports are refused.
  `fetch()` never reaches a link-local address (a cloud's metadata service), and with
  [`fetch.allow`](../reference/config/ductus.md#fetchallow) only the hosts it lists; an `api()`
  call follows a redirect only on its own host, so its token goes nowhere else
  ([`fetch()` and redirects](../nuances/databases-and-apis.md#fetch-reaches-only-what-fetchallow-lists-and-never-a-link-local-address-level-3)).
  Code that runs too long or fills its heap is stopped and its interface held
  ([runaway scripts](../nuances/runaway.md)).
- **What's left to you:** code review. The sandbox keeps code from reaching *the server*; it
  can't keep code from doing what code is for, which is reading and sending messages. Within a
  project, code is trusted alike: any interface's code may use any of its databases, APIs and
  secrets, and interfaces in the shared pool share a global scope
  ([nuance](../nuances/shared-pool.md#interfaces-share-a-global-scope-level-2)), so one
  interface's code can change what another's sees (`isolation: dedicated` gives an interface an
  isolate of its own). A developer can send a message anywhere `fetch()` reaches (set
  `fetch.allow` to make that a list) and can `console.log` a whole message into the engine's log
  ([lines from interface code](logs.md#lines-from-interface-code)). Deploy through a reviewed
  release ([releases and the gate](releases.md)), and keep production's `console:` at `warn`
  (`ductus validate` warns about a call that logs a whole message, `DUC209`).

### People: the API and the console

- **What crosses:** HTTP requests from browsers and scripts, with a session cookie or a token.
- **What the engine does:** every operation has one row in a table of who may call it, checked
  on every call (a test calls each one as the caller just below its row and expects a refusal),
  and refusals are logged; tokens and sessions are stored only as hashes; passwords as argon2id,
  checked against the most common breached ones, with a lockout after repeated failures; a
  session cookie is `__Host-`, `HttpOnly`, `Secure`, `SameSite=Strict`, and a change made with it
  needs a header other sites can't send; the console's pages carry a content security policy
  that runs only the engine's own scripts, and every API answer tells the browser not to store,
  sniff, frame or run it. Reading a payload, a message's ordering key (usually an MRN) or its full error text needs
  the `payloads` permission, and a payload read is written to the audit log before it's shown.
  Every change (a resend, an edit, a pause, an account, a sign-out) is written to the audit log
  in the same transaction as the change, or before it, and the change is refused when its row
  can't be written.
- **What's left to you:** TLS on the API ([`api.tls`](../reference/config/ductus.md#apitls))
  whenever it listens beyond `127.0.0.1`, or a TLS proxy in front; the directory's groups kept
  current; a second factor in front of the engine where you require one (Ductus has none yet:
  [accounts](../configure/people.md#accounts)). Control ids (MSH-10) are shown without `payloads`
  ([reading payloads is a permission](../nuances/people.md#reading-payloads-is-a-permission-not-part-of-a-role-level-4)).

### The database

- **What crosses:** everything: messages, accounts, the audit log, what runs.
- **What the engine does:** connects over TLS when the server offers it, and verifies the server
  when you ask (`sslmode=verify-full`, [TLS to the database](../install/postgres.md#tls-to-the-database));
  parameters are always bound, in the engine's own statements and in `db()`. Its login owns its
  own database and nothing more: no superuser, no `CREATEDB` or `CREATEROLE`
  ([the login](../install/postgres.md#the-login-and-its-database)). It has to be the owner, not a
  login with only reads and writes, because the engine makes and drops partitions every hour; a
  read-only login serves the commands that only read.
- **What's left to you:** the database is inside the trust boundary. Whoever has the engine's
  login, or the DBA's, can read every message and rewrite the audit log, so: encryption at rest
  (the disk's or the cloud's), backups that are protected like the database, the login kept as a
  secret, and `verify-full` when the database is on another server.

### The server

- **What the engine does:** on Linux, the package's systemd unit runs it as its own `ductus`
  user, with no capabilities, a read-only system, no home folders, only `/var/lib/ductus`
  writable and only the system calls a service needs (`systemd-analyze security ductus` scores
  it; the package test fails if the score rises)
  ([what the package installs](../install/linux.md#what-the-package-installs)); on
  Windows, as a service account of its own ([the service's account](../install/windows.md#the-services-account)).
  Secrets are encrypted in the project (ChaCha20-Poly1305, each value bound to its name and
  environment) and decrypted only in the engine's memory, when used. Private key files the engine
  writes (`ductus cert`) are its owner's only, a release refuses to carry one, and a key file any
  account on the server can read is warned about at start.
- **What's left to you:** everything else. Someone with root, or with the engine's account, has
  the secret key and the engine's memory, and so everything the engine can reach (decrypted
  secrets aren't wiped from memory after use: against that account it would change nothing). Patch the
  server, encrypt its disk, limit who signs in to it, and keep `DUCTUS_SECRET_KEY` where your
  other production secrets live ([secrets](../configure/environments.md#secrets)).

## The audit

v0.9 reviews every boundary above before anyone is asked to trust Ductus with patient data in
production.

**Against what:** [OWASP ASVS 5.0](https://owasp.org/www-project-application-security-verification-standard/),
level 2, for the API, the console, sessions and tokens (it's the standard security questionnaires
and penetration testers name), and this threat model for what ASVS doesn't cover: MLLP and HL7
senders, the script sandbox, engines sharing a database. The result is a table of each requirement
and threat with *met*, *not applicable* or a finding, and the code or test that shows it.

**In what order:** the machines first (dependency advisories and licenses checked in CI and daily,
Dependabot, CodeQL, secret scanning, an image scan, fuzzing every parser), so the people's review
starts from a clean baseline. Then the review, one boundary at a time:

| Part | What |
|---|---|
| 0.9.1 | This page, the severity scale below, [`SECURITY.md`](https://github.com/thorst/ductus/blob/main/SECURITY.md) |
| 0.9.2 | The automatic checks below, and fuzz targets for every parser a sender reaches (MLLP framing, HL7, the link, intake's XML, JSON, CSV and fixed-width keys, a file's records) |
| 0.9.3 | The script sandbox (each service, the module loader, the runaway guard), the listeners and denial of service, secrets and keys at rest and in memory |
| 0.9.4 | The API, console, sessions and tokens against ASVS level 2; the database login and the server's hardening |
| 0.9.5 | Patient data outside the message store: a test sends a patient whose name fails in every way that has an error text, then searches the log, the API without `payloads`, metrics, alert mail and webhooks for it (`scripts/demo-canary.sh`, on every change) |
| 0.9.5 | Patient data in logs and errors: a test that sends a marker in every field and fails if it shows up anywhere it shouldn't |
| 0.9.6 | How a vulnerability is answered: advisories, a procedure to patch a dependency yourself, and a timed drill |
| 0.9.7 | Two items carried from earlier milestones: scheduled backups for the Windows Postgres, OpenTelemetry traces |
| 0.9.8 | An attack demo against a running engine, the findings table clean, 0.9.0 released |

**How serious a finding is**, decided before the findings so none is argued down afterwards:

| Severity | What it means | Example |
|---|---|---|
| **Critical** | Patient data or a secret readable, or changeable, without the right permission, by someone with no account; or code running outside the sandbox | A message that makes the engine run code it carries; a payload readable with no token |
| **High** | The same, needing a valid account of any role; or the engine stopped, or its memory exhausted, from the network without an account | A viewer reading payloads without `payloads`; a sender that crashes the engine with one message |
| **Medium** | A weakness that needs another failure first, or exposes something less than patient data or a secret | A missing security header; an error text that names an internal host |
| **Low** | Defence in depth, hardening, documentation | A systemd setting that could be tighter |

The rule sets the severity; anything reachable from the network also gets a
[CVSS 4.0](https://www.first.org/cvss/v4.0/) base score for its advisory, since that's the number
scanners and advisories carry. Where the two seem to disagree, the rule wins: CVSS weighs data
in general, and here a single patient's record is what matters.

**What happens to a finding:** it's tracked privately until a release fixes it. Critical and high
findings are fixed in the part that finds them, each with a test that fails without the fix;
medium and low ones go on the roadmap. A fixed finding that a release had gets a published
advisory (GitHub's security advisories) saying which versions, whether a setting avoids it until
you upgrade, and which release fixes it. v0.9 ends with no open critical or high findings.

## The automatic checks

What runs without anyone remembering to, in the [public repository](https://github.com/thorst/ductus)'s
CI. Each fails loudly; none is advisory-only.

| Check | What it catches | When | Where it fails |
|---|---|---|---|
| [cargo-deny](https://embarkstudios.github.io/cargo-deny/) (`deny.toml`) | A Rust crate with a published vulnerability ([RustSec](https://rustsec.org/)), an unsound or yanked version, a license outside the allowed list, a crate from anywhere but crates.io (and our one pinned fork), OpenSSL coming back in | Every push; every day against `main` and the latest release | The `supply-chain` job; the daily run opens an issue |
| `npm audit` | The same for the packages the web UI and the VS Code extension ship | Every push; every day | Same |
| [Dependabot](https://docs.github.com/code-security/dependabot) | Newer versions of everything above, the workflows' actions and the image's base images: security updates as soon as an advisory names one, the rest grouped once a week | Weekly, and on an advisory | A pull request, tested by CI like any change |
| [CodeQL](https://codeql.github.com/) | Known insecure patterns in the Rust, the TypeScript and the workflows | Every push; weekly | The repository's code scanning alerts |
| Secret scanning, with push protection | A credential committed by mistake | Every push (GitHub refuses it) | The push itself |
| [Grype](https://github.com/anchore/grype) on the container image | A vulnerability with a fix in the image's Debian packages or the binary's crates | Every push | The `packaging` job |
| Fuzzing ([ClusterFuzzLite](https://google.github.io/clusterfuzzlite/), `fuzz/`) | An input that crashes, hangs or exhausts a parser: MLLP framing, HL7, the link, intake's keys, a file's records, interface.yaml | Ten minutes every push; an hour every night | The `Fuzz` workflow, with the input |
| [OpenSSF Scorecard](https://securityscorecards.dev/) | The repository's own practices (pinned dependencies, code review, signed releases, fuzzing, a security policy) | Every push; weekly | Its public score and code scanning alerts |

Every action a workflow uses is pinned to a commit, and every base image to a digest: a tag that
someone moves can't change what CI runs or what the image is built from. Releases are attested
([build provenance](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations)),
with an SBOM of every crate and package beside them.

A check that names something which can't reach Ductus (a vulnerable function we never call, say)
is silenced in `deny.toml` or `.grype.yaml` with the advisory's id, the date it was looked at and
why; the reasons are public in those files.

**After v0.9:** the automatic checks keep running on every push and every day. A paid outside
penetration test and code review follow once there's income to pay for one; the audit table is
where it starts.
