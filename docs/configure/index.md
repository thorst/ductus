# The project

Everything an engine runs is in one folder of plain files, the **project**: its interfaces, their
code and tests, and a few files of settings. It lives in Git, so every change is reviewed,
recorded and can be undone; the engine runs what's in the folder, and never writes there.

**Why files and Git** rather than settings in a database behind a GUI: a change is a diff someone
reviews before it goes live, the history says who changed what and why, the same project runs
in test and production with only its environment's values differing, and rolling back is a
`git revert`. Nothing about an interface exists only inside a running engine.

## The layout

```text
hospital/
├── ductus.yaml                    the project's settings: retention, the API, sign-in, alerts
├── resources.yaml                 what interfaces share, by name: databases, servers, APIs, certificates
├── docs-schema.yaml               your company's own documentation fields (optional)
├── environments/
│   ├── dev.yaml                   each environment's values: hosts, ports, paths
│   ├── test.yaml
│   └── prod.yaml
├── secrets/
│   ├── dev.json                   each environment's secrets, encrypted (committed)
│   └── prod.json
├── interfaces/
│   ├── adt-in/
│   │   ├── interface.yaml         one interface: where messages come from and go
│   │   ├── transform.ts           its code (optional)
│   │   ├── transform.test.ts      its tests
│   │   └── fixtures/              sample messages the tests read
│   └── orders-to-lab/
│       └── …
└── lib/                           code several interfaces import (optional; any name)
```

| File | What it holds | Page |
|---|---|---|
| `interfaces/<name>/interface.yaml` | One interface: its source, format, destinations, and how messages are delivered, kept and watched. | [interface.yaml](interface.md) |
| `resources.yaml` | Databases, SFTP servers, HTTP APIs, directories and certificates, each defined once by a name that interfaces and code use. No address or credential is ever written in an interface or its code. | [resources.yaml](resources.md) |
| `ductus.yaml` | Settings for the whole project and the engine that runs it. Optional: every setting has a default. | [ductus.yaml](ductus-yaml.md) |
| `environments/<env>.yaml` | The values that differ between environments (`${NAME}` in the other files). | [Environments](environments.md) |
| `secrets/<env>.json` | Passwords, tokens and keys, encrypted (`${secret:NAME}`). | [Secrets](environments.md#secrets) |
| `docs-schema.yaml` | Documentation fields your company keeps about interfaces, beyond Ductus's own. Optional. | [Documentation fields](documentation-fields.md) |

`ductus init` makes a new project with all of these but `docs-schema.yaml` and `secrets/`, and one
interface; `ductus new interface <name> --source mllp|http|file|sftp|schedule|internal` adds
another, with its code, a test and a sample message, on a free port (for `internal`, it prints
the line the sending interface needs).

## How the engine reads it

At start, the engine reads `ductus.yaml`, then the environment it was started with
(`DUCTUS_ENV`, or `--env`), fills every `${NAME}` and `${secret:NAME}` in from it, reads
`resources.yaml`, then every `interfaces/*/interface.yaml`, and loads each interface's code. Any
mistake stops the start with the file and what's wrong: a typo in a setting's name too, since
every file refuses keys it doesn't know. The engine doesn't read its configuration again by itself while
it runs (only certificate files, every minute, so a renewal needs no restart); a change takes
effect at the next start, or with `ductus reload` (`systemctl reload ductus` on Linux), which
applies it in place where it can
([deploying](../nuances/upgrades.md#deploying-project-changes-systemctl-reload-level-1)).

`ductus validate` reads it the same way without starting anything, for an environment
(`--env prod`), and also type-checks every interface's code with TypeScript 7's compiler, which
ships beside the engine in every package. Run it before every commit, and in CI; with `DUCTUS_DATABASE_URL` set it also
checks the project against the database, reading only. `ductus test` runs every interface's
tests.

## In your editor

`ductus types` (which `ductus test` and `ductus validate` also run) writes what VS Code needs into
the project:

- `.ductus/types/`: the SDK's typings, so `transform.ts` knows `Message`, `db()`, `api()` and
  every HL7 field's name, and `tsconfig.json` pointing at them;
- `.ductus/schema/`: a JSON Schema for each configuration file, and `.vscode/settings.json`
  mapping them to the files (unless it already maps them elsewhere).

With Red Hat's YAML extension, every setting then completes as you type, shows its description
(the same text as the [reference](../reference/config/index.md)) on hover, and is underlined when
it's wrong. They come from the `ductus` you have installed, so they match the engine that will
run the project: run `ductus types` again after an upgrade. `.ductus/` isn't committed (the
`.gitignore` from `ductus init` leaves it out).

## Finding where something is: ductus find

**What:** `ductus find` (1.4.2) searches everything the project says: interfaces, destinations,
assets, owners, applications and vendors by name; variables and secrets by name; settings and code
by line, with the file and line.

```console
$ ductus find provider_db
assets (1)
  provider_db  database, localhost:5432 Postgres

variables (1)
  environments/dev.yaml:5  PROVIDER_DB_HOST

secrets (1)
  secrets/dev.json:5  PROVIDER_DB_PASSWORD

settings (3)
  resources.yaml:3  provider_db:
  resources.yaml:5  host: ${PROVIDER_DB_HOST}
  resources.yaml:8  password: ${secret:PROVIDER_DB_PASSWORD}

lines of code (2)
  interfaces/adt-to-billing/billing.ts:31  const row = await db("provider_db").one<{ npi: string }>("SELECT npi FROM providers WHERE ehr_id = $1", [ehrId]);
  interfaces/adt-to-billing/billing.ts:32  if (!row) throw quarantine(`provider ${ehrId} has no NPI in provider_db`);
```

**When:** before renaming something, when a colleague asks "where is that port set?", or when an
error names a host and you want the interface. Every word has to be there, in any order, ignoring
case. `--in setting` keeps one group (`interface`, `destination`, `asset`, `owner`, `application`,
`vendor`, `variable`, `secret`, `setting` or `code`), `--limit 5` the first five of each, and
`--json` prints them for a script. It exits 1 when nothing is found, as `grep` does
([`ductus find`](../reference/cli/find.md)). It works on a project that doesn't load, too: an
interface with a mistake, or a secret that isn't set where you run it, is named, and its text is
searched all the same.

**Why not `grep`?** It knows what it's reading. It says which interface a line belongs to, finds an
owner or a vendor once however often it's written, leaves out tests and fixtures (sample messages),
and never prints a secret: a password written out in a file shows as `…`
([the rules](../nuances/web-ui.md#find-hides-what-may-be-a-secret-and-never-looks-in-messages-level-2)).

The console has the same search in its header, over the project the engine runs
([Find](../operate/console.md#find-the-box-on-every-page)).

## Values written once

Two rules keep a project readable as it grows:

- **Anything that differs between environments is a variable** (`${LAB_HOST}`), defined in each
  `environments/<env>.yaml`. The interface itself is the same file in test and production.
- **Anything an interface connects to that others might too is a resource**, by name: code says
  `db("patient_db")`, a destination says `api: billing`, a certificate is `ductus-mllp`. When the
  database moves, one line changes, and `ductus impact` can say which interfaces it touches.
