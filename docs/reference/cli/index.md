# Command line

`ductus` is one program: the engine (`ductus run`), the tools around it (`validate`, `test`, `doctor`, `replay`), and the commands that talk to a running engine through its REST API (`status`, `drain`, `pause`; these need a token, `--token` or `DUCTUS_TOKEN`). Every command explains itself with `--help`; these pages say the same, with every option.

Options can also come from the environment (the variable each one names), or from a file of `NAME=value` lines given with `--env-file`, which the Linux packages and the Windows service use (`/etc/ductus/ductus.env`, `C:\ProgramData\Ductus\ductus.env`).

| Command | What it does |
|---|---|
| [`ductus init`](init.md) | Start a new project: settings, environments, resources and a first interface, ready for `ductus test`. |
| [`ductus run`](run.md) | Run every interface in a project. |
| [`ductus dev`](dev.md) | Run the project with a Postgres of its own, for local development: nothing to install. |
| [`ductus test`](test.md) | Run each interface's `*.test.ts` files. |
| [`ductus try`](try.md) | Run one message through an interface's code, every destination, and show what each would do with it now: sent (and what), filtered and why, quarantined and why. |
| [`ductus history`](history.md) | One timeline of who changed an interface, what and why, newest first: the git commits that changed its files (its interface.yaml, its code and the shared files it imports, every version's), the deployments that changed its code (who, why, from which commit, and a ⚠ when one may have undone someone else's change), the audit log's entries naming it (pauses, resends, retention) and its documentation's changes. |
| [`ductus validate`](validate.md) | Check configs, code loading and TypeScript types for an environment (exits 1 on problems). |
| [`ductus upgrade`](upgrade.md) | Before an upgrade, run with the new version's binary (from the portable archive, on the server or beside it), reading only: the migrations its start would apply and how big the tables they work through are, the engines on the database and their versions, the project validated against the database and its tests run with the new SDK, deprecated settings in use. |
| [`ductus release`](release.md) | Make a release of the project: one file (a .tar.gz) holding exactly what HEAD's commit has (the project's folder of it), every interface's code version, the project version, who made it, why, from which commit (with its whole history) and the tests' result. |
| [`ductus deploy`](deploy.md) | Deploy a release to an engine in release mode (`ductus run --releases`): the engine holds it against what runs there (the "replaces" check: refused when it would undo someone else's work), runs the gate (`ductus release check`) against its environment unless a recent passing check can be reused, then applies it **in place** when only interfaces' code, destinations and destination settings change, or interfaces are added or removed (those interfaces take their new code, start or stop between two messages; the others never pause), else hands over to an engine running it (receiving never stops; the answer says which change needed it). |
| [`ductus replay`](replay.md) | Run a period's messages through this version's code again, sending nothing, and compare what each destination's code decides (sent and what, filtered, quarantined) with the installed version run beside it, with what was recorded, and with kept outputs (`save_output`): the evidence a change board asks for before an upgrade or a code change. |
| [`ductus handover`](handover.md) | Hand the running engine over to a new one on the project (or release) as it is now, refusing no connection: a reload. |
| [`ductus reload`](reload.md) | Apply the project folder as it is now to the running engine (folder mode), in place: only the interfaces whose files or settings changed take the change (between two messages, or restarting alone; added ones start, removed ones stop), every other interface goes on untouched. |
| [`ductus new`](new.md) | Create something new in a project. |
| [`ductus ports`](ports.md) | List the ports and HTTP routes a project listens on, the hosts it connects to, and port conflicts, for an environment (exits 1 on conflicts). |
| [`ductus assets`](assets.md) | The things interfaces share, and what uses each: databases, APIs, SFTP servers, directories, certificates and keys (resources.yaml), and shared code. |
| [`ductus find`](find.md) | Everything the project says with some words in it: interfaces, destinations, assets, owners, applications and vendors by name; variables and secrets by name (never a value); settings and code by line, with the file and line. |
| [`ductus impact`](impact.md) | Which interfaces a vendor, application or host touches, how, and who owns them: for a vendor breach or a VPN/IP change. |
| [`ductus doctor`](doctor.md) | Check every connection the project needs, from this server: DNS, TCP (with the address a firewall request needs), TLS (certificate, expiry), then each system's own login. |
| [`ductus docs`](docs.md) | The company-defined documentation fields (`docs-schema.yaml`) and their values (`custom:`) for every interface, destination and resource. |
| [`ductus owners`](owners.md) | Who owns which interface, destination and resources.yaml entry (`about.owner`, `owner` on a destination someone else owns, `owner` in resources.yaml), and, with a database, whether each owner is an account (username, email or display name), a team in `owners:` or nobody. |
| [`ductus user`](user.md) | Manage the people who sign in (in the engine's database; that is how the first admin is made). |
| [`ductus license`](license.md) | The license: which build this is and what its installed license file grants, or install one (`ductus license install FILE`). |
| [`ductus token`](token.md) | Manage REST API tokens (in the engine's database). |
| [`ductus audit`](audit.md) | The audit log (who did what), straight from the engine's database. |
| [`ductus export`](export.md) | Write this engine's database, without its messages, to one file for a new database (`ductus import`): people, tokens, pauses, file pickup's progress, dedupe keys, alerts, the deploy history and the audit log. |
| [`ductus import`](import.md) | Write a `ductus export` file into a new, empty database, before any engine starts on it: its tables as the export's version had them, the rows, then this version's later migrations. |
| [`ductus drain`](drain.md) | Stop taking new messages and deliver what's stored (for upgrades without a handover and server moves): MLLP listeners close, queued HTTP answers 503, file pickup and schedules pause. |
| [`ductus resume`](resume.md) | Take new messages again after `ductus drain`; or, with an interface, resume its paused destination (it sends its backlog in order), with --key one paused key (what it held is sent first, in order), or with --link its paused links. |
| [`ductus pause`](pause.md) | Pause a destination at once: nothing is sent or retried until `ductus resume <interface> [destination]`; messages keep queueing. |
| [`ductus resend`](resend.md) | Send a period's messages again to one destination: what it quarantined (the default), what it didn't get (--missing: also filtered, and messages from before the destination was added, the backfill), or everything (--all: a receiver lost what it got). |
| [`ductus console`](console.md) | Give one interface a `console` level of its own for a while, to look into something in production without a deploy: which of its code's `console` lines reach the engine's log. |
| [`ductus retention`](retention.md) | How long each interface keeps its messages (`retention:` in interface.yaml), changes in progress, shorter values waiting for a confirmation, each archiving interface's archive (`archive:`: how much, how small, how far behind, its windows and any waiting for a confirmation), expired partitions that had to stay, and what goes in the next 7 days (1.3.5: partitions that drop, and what each archive purges). |
| [`ductus storage`](storage.md) | What each interface stores (1.3.5): messages and bytes a day over the last 7 and 28 days, by message type; the hot store on disk now and the size it settles at at that rate; each archive's size now and in 30, 90 and 365 days. |
| [`ductus search`](search.md) | Find messages in the hot store and the archive (1.3.4), newest first: when, which interface, status, where it is (`hot`, `archived`, or both) and whether its payload is still kept. |
| [`ductus hotspots`](hotspots.md) | Where each destination's backlog sits: the lanes messages wait in (the ordering key's hash), the first message of each (key, age, attempts, last error), and which worker a failing message holds up. |
| [`ductus archive`](archive.md) | The archive (`archive:` on an interface): `ductus archive replay` queues archived messages again as new messages (the official build, 1.3.7). |
| [`ductus alerts`](alerts.md) | Alerts (`alerts:` in ductus.yaml): what is open, from the running engine's REST API (viewer token); or `ductus alerts test <channel>`, which sends a test notification straight from ductus.yaml (no engine needed: check the mail server or webhook before going live). |
| [`ductus report`](report.md) | Put what the engine left about a problem in one file to read and send us: `ductus report hang` (1.2.10), after the service ended a hung engine or the log said its scheduler stalled. |
| [`ductus secret`](secret.md) | Manage encrypted secrets (secrets/<env>.json; key in DUCTUS_SECRET_KEY). |
| [`ductus cert`](cert.md) | Certificates for `tls:` on listeners (`certificates:` in resources.yaml). |
| [`ductus service`](service.md) | The Windows service (as an administrator). |
| [`ductus api-spec`](api-spec.md) | Print the REST API's OpenAPI document (the same as `GET /api/v1/openapi.json`, without a running engine). |
| [`ductus api`](api.md) | APIs both ways: a key for an `apis:` entry with `oauth2:` that signs its token requests (SMART Backend Services) and the public half to register with the server; and the OpenAPI document of the project's HTTP sources, for the partners who call them. |
| [`ductus types`](types.md) | Write what an editor needs to help with the project, for the version installed: the SDK's typings (.ductus/types) and a tsconfig.json for the interfaces' code, and the configuration files' schemas (.ductus/schema) with VS Code's settings pointing at them, for completion, descriptions on hover and mistakes underlined in interface.yaml, resources.yaml and ductus.yaml. |
| [`ductus status`](status.md) | Show message counts by interface and status (from the database, also while the engine is down); with a token, also each interface's and destination's health from the running engine (silent, behind, stalled, paused, catching up...). |
| [`ductus bench`](bench.md) | Measure what this machine and its database do with the real engine, and what the numbers mean for sizing: durable commits, the round trip to the database, messages stored per second over MLLP (strict on 1 and 16 connections, relaxed on 16) with each ACK's wait and delivery's pace, fan-out to 1, 5 and 25 destinations, a CSV file's rows, HTTP respond mode, the guides' ORU transform per CPU thread, and the memory of 100 and 1,000 idle interfaces. |
| [`ductus gen`](gen.md) | Send synthetic ADT messages over MLLP. |
| [`ductus sink`](sink.md) | Receive messages over MLLP, ACK them, and verify per-patient ordering. |

## Options for every command

| | What it does | Default | Environment |
|---|---|---|---|
| `--env-file <FILE>` | Read settings from this file (`NAME=value` lines, the names of the DUCTUS_* variables); variables already set win. Read before anything else, in `main`. |  | `DUCTUS_ENV_FILE` |
