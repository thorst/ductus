# Releases and the gate

A **release** is one file holding exactly what a commit of your project has, with every
interface's code version, who made it, why, from which commit, and whether its tests passed. The
**gate** (`ductus release check`) checks a release against an environment (its values, secrets
and database) before anything deploys it, and changes nothing. This page is for whoever ships
changes: a developer, a release manager, a CI pipeline.

You make releases, check them from a shell or CI,
[store them on an engine](#store-a-release-on-an-engine) and have it check them against its own
environment, [deploy them](#deploy-a-release) to an engine in release mode (Linux, Windows,
containers), [promote them and roll back](#promote-and-roll-back), from a shell or from
[the web UI's Releases page](#from-the-web-ui-the-releases-page). An engine in folder mode deploys
as before (`git pull` and `ductus reload`, in place by the same rules as a release:
[applying the folder](deployments.md#applying-the-folder-ductus-reload)).

**When not to bother:** a project you deploy only to your own machine with `ductus dev`. A
release earns its place once code goes through review, or to more than one environment.

## Make a release

In the project's folder, with everything committed:

```text
$ ductus release -m "first release"
running the tests on what the release carries…
release 7427b4d0a2b8 of integrations
  1 interface(s), 13 file(s), 7.6 KB unpacked, 4.3 KB as a release
  from commit c2c4f61764b6 on branch main (1 commit(s) of history carried)
  tests: 1 passed (environment dev) in 0.0 s
  project version 56cb5df5ea64
wrote ~/integrations/.ductus/releases/integrations-7427b4d0a2b8.tar.gz (0.1 s)
check it against an environment: ductus release check ~/integrations/.ductus/releases/integrations-7427b4d0a2b8.tar.gz --env prod
```

That project is `ductus init`'s (one interface) in git; the outputs on this page are the demo's
([below](#try-it)), whose interface is named `release-demo-adt`. What `ductus release` did, in
order:

1. **Took HEAD's files** from git's own store: the project's folder of the commit (a project
   inside a bigger repository is just its folder), not the files on your disk. A Windows
   checkout, whose files have CRLF line ends, gives the same release as a Linux one.
2. **Refused what a release mustn't carry** (below): files not committed, a private key, code
   imported from outside the project, a symbolic link or a submodule.
3. **Unpacked them into a temporary folder** and worked out every interface's
   [code version](deployments.md#the-code-version) there, loading the code as an engine's start
   does. The versions describe exactly what the release carries, never what happens to be on
   your disk.
4. **Ran the tests there** (`ductus test`, as a separate process, `--env dev` unless you say
   `--env`) and refused to make the release if one failed.
5. **Wrote the file**, `.ductus/releases/<project>-<id>.tar.gz` (`.ductus/` is in the
   `.gitignore` `ductus init` writes; `--out` writes it elsewhere).

| Option | What it does |
|---|---|
| `-m "why"` | The reason, carried in the release and shown by every check of it |
| `--uncommitted` | Carry files that aren't committed as they are in the folder, instead of refusing; the release lists them and every check says so with a ⚠ |
| `--no-tests` | Don't run the tests; the release says so, and the gate then runs every interface's |
| `--over RELEASE` | The release this one replaces (its whole id or its file): recorded for the deploy's "whose work would this undo" check when the project isn't in git |
| `--env NAME` | The environment the tests run in (default `dev`); the release is the same for every environment ([nuance](../nuances/releases.md#the-tests-at-release-time-run-in-dev-level-3)) |
| `--out PATH` | A folder, or the file to write |
| `--json` | The manifest as one JSON document, with the file's path, size and time: for CI |

Every option of both commands: [`ductus release`](../reference/cli/release.md).

In CI, let `ductus release` be the test step: it runs the tests on exactly what it carries, and
records that they passed, so each environment's gate then runs only the tests of what changes
there.

```text
ductus release -m "$CI_COMMIT_TITLE" --json --out dist/
```

(`--out` makes a folder that ends with `/` when it's missing.) **When not to use `--no-tests`:**
in a pipeline that ships. A release made without its tests makes every gate run every
interface's tests, and says so wherever it goes.

### What a release refuses

Each refusal names the files and says what to do. None of them writes anything.

| Refused | Why | What to do |
|---|---|---|
| A file changed, deleted, added or new and not ignored, not in HEAD | The release is the commit: a file only on your disk would ship code nobody can find in git ([nuance](../nuances/releases.md#a-release-is-the-commit-not-the-folder-level-1)) | Commit it; add it to `.gitignore` if it's yours alone; or `--uncommitted` to try a release out |
| A private key (a PEM `PRIVATE KEY`, or a `.key`, `.p12`, `.pfx`, `.jks` file) | A release is copied to CI and servers: the key would be readable by everyone handling it ([nuance](../nuances/releases.md#a-committed-private-key-refuses-the-release-level-1)) | `git rm --cached <file>`, keep keys out of the project, name them in resources.yaml by a path on the server |
| Code imported from outside the project | The release can't carry it; each server would run whatever it has at that path ([nuance](../nuances/releases.md#code-imports-only-the-projects-own-files-level-2)) | Move it into the project (`lib/`) |
| A failing test | A release is something you'd ship | Fix it, or `--no-tests` (said in the release) |
| A symbolic link or a git submodule | A release carries files only | Commit the file itself |

A change not committed, as it reads:

```text
$ ductus release
Error: 1 file(s) in the project aren't committed:
  interfaces/adt-in/archive.ts
a release is HEAD's commit: commit them (or add them to .gitignore), or make it with `--uncommitted` to carry them as they are (the release then says so)
```

## The release id

The id is a SHA-256 hash of the files the release carries, shown as its first 12 hex characters
(`7427b4d0a2b8`). **The same commit always gives the same id**: made again tomorrow, made by
someone else, made on Windows from a CRLF checkout, made with a different `-m`. A change to any
file the release carries (a test, a fixture, the README) gives another id. That's what makes an
id worth comparing: "is prod running what test ran?" is "same id?"
([nuance](../nuances/releases.md#the-same-commit-gives-the-same-release-id-whatever-the-reason-or-the-machine-level-2)).

It's not the archive's checksum: the archive also holds who made it and when, so two archives of
one commit differ in bytes and share an id. To check one by hand, the id is over lines
`sha256sum` prints, every file under `project/` in path order:

```text
ductus release 1
<sha-256 of the file>  ductus.yaml
<sha-256 of the file>  interfaces/adt-in/archive.ts
…
```

Texts count as code versions count them: without a byte order mark, with `\n` line ends. A file
that isn't text (an image, a spreadsheet, a CSV in Latin-1) is carried and counted byte for byte
([nuance](../nuances/releases.md#texts-are-carried-normalized-other-files-byte-for-byte-level-3)).

## What's in the file

A gzipped tar any tool opens (`tar tzf`, 7-Zip, Windows' own `tar`), in this order:

| Entry | What |
|---|---|
| `release.json` | The manifest (below): always first, so a tool can read it without unpacking the rest |
| `ancestry` | The commit's whole history: 20 bytes per commit, sorted. A deploy uses it to tell a colleague's merged work from work your release would undo |
| `project/…` | The project's files, as committed |

`ductus init`'s project as a release (its interface renamed `release-demo-adt`, as the demo
does):

```text
$ tar tzf integrations-7427b4d0a2b8.tar.gz
release.json
ancestry
project/.gitignore
project/.vscode/launch.json
project/.vscode/settings.json
project/README.md
project/ductus.yaml
project/environments/dev.yaml
project/environments/prod.yaml
project/interfaces/adt-in/archive.test.ts
project/interfaces/adt-in/archive.ts
project/interfaces/adt-in/fixtures/sample.hl7
project/interfaces/adt-in/interface.yaml
project/resources.yaml
project/tsconfig.json
```

and its manifest, as `ductus release --json` prints it (which adds `file`, `size` and
`seconds` at the end):

```json
{
  "format": 1,
  "id": "7427b4d0a2b8278bf690c521e050e0537f82201819b758123d218bd45105e2bd",
  "project": "integrations",
  "made": {
    "at": "2026-12-08T18:05:05Z",
    "by": "todd",
    "host": "DESKTOP-GCT6E6V",
    "reason": "first release",
    "binary": "0.9.0",
    "platform": "linux-x86_64"
  },
  "git": {
    "commit": "ff04d06ed9750071d52b06dd4fc4b4653d3265f8",
    "branch": "main",
    "commits": 1
  },
  "over": null,
  "project_version": {
    "version": "56cb5df5ea64df483e884224448ff268c2936d426689e8c7f5fdd8fd02c78392",
    "files": [
      "ductus.yaml",
      "environments/dev.yaml",
      "environments/prod.yaml",
      "resources.yaml"
    ]
  },
  "interfaces": {
    "release-demo-adt": {
      "version": "dc57f91f79d2e319005d9c733f8106f53079404c7b503fc01b14573358e175a7",
      "files": [
        "interfaces/adt-in/archive.ts",
        "interfaces/adt-in/interface.yaml"
      ],
      "parts": {
        "source": [],
        "destinations": {
          "archive": [
            "interfaces/adt-in/archive.ts"
          ]
        }
      }
    }
  },
  "tests": {
    "ran": true,
    "environment": "dev",
    "passed": 1,
    "failed": 0,
    "ms": 60
  },
  "files": 13,
  "bytes": 7798
}
```

The same id as the release above, made from another clone of the same files at another time:
that's the point of it.

| Field | What |
|---|---|
| `interfaces` | Each interface's [code version](deployments.md#the-code-version), its files, and which files each part (source, each destination) runs |
| `project_version` | One hash over the project's own files, which belong to no interface: `ductus.yaml`, `resources.yaml`, `docs-schema.yaml`, `environments/`, `secrets/` (encrypted; each environment's key stays on its servers). A release that only changes `resources.yaml` changes this and no code version |
| `git` | The commit, the branch it was made on (none on a detached HEAD without `--branch`), how many commits `ancestry` holds, and the project's folder in the repository when it isn't the top |
| `uncommitted` | Files carried as they were in the folder (`--uncommitted`) |
| `over` | The release it replaces (`--over`) |
| `binary` | Files carried byte for byte (not text) |
| `made` | Who (the account that ran it), on which machine, when, why, and with which Ductus |

## The gate: `ductus release check`

Before a release goes to an environment, check it there:

```text
$ ductus release check integrations-212583ebcc72.tar.gz --env prod
ductus release check: release 212583ebcc72 of integrations against environment prod (nothing is changed)

The release
✓ 13 file(s) match its id 212583ebcc729254a9bb2366361180b55b372e46a383f5f7c03eacfd4dcbbef2
✓ made by todd on DESKTOP-GCT6E6V at 2026-12-08T18:04:20Z with 0.9.0: archive: MSH-6
✓ from commit 196bf6803972 (2 commit(s) of history)
✓ its tests passed when it was made (1 in environment dev)

What it changes in prod
✓ 1 interface(s) change, 0 new there, 0 as they run now
note: changed:
    release-demo-adt: dc57f91f79d2 → bb37528fc711

validate
✓ valid
    ⚠ release-demo-adt: about.from: add the sending system's `application` or `vendor`
    ⚠ release-demo-adt: about.to: add the receiving system's `application` or `vendor`

Tests
✓ every interface's (each one changes there): 1 passed in 0.0 s

release 212583ebcc72 passes the gate for prod (checked in 0.3 s)
```

It runs where the environment's settings are: prod's `DUCTUS_DATABASE_URL` (a read-only login is
enough, `pg_read_all_data`) and `DUCTUS_SECRET_KEY` (so `validate` can check prod's secrets),
on a prod server or a CI runner given them. What it does:

1. **Reads the release and checks its files against its id.** A release damaged or edited
   after it was made is refused before anything runs:

   ```text
   $ ductus release check edited.tar.gz --env prod
   Error: edited.tar.gz: its files don't match its id (the manifest says 212583ebcc72, the files are 461c8a4db5bb): the file was damaged or changed after it was made
   ```

2. **Unpacks it into a temporary folder** (removed at the end, whatever happens).
3. **Compares its code versions with what runs** on that database: the versions the
   environment's engines recorded at their last start or handover
   ([nuance](../nuances/releases.md#what-runs-there-is-what-the-engines-recorded-not-what-the-folder-holds-level-3)).
   Each interface changes, is new there, or runs as it is. Shared functions and constants whose
   parameters, result or type are written differently from what runs are named (1.4.4), each with
   the interfaces that use it, as a note
   ([nuance](../nuances/releases.md#the-gate-names-shared-code-written-differently-not-shared-code-that-behaves-differently-level-3)):

   ```text
   note: shared functions and constants written differently from what runs:
       LAB in lib/codes.ts: string → "LAB" | "RAD"; used by adt-in, results
   ```

4. **Runs `ductus validate --read-only`** for that environment against its database, as a
   separate process: the config, the code loading, the types, the resources, lane changes (a
   note: never a refusal), retention changes.
5. **Runs the tests of the interfaces the release changes there** (and those new there), as a
   separate process, in that environment. A release that changes nothing there runs none:

   ```text
   Tests
   ✓ no interface changes what runs: no tests to run (--all-tests runs them all)
   ```

   Every interface's tests run instead when the release was made with `--no-tests`, when there's
   no database to compare with, or with `--all-tests`
   ([nuance](../nuances/releases.md#the-gate-tests-what-the-release-changes-there-by-code-version-level-2)).

Any ✗ exits 1; warnings (⚠) don't. `--json` prints one document (each check with its section and
level, the manifest, the changes, the shared code written differently, the interfaces tested, validate's whole output) for CI.

**It writes nothing**: not in your project, not in the database, no folder left behind (the demo
checks all three). `validate` and `test` run with `--read-only`, which keeps them from writing
editor files into the copy.

**Without a database** the gate still checks the files, validate (without its database checks)
and every test, and says what it couldn't do:

```text
What it changes in prod
⚠ no database (DUCTUS_DATABASE_URL): what runs there isn't known, so every interface's tests run, and validate checks without it
```

**When not to rely on it alone:** the gate checks the release against the environment's
configuration and code; it doesn't send a message anywhere. To compare what the new code decides
with what the running code decided on real traffic, run [`ductus replay`](../upgrade.md) as
well.

## Store a release on an engine

An engine keeps releases in its database, so every engine on that database and the web UI's
[Releases page](#from-the-web-ui-the-releases-page) see them, and deploying or rolling back is
choosing one. CI stores the release it made, then asks the engine to check it there:

| Call | What it does | Who |
|---|---|---|
| `POST /api/v1/releases` | Stores the release file (the body, as `ductus release` wrote it) | `deploy` permission |
| `GET /api/v1/releases` | The releases stored, newest first, each with its branches, the environments it went to, whether it runs here, and its last check per environment | anyone signed in |
| `GET /api/v1/releases/{id}` | One release (its id or first 12 characters): where it went, what deploying it here would change (`here`), every check (each environment's newest with its report); its manifest with `?manifest=true` | anyone signed in |
| `GET /api/v1/releases/{id}/checks/{check}` | One check with its report (an older one: at a thousand interfaces a report is hundreds of KB, so the release's answer carries only the newest per environment) | anyone signed in |
| `POST /api/v1/releases/{id}/check` | The gate, run by the engine against its own environment and database | `deploy` permission |
| `GET /api/v1/releases/{id}/file` | The release's file, its record of where it went brought up to date | `deploy` or `download` permission |
| `GET /api/v1/deployments` | What ran in this environment, newest first, one entry per run, and which one a rollback goes back to | anyone signed in |

Every option and answer: the [REST API reference](../reference/api/releases.md).

**The `deploy` permission** is for operators and admins, given like `payloads`
([people](../configure/people.md#roles-and-permissions)): a CI token that ships changes, the
people who release. A viewer can't have it:

```text
$ ductus token create ci-release --role viewer --permission deploy
Error: `deploy` is for operators and admins, not viewers: make it an operator, or leave `deploy` out
```

(The demo's token names are its own; the outputs are what it printed.)

### Store it

```text
$ curl -sS -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/gzip" --data-binary @.ductus/releases/integrations-212583ebcc72.tar.gz "$DUCTUS_URL/api/v1/releases" | python3 -m json.tool
{
    "new": true,
    "id": "212583ebcc729254a9bb2366361180b55b372e46a383f5f7c03eacfd4dcbbef2",
    "short": "212583ebcc72",
    "project": "integrations",
    "made_at": "2026-12-08T18:04:20Z",
    "made_by": "todd",
    "reason": "archive: MSH-6",
    "commit": "196bf680397239ffc677ee1fad3ad7af18409265",
    "interfaces": 1,
    "files": 13,
    "bytes": 7829,
    "stored_at": "2026-12-08T18:04:21.308670Z",
    "stored_by": "release-demo-deploy-1869",
    "branches": [
        "main"
    ],
    "environments": [],
    "running": false,
    "checks": [],
    "new_folders": 0,
    "new_files": 0,
    "new_places": 0
}
```

The engine reads the release as `ductus release check` does: its files must match its id, or it's
refused (400) before anything is stored; a release carrying a private key is refused too. It
stores only what the database doesn't have yet: each text once (shared with the
[code versions](deployments.md#the-code-version) engines record), each folder's list of files
once. Here `new_folders` and `new_files` are 0: earlier runs of the demo on this database had
stored the same folders and files (on a fresh database this release adds 4 folders and 11 of its
13 files; 2 were there from the engine's start). A release that changes ten interfaces of a
thousand adds about ten folders and their changed files.

**The same release again** (the same commit, made again with another reason) is the same id:
stored once, said so (200, `"new": false`), nothing changed. It keeps the first one's manifest
([nuance](../nuances/releases.md#the-same-release-stored-twice-is-stored-once-with-its-first-manifest-level-2)):

```text
$ curl -sS -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/gzip" --data-binary @/home/ann/again.tar.gz "$DUCTUS_URL/api/v1/releases" | python3 -m json.tool | head -4
{
    "new": false,
    "id": "212583ebcc729254a9bb2366361180b55b372e46a383f5f7c03eacfd4dcbbef2",
    "short": "212583ebcc72",
```

Without the permission:

```text
$ curl -sS -H "Authorization: Bearer $VIEWER" -H "Content-Type: application/gzip" --data-binary @.ductus/releases/integrations-212583ebcc72.tar.gz "$DUCTUS_URL/api/v1/releases"
{"error":"`release-demo-viewer-1869` doesn't have the `deploy` permission: ask an admin for it"}
```

### Check it there

`POST /releases/{id}/check` runs [the gate](#the-gate-ductus-release-check) on the engine's
server, with the engine's environment, its secrets and its database: what `ductus release
check --env prod` does on a prod server, without anyone logging in to one. `?all_tests=true` is
`--all-tests`. It answers when the check ends, with the report `ductus release check --json`
prints (here the engine already ran that commit, so nothing changes; `all_tests` ran its test
anyway):

```text
$ curl -sS -X POST -H "Authorization: Bearer $TOKEN" "$DUCTUS_URL/api/v1/releases/212583ebcc72/check?all_tests=true" | python3 -m json.tool
{
    "id": 6285,
    "at": "2026-12-08T18:04:22.105692759Z",
    "environment": "prod",
    "instance": "18ef5963ac5b7d93-9a1",
    "host": "DESKTOP-GCT6E6V",
    "by": "release-demo-deploy-1869",
    "ok": true,
    "problems": 0,
    "seconds": 0.26,
    "report": {
        "release": "212583ebcc729254a9bb2366361180b55b372e46a383f5f7c03eacfd4dcbbef2",
        "environment": "prod",
        "ok": true,
        "problems": 0,
        "seconds": 0.24,
        "checks": [
            {
                "section": "release",
                "level": "ok",
                "text": "13 file(s) match its id 212583ebcc729254a9bb2366361180b55b372e46a383f5f7c03eacfd4dcbbef2",
                "more": []
            },
            {
                "section": "release",
                "level": "ok",
                "text": "made by todd on DESKTOP-GCT6E6V at 2026-12-08T18:04:20Z with 0.9.0: archive: MSH-6",
                "more": []
            },
            {
                "section": "release",
                "level": "ok",
                "text": "from commit 196bf6803972 (2 commit(s) of history)",
                "more": []
            },
            {
                "section": "release",
                "level": "ok",
                "text": "its tests passed when it was made (1 in environment dev)",
                "more": []
            },
            {
                "section": "environment",
                "level": "ok",
                "text": "0 interface(s) change, 0 new there, 1 as they run now",
                "more": []
            },
            {
                "section": "validate",
                "level": "ok",
                "text": "valid",
                "more": [
                    "\u26a0 release-demo-adt: about.from: add the sending system's `application` or `vendor`",
                    "\u26a0 release-demo-adt: about.to: add the receiving system's `application` or `vendor`"
                ]
            },
            {
                "section": "tests",
                "level": "ok",
                "text": "every interface's (--all-tests): 1 passed in 0.0 s",
                "more": []
            }
        ],
        "tested": [
            "release-demo-adt"
        ],
        "changes": {
            "changed": [],
            "new": [],
            "unchanged": 1
        },
        "validate": {
            "ok": true,
            "output": "environment: prod\n\u2713 release-demo-adt: config and code load\n\u26a0 release-demo-adt: about.from: add the sending system's `application` or `vendor`\n\u26a0 release-demo-adt: about.to: add the receiving system's `application` or `vendor`\n  (warnings: `ductus impact` can't find what isn't named; `require_about: true` in ductus.yaml makes them errors)\n\u2713 database: TLS 1.3, not verified (sslmode=prefer): the server's certificate isn't checked (on this machine)\n\u2713 database: every interface's lanes are as configured\n\u2713 types: no errors (TypeScript 7.1.2)\n\nvalid\n"
        }
    }
}
```

`ok` is what CI decides on. The check is kept with the release (`GET /releases` shows the last one
per environment, `GET /releases/{id}` every one with its report) and is in the audit log
(`release.check`), as is storing one (`release.store`).

- **It runs the release's code** on that server with that environment's secrets: hence the
  `deploy` permission
  ([nuance](../nuances/releases.md#checking-a-release-on-an-engine-runs-its-code-there-with-that-environments-secrets-level-2)).
- **It runs one at a time** per engine: a second check while one runs is refused with 409.

> **⚠ A check slows the engine while it runs.** It shares the engine's server: CPUs, memory,
> disk and the database. What it does, at a thousand interfaces:
>
> | Part | Time | What it uses |
> |---|---|---|
> | The release read back from the database, its id checked | a few tenths of a second | one CPU, a few database reads |
> | `validate`: every interface's code loaded, the type check, the database checks | ~4–5 s, every check | half the CPUs, ~110 MB (and TypeScript's `tsc`, ~95 MB for its 0.2 s), read-only queries |
> | The tests of what the release changes there | none to ~4 s | every CPU |
> | The report recorded | milliseconds | one row, one audit row |
>
> Measured on a 4-core machine: one interface's intake fell from ~800 to ~650 messages a second
> over a run overlapping one check, and to about half while checks ran back to back; ACKs waited
> up to ~0.1 s instead of ~0.03 s; nothing was refused or lost. Speed is back the moment the check
> ends. The check runs at a lower CPU priority, which made no measurable difference there
> ([nuance](../nuances/releases.md#a-check-on-the-engine-slows-its-intake-while-it-runs-and-runs-one-at-a-time-in-turn-level-3)).
>
> **This is true of anything you add to a running engine**, not only checks: reports, exports,
> replays, connection checks, frequent API polling by a monitoring tool. Each one is a trade: what
> it tells you against what it costs the messages flowing meanwhile. Decide how often each is
> worth running, as you would for a monitoring schedule (a check every 15 minutes means a problem
> waits 7 minutes on average to be seen; every minute costs fifteen times as much). For checks:
> run one per release you mean to ship, not on every commit; on an engine that runs near its
> limits, check against a test engine sharing prod's configuration, or run `ductus release check`
> on another machine given prod's database (read-only) and secret key.
- **It changes nothing** but its own record: the engine's database is read-only to it, as for
  `ductus release check`.
- **Stored releases are kept**
  ([nuance](../nuances/releases.md#stored-releases-are-kept-level-3)).

In CI: `ductus release --json --out dist/` (its `id` and `file` are in the JSON), the two calls
above with the environment's URL and a token that has `deploy`, then fail the job when the
check's `ok` is false. Retry after a pause on 409 (another check is running there).

## Deploy a release

`ductus deploy` sends a release to an engine and deploys it there: the engine holds it against
what runs (would it undo someone else's work?), runs the gate against its own environment (or
reuses a recent passing check), then applies it. **In place** when it changes only interfaces'
code, destinations and destination settings: those interfaces take their new code between two
messages, and every other interface goes on without a pause ([below](#in-place-or-by-the-handover)).
Otherwise it **hands over** to a new engine running it: receiving never stops; sending pauses
while the two engines swap (tens of milliseconds for one interface, under half a second at a
thousand). Every deploy is recorded: who, why, which release, what changed
([what runs, recorded](deployments.md)), and in the audit log.

**When to use it:** an engine whose project should only ever be a release that passed the gate:
test and prod, once code goes through review. **When not:** your own machine (`ductus dev`), or
an engine where people still edit the project on the server: that's folder mode, and stays as it
was.

### Run the engine in release mode

An engine runs **releases** instead of a project folder when it's started with `--releases`
(DUCTUS_RELEASES) in place of `--root` (DUCTUS_PROJECT). In the package's
`/etc/ductus/ductus.env`, comment out `DUCTUS_PROJECT` and set:

```sh
DUCTUS_RELEASES=/var/lib/ductus/releases
```

then `sudo systemctl restart ductus`. The engine runs the release last deployed to its
environment for its project on its database, unpacked from the database into that folder (each
release in a folder named by its id; the running one, any an interface still runs from after
deploys in place, and the two used last are kept). Before the
first deploy there is none: it starts with no interfaces and says so
([nuance](../nuances/releases.md#an-engine-in-release-mode-runs-nothing-until-a-release-is-deployed-and-its-api-starts-on-its-defaults-level-1)):

```text
release mode: nothing is deployed to this environment yet; the engine runs no interface until a release is (`ductus deploy`)
```

| Setting | What | Default |
|---|---|---|
| `DUCTUS_RELEASES` (`--releases`) | Release mode, and where releases are unpacked | off (folder mode) |
| `DUCTUS_RELEASE_PROJECT` (`--release-project`) | The project this engine runs, when several projects are deployed to its environment on one database | the only one |
| `DUCTUS_DEPLOY_REUSE_CHECK` (`--deploy-reuse-check`) | How long a deploy may reuse a passing check of the same release instead of running the gate again; `0`: never | `1h` |
| `DUCTUS_DEPLOY_REQUIRES` (`--deploy-requires`) | Environments a release must have been deployed to before this one takes it (`test`, `test,uat`) ([promote](#promote-and-roll-back)) | none |
| `DUCTUS_DEPLOY_BRANCHES` (`--deploy-branches`) | Branches a release may be made on to be deployed here (`main`, `main,release/*`) ([only main reaches prod](#only-main-reaches-prod)) | any |

On Windows, the same two lines in `C:\ProgramData\Ductus\ductus.env` (`DUCTUS_RELEASES=C:\ProgramData\Ductus\releases`,
`DUCTUS_PROJECT` commented out), then `Restart-Service Ductus`. In a container, `-e
DUCTUS_RELEASES=/tmp/ductus-releases`: no volume needed, the engine unpacks the release from the
database at every start ([Docker](../install/docker.md)).

Deploys that can't go in place apply by the [handover](high-availability.md#deploying-and-upgrading-without-a-gap):
under the package's systemd unit the new engine is a new process; on Windows, in a container
and under a plain `ductus run` it runs in the engine's own process, so the service stays Running
and the container never restarts
([nuance](../nuances/releases.md#a-deploy-applies-by-a-handover-to-a-new-process-under-systemd-in-the-engines-own-process-elsewhere-level-1)).

### Deploy

A token with the `deploy` permission (`ductus token create ci --role operator --permission
deploy`) in DUCTUS_API_TOKEN, the engine's API in DUCTUS_API_URL (or `--to`), and a reason
(`-m`, required everywhere but an environment named `dev`):

```text
$ ductus deploy .ductus/releases/integrations-7427b4d0a2b8.tar.gz -m "first release"
stored release 7427b4d0a2b8 on the engine
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 7427b4d0a2b8 (project integrations, branch main) to environment `prod`
gate: passed in 0.29 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
  needs the handover: nothing ran here before: the first release starts by the handover
  started /usr/bin/ductus (pid 2763): it reads the project, migrates the database and loads every interface's code while this one runs
  ductus 0.9.0 (pid 2763) is ready after 193 ms and receives beside this one: stopping this one
  this engine stopped in 0 ms and let go of its interfaces: the new one takes them
✓ handed over to ductus 0.9.0 (pid 2763): receiving never stopped, sending paused 49 ms
changed 1 interface:
  release-demo-adt new here dc57f91f79d2
recorded in .ductus/releases/integrations-7427b4d0a2b8.tar.gz: deployed to prod
```

The release can be a file (stored first when the engine hasn't got it) or the id of one stored
there. It exits 1 when nothing was deployed; `--json` prints the engine's report.

| Option | What |
|---|---|
| `-m`, `--message` | Why: recorded with the deployment, in its history and in the audit log |
| `--to URL` | The engine's API (DUCTUS_API_URL; default `http://127.0.0.1:7700`) |
| `--force` | Deploy over someone else's work the "replaces" check names ([below](#it-wont-undo-someone-elses-work)); never skips the environment's rules |
| `--from URL` | Promote: fetch the release (by its id) from that engine with its record of where it went, then store and deploy it on `--to`'s ([promote](#promote-and-roll-back)) |
| `--from-token` | The token for `--from` (DUCTUS_FROM_TOKEN; default: `--token`'s) |
| `--rollback [ID]` | Go back to a release that ran there before ([roll back](#roll-back)) |
| `--all-tests` | The gate runs every interface's tests, not only those of what changes there (never reuses a check) |
| `--in-place-only` | Refuse a release that only the handover applies (before the gate runs), and don't fall back to the handover when applying in place fails ([below](#in-place-or-by-the-handover)) |
| `--interface NAME` | Only this interface's work from the release (repeat for several): every other interface and the project's own files stay as they run ([below](#one-interface-out-of-a-release---interface)) |
| `--json` | The engine's report, as JSON |
| `--timeout` | How long to wait for the answer (default 40 min: its turn behind other deploys, the gate, then applying it) |

**One at a time, in turn.** An engine runs one deploy or check at a time. One sent while another
runs waits its turn (in the order they were sent, up to 5 minutes) and then works from what runs
by then; the answer says how long it waited
([nuance](../nuances/releases.md#deploys-sent-at-once-run-one-at-a-time-the-later-over-the-earlier-level-2)).

**The gate, or a check reused.** Checked on the engine first (`POST /releases/{id}/check`, as
when you want the answer before the change window), a deploy within the hour reuses that check
instead of running the gate again, as long as nothing at all was deployed to that environment
since, by the same Ductus version
([nuance](../nuances/releases.md#a-deploy-reuses-a-recent-passing-check-only-when-nothing-was-deployed-there-since-level-2)):

```text
$ ductus deploy 212583ebcc72 -m "archive: MSH-6"
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 212583ebcc72 (project integrations, branch main) to environment `prod`
gate: reused check #6287 (2026-12-08T18:04:24.213617Z by release-demo-deploy-1869: passed; nothing deployed here since)
· release-demo-adt: code (in place)
  release-demo-adt: code → bb37528fc711, applied in place (2 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  release-demo-adt dc57f91f79d2 → bb37528fc711
```

Only the interface's code changed, so it went in place ([below](#in-place-or-by-the-handover)).

A gate that finds problems refuses the deploy (exit 1, the problems listed, the check kept with
the release). A new engine that can't take over leaves the running one as it was, as any
handover does. For the rare failure after the old engine let go, see
[Troubleshooting](../troubleshooting.md#the-engine-stopped-during-a-deploy-or-reload).

**In a container and under a plain `ductus run`**, a deploy that needs the handover hands
over inside the engine's own process: the steps say "in this process" instead of a pid, and the
container goes on as it was (here a plain `ductus run`, `scripts/demo-promote.sh`):

```text
$ DUCTUS_API_TOKEN=$DEV_TOKEN ductus deploy .ductus/releases/integrations-a7355bd7b964.tar.gz --to $DEV -m "the lab feed"
stored release a7355bd7b964 on the engine
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release a7355bd7b964 (project integrations, branch main) to environment `dev`
gate: passed in 0.28 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `dev` since)
  needs the handover: nothing ran here before: the first release starts by the handover
  started a new engine in this process: it reads the project, migrates the database and loads every interface's code while this one runs
  the new engine (ductus 0.9.0, in this process) is ready after 128 ms and receives beside this one: stopping this one
  this engine stopped in 0 ms and let go of its interfaces: the new one takes them
✓ handed over to a new engine in this process (ductus 0.9.0): receiving never stopped, sending paused 14 ms
changed 1 interface:
  promote-demo new here 20182614d985
recorded in .ductus/releases/integrations-a7355bd7b964.tar.gz: deployed to dev
```

### In place, or by the handover

Before the gate runs, the engine works out what the release changes here, per interface, from the
two releases' code versions and interface.yaml files, and the answer lists it (a `·` line per
interface). Every change to an interface is **applied in place**, in the running engine: the
other interfaces never pause, and no new engine starts. A change to its code, `script`,
`destinations` (added, removed or changed), `output`, `retry`, `rate_limit`, `timeout`, `about`,
`custom`, `monitor`, `alert` or `source` goes between two messages: each changed interface's
workers finish the message in hand on the old code and take the next on the new one; a destination
added gets a delivery for every message waiting, a removed one's waiting deliveries are filtered. A
change to what a start sets up for it (`format`, `ordering`, `workers`, `isolation`,
`dedicated_pools`, `durability`, `dedupe`, `retention`, `quarantined`, or queue ↔ respond mode)
**restarts that interface alone** (below). The deployment is recorded as `how` = `deploy`.

A changed **source** is applied alone, by kind: a moved MLLP port listens before the old one
closes (each connection there finishes the message in hand, so its sender loses nothing and
reconnects where it's pointed); new TLS or `allow:` on the same port is swapped in the running
listener (open connections keep their TLS session; those the new `allow:` refuses are closed after
the message in hand); an HTTP route moves on its port's server beside the others, or to a new one;
a file or SFTP pickup or a schedule stops between messages and starts again with its new settings.
A route changing between queue and respond mode restarts its interface alone (below). A port or
HTTP route moving from one interface to another, and a listener changing kind or host on its own
port, still take the handover
([nuance](../nuances/releases.md#a-source-changed-in-place-moves-swaps-or-restarts-alone-level-2)).
Here a release moves the lab feed's MLLP port by its variable (`scripts/demo-promote.sh`, step
14: `port: ${MLLP_PORT}`, the value changed in each environment file); the sender, pointed at the
new port afterwards, is taken there:

```text
$ DUCTUS_FROM_TOKEN=$TEST_TOKEN DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy 38e53f21d847 --from $TEST --to $PROD -m "the feed on a new port, tested"
fetched release 38e53f21d847 from http://127.0.0.1:17793 (9.9 KB, deployed to: test)
stored release 38e53f21d847 on the engine (1 record of where it went added)
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 38e53f21d847 (project integrations, branch main) to environment `prod`
gate: passed in 0.21 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: source (MLLP_PORT) (in place)
· environments/dev.yaml: another environment's file, nothing changes here
· environments/test.yaml: another environment's file, nothing changes here
· environments/prod.yaml: MLLP_PORT "17801" → "17806"
  promote-demo: source (MLLP_PORT) → 96e5d793f01b, applied in place (2 ms)
✓ applied in place: 1 interface's source changed; the others never paused
changed 1 interface:
  promote-demo new values: MLLP_PORT "17801" → "17806"
```

The interface's code version (`96e5d793f01b`) is the one it ran: only the value changed, and its
history records it as `deployed new values: MLLP_PORT "17801" → "17806" in place: the feed on a
new port, tested`.

**A variable's new value** is planned the same way: the deploy fills every interface's
interface.yaml in with the environment file's old values and its new ones, and an interface whose
settings differ is changed by the rules above; one whose code names the variable
(`env("EMPI_URL")`) loads its code again between messages. So a port that differs per environment,
written `port: ${MLLP_PORT}`, moves in place when only `MLLP_PORT`'s value changes. The answer
lists the environment file's changes and every interface they reach; the interface's code version
stays (it's the files as written), and its history records the values
([nuance](../nuances/releases.md#a-variables-new-value-reaches-what-it-fills-in-and-the-code-that-names-it-level-2)).
Another environment's file changes nothing here. The demo's release above is one: it changes
only `MLLP_PORT` in each environment file, and the feed's interface.yaml stays as it was.

An interface the release **adds or removes** goes in place too, whatever its source: an added one
is claimed, its code loaded and its listener, file pickup, schedule or HTTP route started (beside
the others on a shared port); a removed one stops taking messages, its port closes (or, shared, its
route goes) and its claim is given back. A port moving from a removed interface to an added one
still takes the handover
([nuance](../nuances/releases.md#an-interface-added-or-removed-in-place-starts-or-stops-alone-level-2)).
Here a release adds an archive interface listening where the lab's receiver was
(`scripts/demo-promote.sh`, step 13; the lab feed's code changes in the same release):

```text
$ DUCTUS_FROM_TOKEN=$TEST_TOKEN DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy ed195a32a0a1 --from $TEST --to $PROD -m "the archive, tested"
fetched release ed195a32a0a1 from http://127.0.0.1:17793 (10.0 KB, deployed to: test)
stored release ed195a32a0a1 on the engine (1 record of where it went added)
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release ed195a32a0a1 (project integrations, branch main) to environment `prod`
gate: passed in 0.27 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: code (in place)
· promote-demo-archive: added (in place)
  promote-demo-archive: added → 061235fee21b, applied in place (32 ms)
  promote-demo: code → 96e5d793f01b, applied in place (2 ms)
✓ applied in place: 1 interface took its new code between two messages, 1 was added and started; the others never paused
changed 2 interfaces:
  promote-demo 20182614d985 → 96e5d793f01b
  promote-demo-archive new here 061235fee21b
```

Removing it again, in the next release, took 4 ms (`· promote-demo-archive: removed (in
place)`, then `changed 1 interface: promote-demo-archive removed`).

An interface whose **start-time settings** change (`format`, `ordering`, `workers`, `isolation`,
`dedicated_pools`, `durability`, `dedupe`, `retention`, `quarantined`, queue ↔ respond mode)
restarts alone: its claim, listener and counts stay, so its senders never notice (what it receives
meanwhile is stored and ACKed as always); every worker of it stops between messages, its lanes and
retention are set up as a start sets them, and its new workers start where a start would place
them. Its own sending pauses while its code loads; the others never pause
([nuance](../nuances/releases.md#an-interface-whose-start-time-settings-change-restarts-alone-level-2)).
Here a release raises an interface's lanes (`scripts/demo-promote.sh`, step 11), a sender sending
throughout:

```text
$ DUCTUS_FROM_TOKEN=$TEST_TOKEN DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy ec0f6728eccc --from $TEST --to $PROD -m "8 lanes, tested"
fetched release ec0f6728eccc from http://127.0.0.1:17793 (1.4 KB, deployed to: test)
stored release ec0f6728eccc on the engine (1 record of where it went added)
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release ec0f6728eccc (project integrations, branch main) to environment `prod`
gate: passed in 0.29 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: ordering (in place, restarting alone: `ordering` changed (what a start sets up for it: how it stores, lays out in lanes or runs its messages))
  promote-demo: ordering → 8e8d1087e53b, restarted alone (35 ms)
✓ applied in place: 1 interface was restarted alone on new settings; the others never paused
changed 1 interface:
  promote-demo 20182614d985 → 8e8d1087e53b
```

The engine's log has a line per restart with how long that interface's sending paused
(`restarted alone on its new settings: its senders never noticed … sending_paused=…`). Measured
on an engine running 1,001 interfaces with 100 messages a second to the one restarted and to three
others (`scripts/bench-deploy.sh`, phase 8: an ordering key added, then 2 dedicated workers, then
back): applied in 134–158 ms; that interface's sending paused 22–57 ms (its send latency's p99
22–27 ms, against 22–50 ms with no deploy); the others' p99 18–24 ms, within noise; every message
delivered once, in order.

Only the project's own files read at a start need the **handover**, and the answer says which
(`needs the handover: …`): `ductus.yaml`, `resources.yaml`, `docs-schema.yaml`, this
environment's `secrets/` file, or a variable whose new value changes what `resources.yaml` or
`alerts:` fill in; and the first release on an engine
([nuance](../nuances/releases.md#a-deploy-goes-in-place-unless-it-changes-the-projects-own-files-level-1)).

**When to use `--in-place-only`:** where a handover's short pause of every interface's sending
should happen in a change window. Such a release is refused before the gate runs, with the reason;
deploy it again without the flag in the window.

A deploy in place is all or nothing: if one interface can't be applied, those already applied are
put back and the deploy goes by the handover
([nuance](../nuances/releases.md#a-deploy-in-place-is-all-or-nothing-level-2)). While its code
loads (about a millisecond per thread), the other interfaces on its threads wait too; calls in
flight go on, and the load doesn't wait for them
([nuance](../nuances/releases.md#a-deploy-in-place-pauses-the-changed-interface-while-its-code-loads-level-3)).

### It won't undo someone else's work

For each interface a release changes, the version running there must be yours, or come from a
commit in the release's history (a colleague's merged work), and not from files never committed;
the project's own files (`ductus.yaml`, `resources.yaml`, `environments/`) are held to the same
rule. A version counts as coming from your history when *any* deploy brought it from a commit
there, not only the first: after a squash or a move to a fresh repository, the same files
deployed once from the new history are accepted from then on
([nuance](../nuances/releases.md#a-rewritten-history-is-accepted-once-a-deploy-brings-the-same-files-from-it-level-3)).
Otherwise the deploy is refused before the gate runs, saying whose work and why:

```text
$ DUCTUS_API_TOKEN=$OPS ductus deploy 7427b4d0a2b8 -m "back to the first"
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 7427b4d0a2b8 (project integrations, branch main) to environment `prod`
✗ would undo release-demo-adt: replaces bb37528fc711 (deployed 2026-12-08 18:04 UTC by release-demo-deploy-1869 on DESKTOP-GCT6E6V): it came from commit 196bf6803972, which this release's history doesn't have, so their change may be undone (`ductus history release-demo-adt`)
✗ refused: it would undo someone else's work (release-demo-adt): merge their commit and release again, or deploy with `force` (`ductus deploy --force`) and a reason to undo it on purpose
```

Merge their commit and release again: what's in `main` is what ships. To undo their work on
purpose, `ductus deploy --force -m "why"`: the audit log (`release.force`) names each interface
and whose work, and the deployment's history keeps the warning. A release is the whole project,
so a colleague's deployed but unmerged work on *another* interface refuses yours too
([nuance](../nuances/releases.md#a-deploy-is-refused-when-it-would-undo-someone-elses-work-and-a-release-is-the-whole-project-level-2)),
unless you deploy only your interface ([next](#one-interface-out-of-a-release---interface)).

### One interface out of a release: `--interface`

**When to use it:** several people share an engine (a test engine, most often) and each deploys
the interface they work on, from releases that also carry others' unfinished or unmerged work.
**When not:** the change touches shared code other interfaces load, or the project's own files
(`ductus.yaml`, `resources.yaml`, `environments/`): deploy the release whole.

`ductus deploy R --interface A` deploys A's work from release R and nothing else. The engine
composes a release of its own: what runs there, with A's folder (`interfaces/<A>/`: its
interface.yaml, code, tests, fixtures) and every file A's code loads from outside it (`lib/...`)
taken from R. Every other interface, and the project's own files, stay exactly as they run. An
interface R doesn't have is removed; one only R has is added. Repeat `--interface` to take
several at once.

Here (`scripts/demo-promote.sh`, step 15) release `dbb622552657` carries the lab feed's fix and
billing's unfinished change; the feed alone goes to test:

```text
$ DUCTUS_API_TOKEN=$TEST_TOKEN ductus deploy .ductus/releases/integrations-dbb622552657.tar.gz --interface promote-demo --to $TEST -m "the lab fix alone"
stored release dbb622552657 on the engine
deploying promote-demo only: the engine composes a release of what runs there with it from this one, the gate runs on it, then it's applied (in place when it can be, else by the handover)…
release de32f11a159b (project integrations, branch main) to environment `test`
· promote-demo (changed) from release dbb622552657, over 7fc60f6730c7 as it runs here (composed and stored now)
gate: passed in 0.24 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `test` since)
· promote-demo: code (in place)
  promote-demo: code → 35d4a9b3f38f, applied in place (3 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  promote-demo 96e5d793f01b → 35d4a9b3f38f
recorded in .ductus/releases/integrations-dbb622552657.tar.gz: deployed to test
```

`de32f11a159b` is the composed release: what ran (`7fc60f6730c7`) with the feed from
`dbb622552657`. The record written into the file says the feed alone went to test.

The composed release is stored like any other (its id is a hash of its files, so composing A
from a release that differs from what runs only in A gives that release itself), then the gate
runs on it, the ["replaces" check](#it-wont-undo-someone-elses-work) holds it, and it's applied
in place as any deploy is; history records it with R's commit, the one A came from. It's refused
when taking A alone would change another interface: a file A needs differs in R and another
interface's code loads it too. The refusal names them, and the command that takes them as well:

```text
$ DUCTUS_API_TOKEN=$TEST_TOKEN ductus deploy dbb622552657 --interface promote-demo-billing --to $TEST -m "billing, early"
deploying promote-demo-billing only: the engine composes a release of what runs there with it from this one, the gate runs on it, then it's applied (in place when it can be, else by the handover)…
release dbb622552657 (project integrations, branch main) to environment `test`
✗ refused: taking `promote-demo-billing` alone would change other interfaces: `lib/payers.ts` is different in release dbb622552657, and `promote-demo-claims` runs it too. Take them too (`ductus deploy dbb622552657 --interface promote-demo-billing --interface promote-demo-claims`), or deploy the release whole
```

Promotion works the same way: where `DUCTUS_DEPLOY_REQUIRES=test` holds, A taken alone from R in
test may be taken alone from R in prod (`ductus deploy R --interface A --from <test> --to
<prod>`); R whole may not, until it went to test whole
([nuance](../nuances/releases.md#a-deploy-of-one-interface-composes-a-release-of-what-runs-with-that-interface-level-2)):

```text
$ DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy dbb622552657 --to $PROD -m "everything in 9"
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release dbb622552657 (project integrations, branch main) to environment `prod`
✗ this environment takes only releases deployed to test first (DUCTUS_DEPLOY_REQUIRES), and it was deployed to prod (only promote-demo), test (only promote-demo) only: deploy it there, then bring it here with its record (`ductus deploy dbb622552657 --from <test's engine> --to <this engine>`)
✗ refused by this environment's rules (`rules` says why)
```
`DUCTUS_DEPLOY_BRANCHES` reads R's branches. A rollback goes back to a whole release that ran
there; to bring back one interface, deploy the old release with `--interface`.

Two people deploying at once, each their own interface, both get theirs: the second waits its
turn and composes over the first's result:

```text
$ DUCTUS_API_TOKEN=$TEST_TOKEN ductus deploy 879c75220ee9 --interface promote-demo-billing --to $TEST -m "billing B3" >ann.txt 2>&1 & sleep 0.2; DUCTUS_API_TOKEN=$BOB_TEST ductus deploy 879c75220ee9 --interface promote-demo-claims --to $TEST -m "claims C3" >bob.txt 2>&1; wait $!; cat ann.txt; echo; cat bob.txt
deploying promote-demo-billing only: the engine composes a release of what runs there with it from this one, the gate runs on it, then it's applied (in place when it can be, else by the handover)…
release 73a0c9eb7366 (project integrations, branch main) to environment `test`
· promote-demo-billing (changed) from release 879c75220ee9, over de32f11a159b as it runs here (composed and stored now)
gate: passed in 1.76 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `test` since)
· promote-demo-billing: code (in place)
  promote-demo-billing: code → 8b29c21ea791, applied in place (5 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  promote-demo-billing f9f541269346 → 8b29c21ea791

deploying promote-demo-claims only: the engine composes a release of what runs there with it from this one, the gate runs on it, then it's applied (in place when it can be, else by the handover)…
release 879c75220ee9 (project integrations, branch main) to environment `test`
· promote-demo-claims (changed) from release 879c75220ee9, over 73a0c9eb7366 as it runs here (it differs from what runs only there, so it's release 879c75220ee9 itself)
· waited 1.6 s for its turn (deploys and checks sent before it run one at a time)
gate: passed in 0.21 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `test` since)
· promote-demo-claims: code (in place)
  promote-demo-claims: code → 2501fbdd2484, applied in place (3 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  promote-demo-claims 2748f4ff2dce → 2501fbdd2484
```

Bob's deploy waited for Ann's, then composed over what hers left running (`73a0c9eb7366`): with
both changes in, that's release `879c75220ee9` itself.

### Through the API

`POST /api/v1/deployments` with `{"release": "<id>", "reason": "…", "force": false,
"all_tests": false, "rollback": false, "in_place_only": false, "interfaces": []}` (the `deploy`
permission; `release` may be left out of a rollback; `interfaces` as `--interface`). It answers
once the release runs (in place: milliseconds; a handover: when the new engine sends): 200 with
the report (`ok`, `outcome`, `waited_ms`, `branch`, `composed`: what was taken from which
release, `rules`, `gate`, `replaces`, `plan`: what it changes here and whether that goes in
place, `applied`: `in_place` or `handover`, `steps`, `changes`, and `place`: this deployment's
record, as a release file carries it), 409 when refused before anything ran (folder mode, 5
minutes waited for the deploys before it, the release already runs, the environment's rules, the
"replaces" check, a rollback to a release that never ran there, `in_place_only` and it needs the
handover, `interfaces` that would change another interface), 422 when the gate found problems,
500 when it couldn't be applied (the engine goes on as it was). One deploy or check at a time per
engine, in turn. Every attempt is in the audit log (`release.deploy`, or `release.rollback`, with
`detail.ok`, `detail.applied`, `detail.outcome` and, for some interfaces only,
`detail.composed`); a composed release stored is a `release.store` row of its own.

`GET /api/v1/releases/{id}/file` (the `deploy` or `download` permission, audited as
`release.download`) gives the release's file with its record brought up to date;
`GET /api/v1/releases/{id}` says where it was deployed (`deployed`), its `branches`, and what
deploying it here would change (`here`). `GET /api/v1/engine`'s `releases` says whether the engine
runs releases, which one, and this environment's rules (`requires`, `branches`,
`reuse_check_seconds`, `promote_from`); it's `null` in folder mode.

In release mode, the files on the server are the database's copy: an edit there is never
deployed ([nuance](../nuances/releases.md#in-release-mode-the-files-on-the-server-are-the-databases-copy-level-2)).

## Promote and roll back

A release moves from one environment to the next as the same file: the same id, checked by each
environment's own gate, with that environment's values and secrets. Each environment decides
what it takes (its engine's settings, not the project's: a release can't loosen its own rules),
and a deploy that went wrong is undone by going back to the release that ran before.

**When to use it:** test and prod have engines in release mode, and code reaches prod through
test. **When not:** a single environment (deploy, and roll back if needed, without the rules).

### Require test first

On prod's engine, in its ductus.env:

```sh
DUCTUS_DEPLOY_REQUIRES=test
```

A release that wasn't deployed to `test` is refused before anything runs (409, nothing changed):

```text
$ DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy .ductus/releases/integrations-a7355bd7b964.tar.gz --to $PROD -m "the lab feed"
stored release a7355bd7b964 on the engine
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release a7355bd7b964 (project integrations, branch main) to environment `prod`
✗ this environment takes only releases deployed to test first (DUCTUS_DEPLOY_REQUIRES), and it hasn't been deployed anywhere that this engine knows of: deploy it there, then bring it here with its record (`ductus deploy a7355bd7b964 --from <test's engine> --to <this engine>`)
✗ refused by this environment's rules (`rules` says why)
```

Test and prod have separate databases, so prod learns where a release went from **the record the
release carries**: each deploy of a file writes into it where it went (its id doesn't change: the
record isn't part of it):

```text
$ DUCTUS_API_TOKEN=$TEST_TOKEN ductus deploy .ductus/releases/integrations-a7355bd7b964.tar.gz --to $TEST -m "the lab feed"
stored release a7355bd7b964 on the engine (1 record of where it went added)
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release a7355bd7b964 (project integrations, branch main) to environment `test`
gate: passed in 0.23 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `test` since)
  needs the handover: nothing ran here before: the first release starts by the handover
  started a new engine in this process: it reads the project, migrates the database and loads every interface's code while this one runs
  the new engine (ductus 0.9.0, in this process) is ready after 125 ms and receives beside this one: stopping this one
  this engine stopped in 0 ms and let go of its interfaces: the new one takes them
✓ handed over to a new engine in this process (ductus 0.9.0): receiving never stopped, sending paused 9 ms
changed 1 interface:
  promote-demo new here 20182614d985
recorded in .ductus/releases/integrations-a7355bd7b964.tar.gz: deployed to test
```

The record is unsigned: anyone holding the file can edit it
([nuance](../nuances/releases.md#where-a-release-went-and-its-branch-are-labels-in-its-file-not-proof-level-2)).
Several environments: `DUCTUS_DEPLOY_REQUIRES=test,uat`. `--force` never skips it, and a rollback
is never held to it
([nuance](../nuances/releases.md#an-environments-rules-arent-skipped-by---force-a-rollback-isnt-held-to-them-level-2)).

### Promote: `--from`

`ductus deploy ID --from <test> --to <prod>` fetches the release from test's engine with its
record brought up to date (`GET /releases/{id}/file`), stores it on prod's and deploys it there.
Each engine has its own tokens: `DUCTUS_FROM_TOKEN` (or `--from-token`) for the one it's fetched
from, DUCTUS_API_TOKEN for the one it goes to:

```text
$ DUCTUS_FROM_TOKEN=$TEST_TOKEN DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy a7355bd7b964 --from $TEST --to $PROD -m "tested in test"
fetched release a7355bd7b964 from http://127.0.0.1:17793 (1.3 KB, deployed to: dev, test)
release a7355bd7b964 was stored on the engine before (2 records of where it went added)
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release a7355bd7b964 (project integrations, branch main) to environment `prod`
gate: passed in 0.31 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
  needs the handover: nothing ran here before: the first release starts by the handover
  started a new engine in this process: it reads the project, migrates the database and loads every interface's code while this one runs
  the new engine (ductus 0.9.0, in this process) is ready after 109 ms and receives beside this one: stopping this one
  this engine stopped in 0 ms and let go of its interfaces: the new one takes them
✓ handed over to a new engine in this process (ductus 0.9.0): receiving never stopped, sending paused 19 ms
changed 1 interface:
  promote-demo new here 20182614d985
```

Prod had stored it already (the refused deploy above): a release stored before keeps its first
manifest, and the records a file brings are added all the same. Prod's gate runs against prod:
a check in test says nothing about prod's database and secrets.

### Pull from test: `DUCTUS_PROMOTE_FROM`

`--from` needs someone (or CI) holding tokens for both engines. To promote from prod's Releases
page instead, give **prod's engine** test's address and a token there that can only download:

```sh
# On test's engine: a token that fetches release files and nothing else.
ductus token create prod-pulls --role viewer --permission download

# In prod's ductus.env (readable by the service only, as the database's password):
DUCTUS_PROMOTE_FROM=https://ductus-test:8443
DUCTUS_PROMOTE_FROM_TOKEN=dux_...
```

Reload prod (`systemctl reload ductus`, or the Windows service's reload). Its Releases page then
lists test's releases of the same project under **On test**; **Bring to prod** fetches one with
test's record of where it went (`GET /releases/{id}/file` there) and stores it on prod
(`POST /api/v1/upstream/releases/{id}`, audited as `release.pull`), and you deploy it from its page,
held to prod's rules as any other. From a shell, the same two calls, then the deploy
(`scripts/demo-promote.sh`, step 5; the token is prod's, which needs only `deploy` there):

```text
$ curl -sS -H "Authorization: Bearer $PROD_TOKEN" $PROD/api/v1/upstream | python3 -c "import json, sys; u = json.load(sys.stdin); print(\"on\", u[\"environment\"] + \":\", \", \".join(r[\"short\"] + (\" (stored here)\" if r[\"stored_here\"] else \"\") for r in u[\"releases\"]))"
on test: 138a7dd0ad76, a7355bd7b964 (stored here)

$ curl -sS -X POST -H "Authorization: Bearer $PROD_TOKEN" $PROD/api/v1/upstream/releases/138a7dd0ad76 | python3 -c "import json, sys; p = json.load(sys.stdin); print(\"brought\", p[\"short\"], \"from\", p[\"environment\"], \"(new)\" if p[\"new\"] else \"(stored before)\", \"with\", p[\"new_places\"], \"record(s) of where it went\")"
brought 138a7dd0ad76 from test (new) with 1 record(s) of where it went

$ DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy 138a7dd0ad76 --to $PROD -m "lab: LAB2, tested"
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 138a7dd0ad76 (project integrations, branch main) to environment `prod`
gate: passed in 0.26 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: code (in place)
  promote-demo: code → 17bdd164ec9d, applied in place (4 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  promote-demo 20182614d985 → 17bdd164ec9d
```

Prod's `DUCTUS_DEPLOY_REQUIRES=test` passed: the file test sent carried test's record.

**Why prod pulls, and test never pushes:** the token lives on the higher environment and opens
only the lower one, read-only for releases. A test engine that's been broken into can't deploy
to prod; prod's token on test can't deploy to test either (the `download` permission fetches
files and nothing else; it still carries every environment's encrypted secrets, so keep it as you
keep the database's password,
[nuance](../nuances/releases.md#the-download-permission-reads-every-releases-code-and-encrypted-secrets-level-2)).

| Setting | What | Default |
|---|---|---|
| `DUCTUS_PROMOTE_FROM` (`--promote-from`) | The engine to pull from, as `ductus deploy --to` takes it. Release mode only | none: releases come by upload, `ductus deploy` or `--from` |
| `DUCTUS_PROMOTE_FROM_TOKEN` (`--promote-from-token`) | A token on that engine with `download` (or `deploy`). Required with the address | none |

HTTPS to test is verified against the system's trusted CAs
([nuance](../nuances/releases.md#pulling-from-another-engine-trusts-the-systems-cas-only-level-2)).
`GET /api/v1/upstream` answers 404 when no engine is set, and 502 with what to do when test can't
be reached or refuses the token. One engine to pull from: a chain dev → test → prod is test pulling
from dev and prod from test.

### Only main reaches prod

An engine in release mode never reads git: it runs the release deployed to it. A release is the
commit it was made from (`ductus release` refuses what isn't committed), and it records **the
branch** it was made on. So work on a feature branch reaches prod only if someone makes a release
there and deploys it. Two locks, the second one optional:

1. **Who can deploy.** CI builds releases from `main` and holds the only tokens with the `deploy`
   permission on test and prod; people get tokens without it there. This is the one that holds
   against someone determined.
2. **`DUCTUS_DEPLOY_BRANCHES=main`** on prod (a trailing `*` matches a start: `main,release/*`)
   refuses a release made on any other branch, made on a detached HEAD without a name, or made
   without git, with or without `--force`:

```text
$ DUCTUS_API_TOKEN=$PROD_TOKEN ductus deploy .ductus/releases/integrations-966ba3961b51.tar.gz --to $PROD --force -m "just this once"
stored release 966ba3961b51 on the engine
deploying: the gate runs (or a recent passing check is reused), then it's applied (in place when it can be, else by the handover)…
release 966ba3961b51 (project integrations, branch feature/lab-codes) to environment `prod`
✗ this environment takes only releases deployed to test first (DUCTUS_DEPLOY_REQUIRES), and it hasn't been deployed anywhere that this engine knows of: deploy it there, then bring it here with its record (`ductus deploy 966ba3961b51 --from <test's engine> --to <this engine>`)
✗ this environment takes only releases made on main (DUCTUS_DEPLOY_BRANCHES), and this one was made on `feature/lab-codes`: merge it, then release from there
✗ refused by this environment's rules (`rules` says why)
```

The branch is a label in the release, unsigned like the record. The same files made on a feature
branch and again on `main` (after a fast-forward merge) are one release, made on both: any of its
branches may match. In CI, a checkout of a tag or a pull request has no branch (a detached HEAD):
`ductus release --branch "$GITHUB_REF_NAME"` names it
([nuance](../nuances/releases.md#a-release-made-on-a-detached-head-records-no-branch-level-2)).
An engine in folder mode runs whatever its folder holds; it records the commit and any uncommitted
file and warns, but never refuses: one more reason for release mode on test and prod.

### Roll back

`ductus deploy --rollback -m "why"` goes back to the release that ran before the current one in
that environment (or `--rollback ID`, any release that ran there). It isn't held to the
environment's rules (the release ran there), it names whose newer work it undoes without
refusing (undoing is the point), and the gate always runs (the database may have changed since):

```text
$ DUCTUS_API_TOKEN=$OPS_PROD ductus deploy --rollback --to $PROD -m "LAB3 broke the lab feed"
rolling back: the gate runs, then it's applied (in place when it can be, else by the handover)…
rollback to release 138a7dd0ad76 (project integrations, branch main) to environment `prod`
· a rollback isn't held to this environment's rules (DUCTUS_DEPLOY_REQUIRES, DUCTUS_DEPLOY_BRANCHES): release 138a7dd0ad76 ran here before
⚠ undoes promote-demo: replaces 96e5d793f01b (deployed 2026-12-08 18:04 UTC by ci on DESKTOP-GCT6E6V): it came from commit ab7d9578adab, which this release's history doesn't have, so their change may be undone (`ductus history promote-demo`)
gate: passed in 0.24 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: code (in place)
  promote-demo: code → 17bdd164ec9d, applied in place (1 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  promote-demo 96e5d793f01b → 17bdd164ec9d
```

A rollback goes in place by the same rule as a deploy: here only the interface's code differs.

The audit log has a `release.rollback` row (`detail.from`, the release it left; `detail.undoes`),
and the deployment is marked as a rollback. **A second `--rollback` doesn't go back to what the
first one left**: it skips any release a rollback left and goes further back (here, to the first
release); to return to a release a rollback left, deploy it by its id
([nuance](../nuances/releases.md#the-default-rollback-skips-releases-a-rollback-left-level-2)).
A release that never ran in that environment is refused as a rollback ("deploy it").

**What a rollback brings back:** the whole project as that release has it, every interface's code
and settings, `ductus.yaml`, `resources.yaml`, `environments/`, and the encrypted secrets as they
were then (a rotated secret comes back old). **Not:** the engine's own settings (ductus.env), the
binary, or the database: migrations come with the binary, never with a release, so a rollback
runs none, and what the later release did stays done (messages it sent; deliveries it filtered
for a destination it removed)
([nuance](../nuances/releases.md#a-rollback-brings-back-the-whole-project-secrets-included-but-not-the-database-level-2),
[nuance](../nuances/releases.md#a-destination-a-rollback-brings-back-doesnt-get-what-waited-while-it-was-gone-level-3)).

### Deploy at a time: `--at`

`ductus deploy RELEASE --at TIME -m "why"` schedules the deploy instead of running it now: at a
time (`2026-12-19T02:00:00-05:00`) or this long from now (`3h`), at most 90 days ahead. `--rollback
--at` and `--interface ... --at` work the same way.

**When to use it:** a change that should land in the quiet hour (2 a.m., a weekend), approved
during the day, without anyone awake to type it. **When not:** a change that needs someone to
watch it land. Schedule it for when they are there, or deploy by hand.

What happens when:

- **When you schedule it:** the release is chosen (`--as-of` and a rollback's target too), and
  this environment's rules and the gate run. A failure refuses as a deploy would (409, 422), and
  nothing is scheduled. With `--interface` the gate runs at the time instead: what it composes
  depends on what runs then.
- **At the time:** the engine running the project in that environment deploys it **as you**. Your
  account (or token) is read again, so if it was disabled or revoked, or the `deploy` permission
  was taken away, the deploy fails. Everything else runs as for a deploy sent then: the
  "replaces" check, the gate again (or a check reused), then in place or the handover. The
  audit log has your `release.deploy` (or `release.rollback`) row, via `schedule`
  ([nuance](../nuances/releases.md#a-scheduled-deploy-runs-as-whoever-scheduled-it-checked-again-then-level-2)).
- **If no engine runs there at the time** (stopped, upgrading), it runs when the engine starts,
  up to 15 minutes late. Later than that it's **missed** (`release.schedule_missed`) and never
  deployed late: a time chosen for a quiet hour isn't quiet hours later
  ([nuance](../nuances/releases.md#a-scheduled-deploy-is-missed-never-run-late-level-2)).

```text
$ ductus deploy 212583ebcc72 --at 1h -m "again, in the quiet hour"
scheduling it for 2026-12-15 02:25:40 -05:00: the gate runs now…
scheduled: deployment 5 of release 212583ebcc72 at 2026-12-15 02:25:40 -05:00 (gate passed: check 7659)
  list: ductus deploy --scheduled   cancel: ductus deploy --cancel 5
$ ductus deploy --rollback --at 3s -m "back to the first, scheduled"
scheduling it for 2026-12-15 01:25:43 -05:00: the gate runs now…
scheduled: deployment 6 of release 7427b4d0a2b8 at 2026-12-15 01:25:43 -05:00 (gate passed: check 7660)
  list: ductus deploy --scheduled   cancel: ductus deploy --cancel 6
$ ductus deploy --scheduled
   6  waiting    2026-12-15 01:25:43 -05:00  rollback to 7427b4d0a2b8  by ci: back to the first, scheduled
   5  waiting    2026-12-15 02:25:40 -05:00  212583ebcc72  by ci: again, in the quiet hour
$ ductus deploy --cancel 5
cancelled: scheduled deployment 5 (release 212583ebcc72) won't run
```

A few seconds later the rollback had run:

```text
$ ductus deploy --scheduled
   5  cancelled  2026-12-15 02:25:40 -05:00  212583ebcc72  by ci: again, in the quiet hour
        cancelled by ci
   6  done       2026-12-15 01:25:43 -05:00  rollback to 7427b4d0a2b8  by ci: back to the first, scheduled
        applied in place: 1 interface took its new code between two messages; the others never paused
```

`--scheduled` lists every deploy still waiting (soonest first), then the last 20 that ended, with
what came of each. `--cancel ID` cancels one that waits (`release.unschedule`). The API is the
same: `POST /deployments` with `at` (201, with what was scheduled), `GET /deployments/scheduled`,
`DELETE /deployments/scheduled/{id}`. The Releases page lists them too, with **Cancel**, and its
deploy dialog has **When: At a time**.

**What it costs:** nothing while nothing is scheduled. The engine reads the table once, beside its
start, then waits until a schedule or cancel through its API wakes it. With a deploy waiting, it
reads again when that deploy is due (at the latest an hour on). Schedule through the engine that
runs the project (the one `ductus deploy` talks to): it's the one whose timer the schedule wakes
([nuance](../nuances/releases.md#schedule-a-deploy-through-the-engine-that-runs-the-project-level-2)).

### As it was then: `--as-of`

`ductus deploy --as-of TIME -m "why"` deploys the release that ran in that environment at a time
(`2026-12-14T08:00:00Z`) or this long ago (`2d`), without looking up its id. With `--interface`,
only that interface's work from it: **one interface put back as it was**, everything else as it
runs. With `--rollback`, the whole of it as a rollback. If nothing of the project ran there then,
it's refused (409).

**When to use it:** "the lab feed worked yesterday morning": put its code back as it was then while
someone finds what broke. **When not:** to go back to the previous release; plain `--rollback`
does that.

```text
$ ductus deploy --as-of 2026-12-15T06:25:39Z --interface release-demo-adt -m "its code as it ran then"
deploying release-demo-adt only: the engine composes a release of what runs there with it from this one, the gate runs on it, then it's applied (in place when it can be, else by the handover)…
release 212583ebcc72 (project integrations, branch main) to environment `prod`
· release-demo-adt (changed) from release 212583ebcc72, over 7427b4d0a2b8 as it runs here (it differs from what runs only there, so it's release 212583ebcc72 itself)
gate: passed in 0.3 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· release-demo-adt: code (in place)
  release-demo-adt: code → bb37528fc711, applied in place (2 ms)
✓ applied in place: 1 interface took its new code between two messages; the others never paused
changed 1 interface:
  release-demo-adt dc57f91f79d2 → bb37528fc711
```

It's held to everything a deploy of that release is held to (the rules, the "replaces" check, the
gate), since that's what it is.

### Changing lanes

A release that changes an interface's lanes (`ordering.partitions` up or down, or `ordering.key`),
a rollback past one that changed them included, deploys like any other, with messages waiting or
not, in place (the interface restarts alone): from then on new messages go to new lanes, the
messages waiting in the old lanes are sent first, and a patient's new messages wait behind their
older ones
([nuance](../nuances/ordering.md#after-a-change-of-ordering-new-messages-of-a-key-wait-for-its-older-ones-level-4)).
Here prod is rolled back from 8 lanes to 2 while a sender sends and the receiver is down
(`scripts/demo-promote.sh`, step 11):

```text
waiting on prod: 61; lanes (first+count): 2+8
$ DUCTUS_API_TOKEN=$OPS_PROD ductus deploy --rollback --to $PROD -m "8 lanes broke the lab feed"
rolling back: the gate runs, then it's applied (in place when it can be, else by the handover)…
rollback to release a7355bd7b964 (project integrations, branch main) to environment `prod`
…
gate: passed in 0.25 s (no passing check of it here by Ductus 0.9.0 in the last 1 h, with nothing deployed to `prod` since)
· promote-demo: ordering (in place, restarting alone: `ordering` changed (what a start sets up for it: how it stores, lays out in lanes or runs its messages))
  promote-demo: ordering → 20182614d985, restarted alone (14 ms)
✓ applied in place: 1 interface was restarted alone on new settings; the others never paused
changed 1 interface:
  promote-demo 8e8d1087e53b → 20182614d985

waiting on prod: 200; lanes (first+count): 2+8 10+2
```


The 8 lanes are numbered 2–9 (the first release's 2 lanes settled once release 4 was deployed,
nothing waiting in them), the 2 new ones 10–11. Once the receiver is back:

```text
waiting on prod: 0; lanes (first+count): 10+2
final: received 200 | unique 200 | duplicates 0 | out of order 0 | patients 10
```

The gate's `validate` notes the change (`DUC311`), never refuses it. Once the receiver is back,
every message arrives once and each patient's in order, and the old lanes settle
(`interface.lanes_settled` in the audit log). Should the restart fail after its new lanes were
written (or a handover, when a project file changed in the same release), the new lanes it stored
nothing in are taken back and it runs as before; messages it did store in them wait for the next
start, restart or handover
([nuance](../nuances/ordering.md#a-handover-that-fails-after-storing-messages-in-new-lanes-leaves-them-for-the-next-start-level-5)).

## From the web UI: the Releases page

Everything above, without a shell: **Engine → Releases** in the [console](console.md). Anyone
signed in sees it; storing, checking, deploying, rolling back and downloading need the `deploy`
permission (the buttons aren't shown without it, and the engine refuses all the same).

**When to use it:** a release manager or on-call operator promoting what CI built, or going back
to yesterday's release at 3 a.m. **When not:** CI itself (it uses `ductus deploy` or the API, and
holds the only `deploy` token on prod if you followed [Only main reaches prod](#only-main-reaches-prod)).

**The list (`/releases`)** shows, at the top, what this engine runs and this environment's rules
(`DUCTUS_DEPLOY_REQUIRES`, `DUCTUS_DEPLOY_BRANCHES`, how long a check is reused), or that it runs a
project folder (folder mode: releases can be stored and checked there, not deployed). Then:

| Part | What it shows |
|---|---|
| **On test** | Only when this engine [pulls from another](#pull-from-test-ductus_promote_from): that engine's releases of this project, each with **Bring to prod** (stored here with its record of where it went; nothing deployed) or a link when it's stored here already |
| **Stored here** | Every release on this database, newest first: its id (the one running marked **Running here**), project, branches, commit, who made it, when and why, the environments it went to, and its last check per environment (✓/✗). **Upload a release** stores a file `ductus release` wrote, as `POST /releases` does |
| **Scheduled for prod** | Only once a deploy was scheduled here: those waiting, soonest first, with **Cancel**; then the last 20 that ended (done, failed, missed, cancelled) and what came of each ([Deploy at a time](#deploy-at-a-time---at)) |
| **What ran in prod** | One line per run, newest first: the release, when, by whom, why, whether it was a rollback; **Roll back to it…** on each earlier one (the one `ductus deploy --rollback` would pick is highlighted) |

**A release's page (`/releases/<id>`)** shows what it is, **what it changes here** (each
interface that changes, is new here or would be removed, with the code versions from → to, and
whether the project's own files change: worked out from the versions, no gate run; and **how it
would apply**: "It applies in place" or "It needs the handover" with the reason, and an
**Applies** column per interface, [as a deploy works it out](#in-place-or-by-the-handover), from
the two releases' interface.yaml files as stored), where it went
(and whether this database recorded it or a release file said so), every check of it with its
report as `ductus release check` prints it (an older check's report is fetched when you open it),
and its interfaces with their files (on demand: the manifest is hundreds of KB at a thousand
interfaces). Its buttons: **Check against prod** (the
gate, recorded), **Download** (the file, record included), **Deploy to prod…**.

**Deploy to prod…** opens a dialog with what it changes and this environment's rules, then:

1. **Check first** (optional): the gate runs against this environment and its report shows in the
   dialog. A failed check keeps **Deploy** disabled: fix what it found. A passed one is reused by
   the deploy (the pre-run), so Deploy then takes about a second, not the gate's time again
   (unless `DUCTUS_DEPLOY_REUSE_CHECK=0`, which the dialog says).
2. **A reason** (required except in `dev`), then **Deploy**: the engine's rules, the "replaces"
   check, the gate (or the reused check), then the release applied in place or by the handover.
   The dialog waits for the answer: seconds, plus the gate's time when it runs.
3. **Refused:** the engine's own words show: which rule, or whose work it would undo (each
   interface, who deployed it and from which commit). Only after a refusal names someone's work
   does **Deploy over their work** appear: tick it and Deploy again (forced, recorded as
   `release.force`, as `--force` is). This environment's rules are never skippable here either.
4. **Deployed:** the outcome, the gate, and what changed; every page refreshes on the new engine
   ([nuance](../nuances/releases.md#a-deploy-from-the-releases-page-waits-for-the-gate-and-the-handover-level-1)).

**When: At a time** in the same dialog schedules it instead (a time in your browser's zone): the
gate runs now, and the dialog says it's scheduled; the list above shows it until then.

**An interface's Tests card** (on its page, in release mode) shows its tests as the gate last ran
them for the release running here: each test passed, failed (with the error and where) or not run,
from which check, and how the release's tests went when it was made. A check runs only the tests of
what a release changes (unless `--all-tests`), so an interface the running release didn't change
says so instead. `GET /interfaces/{name}/tests` is the same.

**Roll back to it…** is the same dialog without the check (a rollback always runs the gate, and
isn't held to the rules): a reason, then **Roll back**.

What the page says a release changes is a comparison of code versions, not a check
([nuance](../nuances/releases.md#what-a-release-changes-here-is-worked-out-from-code-versions-not-checked-level-2)):
**Check first** is what tells you whether it works here.

## Measured

On a 4-core (8-thread) Linux machine, against a local Postgres (`scripts/bench-release.sh`;
details in [architecture](../architecture.md#releases-07432-releasers-the-clis-releasers)):

| Project | `ductus release` (tests run) | Its file | `release check`, everything new | Nothing changes | A tenth changes |
|---|---|---|---|---|---|
| `ductus init`'s, 1 interface, 13 files | 0.1 s | 4.3 KB | 0.9 s | 0.8 s | 0.9 s |
| The guides' 6 interfaces, 38 files | 1.2–2.1 s | 15.7 KB | 1.2–1.4 s | | |
| 1,001 interfaces, 2,002 tests, 5,023 files | 4.1–4.3 s | 142 KB | 8.6–8.9 s | 4.7–5.6 s | 5.2–5.4 s |

What grows with the project is `validate`, which the gate always runs whole (about 5 s of the
gate at a thousand interfaces); the tests grow only with what the release changes. A release
made on Windows from a CRLF checkout has the same id as one made on Linux (measured natively).

Stored on an engine, the 1,001-interface project (the engine running the next commit):

| | Time | The database grew by |
|---|---|---|
| `POST /releases`, the first release | 0.34 s | 1.3 MB |
| `POST /releases`, the next commit (a shared file changed under 101 interfaces) | 0.17 s | 131 KB |
| `POST /releases`, one stored before | 0.04 s | nothing |
| `POST /releases/{id}/check`, nothing changes / a tenth changes / `all_tests` | 5.9–6.1 s / 6.3–6.5 s / 9.8–10.1 s | a check's row |

The engine's intake on one interface (20,000 HL7 messages over 4 connections, the same machine
and Postgres): 799–809 messages a second alone, 641–655 over a run during which one `all_tests`
check ran; nothing refused or lost.

Deployed to an engine in release mode, the same 1,001-interface project (`ductus deploy`, timed
from the command to its answer):

| | Time | Sending paused |
|---|---|---|
| A release deployed, the gate run (4.6–4.7 s of it) | 5.7–6.0 s | 62–159 ms |
| A release deployed, a passing check reused | 0.95–1.0 s | 48–85 ms |
| The new engine unpacking a release from the database (5,023 files, 1.1 MB) | 0.18–0.24 s, before it's ready | none (the old engine still sends) |
| A restart with the release's folder there: finding the release | 9–27 ms | (a restart's) |
| An engine in release mode with nothing deployed, to `started` | 0.37 s | |

The gate is what a deploy waits for; check the release on the engine before the change window
and the deploy itself takes about a second.

Promoted and rolled back, the same project (0.7.4.4.3, `scripts/bench-release.sh`, three rounds):

| | Time | Sending paused |
|---|---|---|
| `GET /releases/{id}/file` (what `deploy --from` fetches; 142 KB) | 0.16–0.17 s | |
| The fetched file stored again, its records merged | 0.03–0.05 s | |
| A rollback, the gate run (4.7–4.9 s of it), the release's folder there | 5.8–6.0 s | 51–98 ms |
| A rollback, the release unpacked again | 6.2 s | 177 ms |
| Deployed forward again after it (the gate run) | 5.9–6.3 s | 93–184 ms |

A rollback costs what a deploy with its gate costs: the gate is most of it, and it always runs.

The handover itself at 1,001 interfaces (`IN_PROCESS=1 scripts/bench-handover.sh`, asked by
SIGHUP, a sender on 4 connections at 200 messages a second), in the engine's own process against
a new process (the package's way):

| | In the engine's process | A new process |
|---|---|---|
| The new engine ready | 586–709 ms | 682–786 ms |
| Sending paused | 508–627 ms | 540–642 ms |
| The sender | 0 refused, longest wait 142–168 ms | 0 refused, longest wait 141 ms |
| Memory | 95 MB before; 138–167 MB at the peak (both engines); 120–136 MB after ten handovers | 96 MB each, two processes while they overlap |

A deploy **in place** at 1,001 interfaces (0.7.5.1, `scripts/bench-deploy.sh`: release mode, 4
pool threads, three rounds each). Four interfaces received 100 messages a second each (S, whose
transform awaits an HTTP lookup, 2 a second): A (the one deployed), S and T sharing its thread, O
on another. The release was stored and checked beforehand, so the deploy reused the check; "send
latency" is from stored to sent:

| | Applied in | The changed interface's pause | The other interfaces' send latency, max |
|---|---|---|---|
| No deploy (for comparison) | | | 34–92 ms |
| A code change to 1 interface | 88–133 ms | 0.1–8 ms (its code loaded in 1.3–1.6 ms) | 30–95 ms |
| A code change to 50 interfaces | 141–157 ms | 1.0–1.4 ms per load (49 interface × thread loads) | 25–58 ms |
| A code change to 1, another interface on its thread waiting 300 ms on a lookup | 88–110 ms | its code loaded in 1.6 ms (the lookup isn't waited for) | 28–60 ms |

What it changes here (`plan` in the answer, comparing the two releases' interface.yaml files)
took 1.6–7.2 ms of that; the certificates worked out again once per deploy, 4–9 ms, off the
thread that receives. `ductus deploy` answered in 0.25–0.37 s. In two of the run's eleven
phases, one of them with no deploy, every interface's ACKs and sends waited together for 250–660 ms:
a pause of the whole engine's database writes on this machine, not of the deploy (its cause
isn't confirmed; it hits the intake of interfaces the deploy doesn't touch). Every message
arrived once, in order.

Interfaces **added and removed** in place, the same engine and traffic (0.7.5.2.1, one round
each; the added interfaces are shaped like the others, MLLP on ports of their own, with no traffic
of their own; this run's phase without a deploy: the others' p99 22–33 ms, max 92–95 ms):

| | Applied in | `ductus deploy` answered in | The other interfaces' send latency, p99 / max |
|---|---|---|---|
| 1 interface added | 174 ms | 0.45 s | 23–34 ms / 38–45 ms |
| 1 interface removed | 119 ms | 0.23 s | 21 ms / 30–32 ms |
| 50 interfaces added | 439 ms (their code loaded in 2.1 ms each on average, 8.7 ms at most) | 0.63 s | 44–47 ms / 65–70 ms |
| 50 interfaces removed | 560 ms (each stopped in turn, its stores in flight finished first) | 0.66 s | 21–25 ms / 30–45 ms |

Adding 50 at once is the one that shows in the others' latency: their p99 roughly 15 ms higher
for that deploy, as fifty modules load on the four threads they share. To add many interfaces
during a busy hour without that, deploy them in a few smaller releases. 100 cycles of one
interface added and removed again (200 deploys): the engine went from 245 MB to 268 MB over the
first 25 cycles, then stayed at 270–271 MB through the 100th: it doesn't grow with each cycle.

A **port moved** in place, the same engine and traffic (0.7.5.2.2, one round each way: an MLLP
interface on the deployed one's thread, no traffic of its own, moved to another port and back;
this run's phases with a code change to 1 interface: the four sent to, p99 14–23 ms, max 14–38 ms):

| | Applied in | `ductus deploy` answered in | The other interfaces' send latency, p99 / max |
|---|---|---|---|
| A port moved | 116 ms | 0.31 s | 18–20 ms / 19–38 ms |
| Moved back | 133 ms | 0.26 s | 19–24 ms / 20–37 ms |

As fast as a code change, and the others don't notice it: the new port is opened beside the old
one, so a move costs no more than the interface's other parts being swapped.

A **variable's new value** in place, the same engine and traffic (0.7.5.2.3, one round each; only
the environment file changes; this run's phases with a code change to 1 interface: p99 14–24 ms,
max 19–43 ms):

| | Working out the plan | Applied in | `ductus deploy` answered in | The other interfaces' send latency, p99 / max | Longest ACK wait |
|---|---|---|---|---|---|
| A variable moving 1 interface's port | 24 ms | 109 ms | 0.34 s | 20–22 ms / 25–43 ms | 26 ms |
| A variable in every interface (each destination's `timeout`): all 1,001 changed | 129 ms | 800 ms | 1.18 s | 448–481 ms / 494–504 ms | 186 ms |

**When to act:** a variable that reaches a handful of interfaces costs what a code change costs;
the plan reads every interface.yaml and code file once a variable changes (24 ms at 1,001,
against 3–6 ms for a code change). A variable that reaches every interface restarts all of them
at once: their sending waits up to about half a second and ACKs up to 0.2 s at 1,001 interfaces.
Nothing is refused or lost, but deploy such a change (a timeout or URL every interface shares) in a
quiet moment, as you would a handover.

**One interface out of a release** (`--interface`, 0.7.5.3.2), the same engine and traffic (one
round each; this run's baseline p99 19–50 ms, max 40–115 ms): A taken alone from a release
changing A and T, then A and T from the next release sent at once. The composed release can't be
checked before the deploy (it doesn't exist yet), so its gate runs inside it:

| | Reading both releases + composing + storing | The gate | `ductus deploy` answered in | The interfaces' send latency, p99 / max | Longest ACK wait |
|---|---|---|---|---|---|
| A alone | 236 + 122 ms (3,020 files) | 6.2 s | 7.0 s | 101–127 ms / 113–194 ms | 93 ms |
| A and T sent at once (T waited 6.5 s, then was the release itself) | 141 + 155 ms | 5.9 s, then 5.0 s | 12.3 s | 62–79 ms / 95–104 ms | 45 ms |

Applying stays what a code change costs (A's code loaded in 3–7 ms, paused under 1 ms); what
raises everyone's latency is the gate running on the engine's CPUs, as any check does
([above](#check-it-there)). **When to act:** at a thousand interfaces, compose on test engines
freely; on a busy prod engine, a composed deploy carries a check's cost, like a deploy whose check
wasn't run first. Deploys sent at once queue for seconds each: give a pipeline's `--timeout` room.

**Memory over many deploys:** the engine went from 242 MB to 278 MB over 100 deploys of one
interface in a row: 26 MB over the first 25, then about 130 KB a deploy (code an interface no
longer runs stays loaded in its thread's isolate:
[nuance](../nuances/releases.md#a-deploy-in-place-pauses-the-changed-interface-while-its-code-loads-level-3)).
The engine gives it back by itself: once a thread's replaced code passes
[`isolates.superseded_mb`](../reference/config/ductus.md#isolates) (64 MB), its interfaces move,
one at a time between messages, to a fresh isolate on a new thread and the old one ends
([nuance](../nuances/releases.md#a-thread-that-holds-too-much-replaced-code-gets-a-fresh-isolate-and-its-interfaces-start-over-level-3)):
their module-level state starts over, as at a restart. Nothing to do; the log says
`renewed: …` each time.

What a renewal costs, the same engine (0.7.5.3.3, `scripts/bench-deploy.sh` phase 10, with
`superseded_mb: 0.05` so that deploys of A renew A's thread, which runs 251 interfaces; two runs,
each with one renewal under traffic and 51 without):

| | Under traffic (A, S, T at 100 msg/s on that thread, O on another) | Without traffic, 102 renewals |
|---|---|---|
| Loading the 251 interfaces on the new thread (nothing paused) | 337–363 ms | |
| The whole renewal, the moves included | 444–541 ms | 275–320 ms |
| The longest one interface paused while it moved | 16–88 ms (it finishes the message in hand first) | 0.6–1.6 ms |
| The interfaces' send latency, max | 45–95 ms; once 162 ms (O, on another thread) | |
| The senders' longest ACK wait | 61–76 ms (that run's baseline 43–67); in the other run 146 ms on every sender alike (its baseline 86) | |

Memory over 100 deploys of A in a row on that engine, each second one renewing (after a
renewal, the next version of A costs less than 0.05 MB: the shared table it imports was counted
for whichever interface loaded it first): 229, 225, 234, 226 MB every 25 deploys, flat. The same
engine before, without renewals, rose by 30 MB over its 100 (314 to 344 MB). Four pool threads
were left at the end: each renewed thread had ended. (Before the engine gave the ended threads'
freed memory back to the system, as it does after a handover, the same run still rose 278 → 297
MB: glibc keeps what a thread's arena freed.) At the default 64 MB, a thread like A's is renewed
after 1,200 to 2,700 deploys of interfaces like A on it (a version of A costs 24–54 KB).
**When to act:** never for the renewal itself. If your senders' timeouts are within a couple of
hundred milliseconds of their usual ACK times, raise `superseded_mb` so it comes less often.

What the Releases page reads, the same project (0.7.4.5, `scripts/bench-release.sh`, three
rounds; 2 releases stored, 13 deployments of them, the release read checked several times):

| Call | Time | Size |
|---|---|---|
| `GET /engine` | 5–17 ms | 1 KB |
| `GET /releases` | 3–8 ms | 1.2 KB |
| `GET /deployments` | 2–5 ms | 3.5 KB |
| `GET /releases/{id}` (what it changes here, worked out from 1,001 versions) | 25–44 ms | 350 KB: the newest check's report, `validate`'s output a line per interface |
| The same with `?manifest=true` | 36–47 ms | 710 KB |

With every check's report, as it was before this step, the same release's page was 5.1 MB: only
each environment's newest report comes with it now, the others when opened.

## Try it

`scripts/demo-promote.sh` runs the promotion and rollback above: three engines in release mode,
each with its own database (dev, test, prod; prod with `DUCTUS_DEPLOY_REQUIRES=test` and
`DUCTUS_DEPLOY_BRANCHES=main`), a release refused by prod then deployed to dev and test and
promoted with `--from`, a feature branch's release refused even forced, a colleague's work
refused then forced in test, two rollbacks, the release's file saying where it went, the
lanes limit, one interface taken out of a release (`--interface`) to test and then prod (the
release whole refused there, an interface needing a shared file another loads refused), and two
deploys sent at once taking their turns.

`scripts/demo-release.sh` does all of the above on a fresh `ductus init` project against your
database: a release, the same id from a CRLF checkout, a change not committed refused, the gate
without and with the database, nothing changed after a start, a commit's change tested, an edited
release refused, and nothing written; then, on an engine, `deploy` refused to a viewer, the
release stored, stored again (the same id), refused without the permission, checked by the engine,
and listed; then an engine in release mode: nothing deployed, the first release deployed (the
gate run), the next one checked and deployed (the check reused), and the first one again by
someone else refused.
