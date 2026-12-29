# Upgrade

How to move a running Ductus to a new version: what the version numbers promise, how to find out
what the new version will do before you install it, the steps for each way of installing, what
happens to the database, and how to go back. For deploying a change to your own project (new
interface code, a new interface), the same tools apply: see
[Deploy a change](install/linux.md#deploy-a-change-upgrade).

The short version, for a server installed from the Linux package:

1. Unpack the new version's [portable archive](install/archive.md) anywhere on the server.
2. `./ductus upgrade --check --replay 1d --env-file /etc/ductus/ductus.env --root /var/lib/ductus/project`:
   it changes nothing and exits 1 when something would go wrong.
3. Install the new package. It hands the running engine over to the new version: receiving never
   stops. (Windows: the same with the `.zip` and the MSI; only the upgrade from 0.9 has a gap.)
4. Look: `systemctl status ductus`, then the console's Overview ("took over from …").

## Versions and what's supported

**What:** a version is `MAJOR.MINOR.PATCH` ([semver](https://semver.org)): `0.6.0`, `0.6.1`,
`1.2.0`. `ductus --version` prints it; the console's Overview, `GET /api/v1/engine` and
`ductus upgrade --check` show the version of every engine on the database.

**What each kind of version promises:**

| | Before 1.0 (now) | From 1.0 |
|---|---|---|
| Configuration keys, SDK functions, CLI options, API operations and fields, metrics, audit actions, codes | May change in any minor version; the release notes say what | A minor may *add* one, or *deprecate* one: it keeps working, `ductus validate` warns and names the replacement, VS Code strikes it through. Only a major removes it or changes its type. The repository's [`surface/`](https://github.com/thorst/ductus/tree/main/surface) lists every one, and a test fails when one goes |
| The database | Every version only adds (new tables and columns); older versions run on what newer ones added | The same in every minor. A major may also remove what an earlier minor stopped using |
| Upgrading across versions | From any version to any later one; to 1.0 from 0.9 only ([required stops](#required-stops)) | Within a major, from any version to any later one. A major only from the latest minor of the one before (5.0 from 4.latest): the engine will refuse to skip, and `upgrade --check` will print the path (built with the first major that needs it) |
| Going back | To the version you came from | To the previous minor; never back across a major |

**Why:** a hospital upgrades rarely and needs to know an upgrade won't strand a project or a
database. Deprecating in minors and removing only at majors means a project that validates
without warnings on 4.9 starts on 5.0. A database that only grows within a major is what makes
going back a matter of installing the older program.

**What's supported:** from 1.0, the newest minor gets security fixes, as patch releases. So does
the minor before it, for **90 days** after the newest minor's first release: 1.0 gets them until
90 days after 1.1.0 is out, and that release's notes give the date. Older minors get none, so plan
an upgrade within those 90 days
([SECURITY.md](https://github.com/thorst/ductus/blob/main/SECURITY.md)). A patch of the minor
before carries the fix only; nothing from the newer minor comes with it.

**Docs for your version:** docs.getductus.com describes the newest minor; each minor from 1.0 keeps
its own at `docs.getductus.com/X.Y/` (`/1.0/`), with a version menu at the top of every page. The
offline docs in each release's files are that release's.
0.9 and earlier get none: the fix is in the next release. When one can't wait,
[build your version with the fixed library](operate/vulnerabilities.md#patch-it-yourself). Long-term-support
versions, for sites that stay on one version for a year or more, are planned once clustering
(v1.2) is stable.

### What a patch changes

**What:** a patch (1.0.0 to 1.0.1) carries fixes only. It has no database change and no new or
removed setting, command or API field; CI refuses a patch that has one. **Why it matters:** a change
board can approve it as a library update. Its release notes end with **Libraries changed**, the
whole list, such as "Only `rustls` 0.23.45 → 0.23.46". Going back is installing the version before.

**What it can still change** is behaviour that was a bug: read the notes, and run
`ductus upgrade --check --replay 1d` as for any upgrade. A patch that fixes the Windows service's own
program stops the service for a few seconds, and its notes say so
([nuance](nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)).

**Several engines on one database** may run different versions while you upgrade them one at a
time: each runs its own interfaces, and the older ones keep working on what the newer one added.
Don't leave them on different versions for longer than the upgrade: a fix you upgraded for
isn't on the ones you haven't.

## Before every upgrade: check, then replay

### `ductus upgrade --check`

**What:** the *new* version's program reads the database and the project and says what its first
start would do. It changes nothing: not the database, not the project folder.

**Why:** otherwise the first place you learn that a database change works through a 50 GB table,
or that your tests fail under the new SDK, is the restart itself, in the change window.

**When:** before every upgrade, from the new version's [portable archive](install/archive.md#before-an-upgrade)
(no install needed), on the server or any machine that reaches the database, with the service's
settings. A read-only login is enough (`GRANT pg_read_all_data TO ductus_check`). Run it again
on the day: the database and the project may have changed since.

**Default:** it checks everything below; `--replay 1d` adds a replay of a day's traffic; `--json`
gives one document (for a change ticket). Exit 0: nothing in the way. Exit 1: something would
refuse the start or fail the project.

From a lab engine (`DESKTOP-GCT6E6V` is the machine it ran on):

```text
$ ./ductus upgrade --check
ductus upgrade --check: what version 0.9.0 would do here (nothing is changed)

The database
✓ migrations: nothing to apply

Engines on this database
✓ 18ef596b734f15aa-1725 on DESKTOP-GCT6E6V (pid 5925): version 0.9.0, environment dev, since 2026-12-08 18:04 UTC, runs 1 interface(s)

The project (., environment dev)
✓ validate: valid
    ⚠ adt-in: about.from: add the sending system's `application` or `vendor`
    ⚠ adt-in: destination `archive`: add `application` or `vendor` (on the destination, or about.to for all)
    ⚠ adt-in: destination `lab`: add `application` or `vendor` (on the destination, or about.to for all)
✓ test: 1 passed, 0 failed

Between versions
✓ required stops: 0.9 (a version before 0.9 upgrades to 0.9 first; from 0.9 on, to any later 1.x)
✓ deprecated settings: none used

ready to upgrade to 0.9.0 (checked in 0.3 s)
```

What each section means, and what to do when it isn't ✓:

| Section | It says | When it isn't ✓ |
|---|---|---|
| The database | A database from before 0.9 (✗: [install 0.9 first](#required-stops)); the changes (migrations) the first start applies, each with what it does; for one that works through an existing table, the table and its size now (⚠) | ⚠ heavy: plan the window by the table's size, and time it on a restored copy first ([below](#database-changes-migrations)). ✗ failed or edited: every start would refuse; don't upgrade, ask for help |
| Engines on this database | Every engine running on it: host, process, version, environment, how many interfaces | Engines you didn't expect: find out whose they are before you go on. Engines before 0.6.2 aren't recorded: look on each server |
| The project | `ductus validate` and `ductus test`, run with the new version's SDK and type checker | Fix the project (or the new version broke it: then don't upgrade yet). The full output is under the line |
| Between versions | Versions you must install on the way ([0.9, before 1.0](#required-stops)), and settings the new version deprecates | Replace each deprecated setting with the one named; it still works until the next major |
| The last … replayed | With `--replay`: the period's traffic through the new version, compared ([below](#ductus-replay-what-it-does-to-real-traffic)) | ✗: read the differences before going on. ⚠ "outputs not compared": only decisions were compared, so a changed field can't show; run it where the installed version is, or name that binary with `--against` |

A failing check, here a test the new version fails, ends with the count and exits 1:

```text
$ ./ductus upgrade --check --replay 1h
…
The project (., environment dev)
✓ validate: valid
…
✗ test: 0 passed, 1 failed
    adt-in
      ✗ sets the receiving application and keeps the patient  (interfaces/adt-in/archive.test.ts:4:1)
          expected "RECEIVER", got "LAB"
          at interfaces/adt-in/archive.test.ts:6:28

    0 passed, 1 failed
…
The last 1h replayed through 0.9.0 (nothing is sent)
✓ replay against the record and kept outputs: 300 message(s), 600 comparison(s), 0 identical, 600 same decision (outputs not compared), 0 different
    note: no installed version found (/usr/bin/ductus): outputs compared with kept outputs only; name a binary with --against
⚠ replay: outputs not compared: 600 comparison(s) matched by decision only (both sent), not by what was sent, because no version ran beside this one and no destination keeps its outputs; to compare outputs, run it on the server, where the installed version runs beside it, or name the installed binary with --against PATH

1 problem(s): fix them before upgrading (checked in 0.4 s)
```

The replay there passed although the code now sets MSH-5 to "LAB" in every message: this lab has
no installed version and keeps no outputs, so all it could compare was that each message was
still sent. That's what the ⚠ is for. "Identical" is only ever claimed for an output that was
compared.

On a database no version has run on yet, the first section says so instead: "a new database: the
first start creates every table (36 migrations)".

`--json` gives the same as one document: `ok` and `problems`, every check with its `section`,
`level` and `text`, and the details (`migrations.pending` with each one's tables, `engines`,
the project's `validate` and `test` output):

```text
$ ./ductus upgrade --check --json
{
  "version": "0.9.0",
  "ok": true,
  "problems": 0,
  "seconds": 0.26,
  "checks": [
    {
      "section": "database",
      "level": "ok",
      "text": "migrations: nothing to apply",
      "more": []
    },
…
```

### `ductus replay`: what it does to real traffic

**What:** `ductus replay --since 24h` runs a period's stored messages through the new version's
engine and your project's code, sends nothing and writes nothing, and compares what each
destination's code decides (sent and exactly what, filtered and why, quarantined and why) with
the installed version run beside it on the same messages, with what was recorded, and with kept
outputs. `ductus upgrade --check --replay 1d` runs it as part of the check.

**Why:** "what will change?" is the question a change board asks, and the usual evidence is weeks
of testing by hand on a test system. A replay of production's own traffic answers it in minutes,
message by message, field by field.

**When not:** it isn't a load test (one thread, one message at a time:
[measured](nuances/upgrades.md#what-a-replay-costs-and-where-level-3)), and it can't compare code
that writes (`db().execute`, a `POST`): those messages are reported as not comparable
([why](nuances/upgrades.md#a-replay-doesnt-write-those-messages-cant-be-compared-level-3)).

**What it compares with, by default:** the version installed on the server (`/usr/bin/ductus`,
`C:\Program Files\Ductus\ductus.exe`), run beside it; that needs the installed one to be 0.6.6.4
or later ([why](nuances/upgrades.md#a-replay-compares-outputs-with-the-installed-version-from-0664-on-level-2)).
**Without an installed version, outputs are compared only where they were kept**
(`save_output: true`). Every other destination is compared by its decision alone, and the report
counts what it could compare separately:

| Count | Means |
|---|---|
| identical | Compared whole and the same: the output, with the installed version's or a kept one; or a filter or quarantine with its reason (those have no output) |
| same decision (outputs not compared) | Both sent, but there was nothing to compare the output with: a changed field wouldn't show |
| different | The output, the decision or its reason changed: the replay fails (exit 1) |

When no output was compared at all, the report ends with **⚠ outputs not compared** and the fix,
in the terminal, the `--json` document (`outputs_not_compared`) and the HTML page alike; `upgrade
--check --replay` shows it as a warning (exit 0: nothing differed, but little was checked). On a
machine without the installed version, name it: `--against /path/to/old/ductus`.

A difference the installed version shares with the new one isn't the upgrade's: the data it looks
up changed since the message was sent. The report calls it **drift** and doesn't fail for it
([nuance](nuances/upgrades.md#a-difference-from-the-record-can-be-the-data-not-the-code-drift-level-3)).

For a change board, `--report replay.html` writes a page with the versions, the period, the counts
and a SHA-256 checksum. Examples in it quote field values from real messages: keep it as you keep
patient data, or make it with `--hide-values`
([nuance](nuances/upgrades.md#a-replays-report-holds-patient-data-unless-you-hide-it-level-2)).
The same tool compares a *code* change with `--baseline <git revision>`:

```text
$ ductus replay --since 1h --baseline HEAD --report replay.html
adt-in: 300 message(s) replayed in 0.1 s
ductus replay: version 0.9.0 against the project at HEAD, 2026-12-08 17:05 to 2026-12-08 18:05 UTC, environment dev (nothing was sent)

adt-in: 300 message(s) in 0.1 s
  note: 600 record(s) were decided by other code than this (a85bbededa4f): 36f6d799503b (600); a difference from the record may be that change
  ✗ archive: 300 compared, 300 different
      vs the project at HEAD: MSH-5 differs in 300 message(s) (e.g. message 1: "RECEIVER" → "LAB")
  ✗ lab: 300 compared, 300 different
      vs the project at HEAD: MSH-5 differs in 300 message(s) (e.g. message 1: "RECEIVER" → "LAB")

300 message(s), 600 comparison(s): 0 identical, 600 different, 0 drift, 0 not comparable, 0 waiting (0.3 s)
report: replay.html (sha256:858e953079565cdbaf0e7a063215d5e9e0b44bb40bef4a993249e27662653ac4)
```

Here the earlier project ran beside this one, so every output was compared: the change shows
field by field, on the same messages that passed by decision above.

**Older periods:** messages past their retention are read from the archive, for interfaces that
have one, whenever another version runs beside this one (`--baseline`, `--against`, or the
installed version). The report says how many came from there, and warns when some of the period
couldn't be compared
([nuance](nuances/upgrades.md#past-the-hot-store-a-replay-needs-another-version-to-compare-with-level-2)).

More on replay, with what the clock and `Math.random` do in it:
[Replay a period before a change](operate/resend.md#replay-a-period-before-a-change).

## Upgrading, by how you installed

### Linux packages: the handover

```sh
sudo apt install ./ductus_0.9.1_amd64.deb          # Ubuntu, Debian
sudo dnf install ./ductus-0.9.1-1.x86_64.rpm       # RHEL, Rocky, Alma
```

**What happens:** the package replaces the program and runs `systemctl reload ductus`. The new
version starts *beside* the running engine, on the same listening sockets: it reads the project,
applies the database changes and loads every interface's code while the old one carries on. Once
it's ready, the old engine stops cleanly, lets go of its interfaces, and the new one takes them
and sends. **Receiving never stops** and sending pauses for a moment (measured under real
systemd, 4 senders at 200 messages/s: 0 refused, longest wait for an ACK 0.17–0.22 s, nothing
lost: [nuance](nuances/upgrades.md#systemctl-reload-hands-over-receiving-never-stops-sending-pauses-briefly-level-2)).

The handover's own lines, from an engine handing over to the program now on disk (`systemctl
reload` runs `ductus reload`, which hands over when the program on disk is a new one, as `ductus
handover` always does; these are the lines `journalctl -u ductus` shows):

```text
$ ductus handover --control …/control
started …/ductus (pid 6359): it reads the project, migrates the database and loads every interface's code while this one runs
ductus 0.9.0 (pid 6359) is ready after 166 ms and receives beside this one: stopping this one
this engine stopped in 3 ms and let go of its interfaces: the new one takes them
handed over to ductus 0.9.0 (pid 6359): receiving never stopped, sending paused 20 ms
```

- **A new version that can't start** (a broken project, a failed database change, another engine
  owning an interface) leaves the old one serving: the install says so, `journalctl -u ductus`
  says why, and senders notice nothing. Fix what it names and `sudo systemctl reload ductus`
  ([nuance](nuances/upgrades.md#a-new-version-or-project-that-cant-start-leaves-the-running-one-serving-level-2)).
- **A start longer than 5 minutes** (a large database change) is given up by the handover:
  `sudo ductus handover --timeout 30m` instead of the reload.
- **For a few seconds two engines run**, so the server needs memory for both.
- **From a development build before 0.6.6.3** (no released version is), the package restarts
  instead of handing over; from one before 0.6.6.2 that restart refuses connections for a moment
  ([nuance](nuances/upgrades.md#on-linux-a-restart-refuses-no-connection-senders-wait-for-it-level-2)).
- **A drain refuses a handover**: resume first, or stop and start.

### Windows installer

```powershell
msiexec /i ductus-0.9.1-x64.msi /qn          # as an administrator; no need to uninstall first
```

**What happens:** the same as on Linux. The installer puts the new engine in a folder beside the
running one's, and the running engine hands over to it: the new one reads the project, applies the
database changes and loads the code while the old one carries on, then takes over. **Receiving
never stops**, the service stays Running, and `msiexec` returns once the new version runs (measured
under a sender at 200 messages/s: 0 refused, longest wait for an ACK 0.2–0.3 s, sending paused 13–17 ms, nothing lost:
[nuance](nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)).
`C:\ProgramData\Ductus` (settings, project, logs) is never touched.

- **A new version that can't start** (a broken project, a failed database change) leaves the old
  one serving, and the installer undoes itself: exit code 1603, the old version installed as
  before, and the reason in the Event Log (event 1032). Fix it and run the MSI again.
- **From 0.9, and only then, there's a gap**: 0.9's service can't hand over to another program,
  so the MSI stops it, replaces it and starts 1.0 (12 connection attempts refused, longest wait 4.6 s, nothing lost). Choose a quiet
  moment for that one. A later release that has to do it again (a new `ductus-service.exe`)
  says so in its notes. **1.2 is one:** its `ductus-service.exe` (1.1.0) ends a hung engine and
  starts it again ([the watchdog](nuances/engines.md#a-hung-engine-is-ended-after-30-s-and-started-again-level-3)),
  so the upgrade to 1.2 stops the service for a few seconds, once.
- **A start longer than 10 minutes** (a large database change): add `HANDOVERTIMEOUT=60m`.
- **For a few seconds two engines run**, so the server needs memory for both.

Details (a service stopped on purpose, a password account, Restart Manager):
[Windows installer](install/windows.md#upgrade).

### The portable archive

Replace the program and its TypeScript compiler, and hand over, as the package would:

```sh
sudo install -m 0755 ductus-0.9.1/ductus /usr/bin/ductus
sudo rm -rf /usr/lib/ductus/typescript && sudo cp -r ductus-0.9.1/typescript /usr/lib/ductus/
sudo systemctl reload ductus
```

Without the package's service (`ductus run` under your own supervisor), stop and start it with
the new program; the senders see a short gap. To hand over to the new program there too, start
the engine with `DUCTUS_CONTROL=/some/dir/control` and run `ductus handover --control
/some/dir/control` after replacing the program
([nuance](nuances/upgrades.md#deploying-project-changes-systemctl-reload-level-1)). Without a
control socket, `SIGHUP` reloads the project in the engine's own process, but on the program it
started with ([nuance](nuances/upgrades.md#sighup-reloads-the-engine-it-no-longer-ends-it-level-2)).

### Docker

Set the new version's [tag](install/docker.md#the-image) (`IMAGE=ghcr.io/thorst/ductus:1.0.1`), then
`docker compose -f packaging/docker/compose.yaml up -d`: Compose pulls the image and replaces the
container. Its ports close while the new one starts, so senders are refused for a moment.

### `ductus dev` on a laptop

Replace the program and start `ductus dev` again. Its Postgres (in `.ductus/postgres`) is kept and
updated by the new version like any other database; `ductus dev --reset` starts from an empty one.

## Database changes (migrations)

**What:** a new version may change the database: a new table, a new column, a new index. Each
change is a numbered *migration*, applied once, in order, by the first start of the version that
carries it, and recorded in the database (`_sqlx_migrations`). `ductus upgrade --check` lists the
ones still to apply, each with a sentence saying what it does, for example 0025: "keeps the names
accounts had before, and the directory's id for each directory account".

**They only add.** Within a major version, a migration never renames or removes anything the
version before uses: the old program keeps working on the new tables. That's what makes going
back safe, and what lets several engines on one database be upgraded one at a time. A store test,
on every push, starts the engine on a database that has a migration it doesn't know, as an older
program meets a newer one's database.

**Heavy ones.** Most take milliseconds. One that works through an existing table row by row (an
index built, a column filled) is marked ⚠ with the table and its size now: while it runs, the
start waits, and storing or sending waits as it says
([nuance](nuances/upgrades.md#a-migration-marked-heavy-holds-up-a-table-while-it-runs-level-2)).
Under the Linux package's service senders wait in the queue rather than being refused, for as
long as it takes. Plan the window by the size shown, and time it on a restored backup first.
There have been none since v0.5 (0011, the queue index, was the last).

**One that needs a busy table to itself** for a moment, even a quick one, waits for the queries
already reading it, and everything after it waits behind it. From 0027 on, such a migration
waits at most 2 s, then gives up, says what holds the table and changes nothing: 0027 (0.7.3.2,
the code version on each delivery) does that for `deliveries`
([nuance](nuances/deployments.md#upgrading-to-0732-waits-at-most-2-s-for-the-deliveries-table-level-3)).
Upgrade when no long report runs; if it gives up, start again once the query is done.

**When one fails** (other than giving up on a lock, above), the start refuses with the database's reason, and so does every later start
of that version until the cause is fixed. Each migration runs in one transaction, so a failure
leaves nothing half done: the database is as it was before it, and the version before still runs
on it (going back keeps you running meanwhile). A migration recorded as failed (`upgrade
--check` shows it ✗ with its number) is one that couldn't run in a transaction; none so far
does. Then every version refuses to start until it's repaired: don't edit `_sqlx_migrations` by
hand, [ask for help](https://github.com/thorst/ductus/issues).

### Required stops

**What:** a version you must install, and start once, on the way to a later one. **0.9** is the
only one so far: 1.0 upgrades from 0.9, not from anything older.

**Why:** 1.0 carries 0.9's forty migrations (0001-0040) as one, `0041`, the *baseline*: the
whole schema in one file, so a new database is made in one step and the history of how 0.1 grew
into 0.9 stops costing every start a check. A database 0.9 brought to 0040 already has all of it:
1.0's first start records 0041 as applied without running it (`upgrade --check` says so). A
database last migrated by an older version is missing some of it, and 1.0 doesn't carry the steps
that would add them.

**What you see:** from a version before 0.9, `ductus upgrade --check` fails (✗) and the start
refuses before changing anything:

```text
✗ database: this database was last migrated by a version before 0.9 (its last migration is 0033; 0.9's is 0040), and 1.0 upgrades from 0.9 only. Nothing was changed. Install 0.9 and start it once (it brings the database to 0040), then install this version (docs/upgrade.md, "Required stops")
```

**What to do:** install the latest 0.9, let it start (its migrations run then, in seconds; the
check above shows each), then install 1.0. Each step is an ordinary upgrade: the handover keeps
receiving throughout.

**Going back after the stop:** a database 0.9 migrated and 1.0 then started goes back to 0.9 as
any upgrade does ([below](#going-back-rollback)). A database **made** by 1.0 can't be opened by
0.9: it has 1.0's baseline, not the forty migrations 0.9 looks for, so 0.9 would try to make
every table again and refuse. Nobody needs that (0.9 never ran on it), but don't point a 0.9
test engine at a database a 1.0 engine created.

**Backups are the DBA's.** The engine needs no backup of its own before an upgrade, but your
usual point-in-time recovery (pgBackRest, WAL archiving) is what undoes anything at all
([PostgreSQL](install/postgres.md#backups-are-the-dbas)).

## Going back (rollback)

**What:** installing the previous version again. The database stays as the new version left it;
the previous version runs on it, ignoring what it doesn't know.

**When:** the new version misbehaves in a way `upgrade --check` and `replay` didn't show. Decide
by what you see: a project problem is fixed in the project and deployed (`systemctl reload`); a
problem in Ductus itself is a rollback, and an [issue](https://github.com/thorst/ductus/issues).

| Installed with | Going back |
|---|---|
| Linux package | `sudo apt install -y --allow-downgrades ./ductus_0.9.0_amd64.deb` (apt asks before a downgrade; `-y` answers it), or `sudo dnf downgrade ./ductus-0.9.0-1.x86_64.rpm`: the package hands over to the older program as an upgrade does (when the older one is 0.6.6.3 or later; before that, it restarts). [On a server](#going-back-under-traffic) shows one |
| Windows installer | The installer refuses to install an older version over a newer one ("A newer version of Ductus is already installed. Uninstall it first to go back."). Uninstall (`msiexec /x`), then install the older MSI: `C:\ProgramData\Ductus` and the database stay. Give `SERVICEACCOUNT=` again if the service ran as another account (a gMSA): the install sets the account afresh |
| Portable archive | Put the older program back and `sudo systemctl reload ductus` |
| Docker | Run the older image |

**What going back doesn't undo:** whatever the new version wrote stays in the database: tables
and columns the older one doesn't read. Messages received meanwhile are kept and sent as usual;
features only the new version had stop until you upgrade again. Going back across a major version
isn't possible (from 1.0 on: the major may have removed what the older one needs).

**What going back does to a database the new version migrated:** nothing. The older program
doesn't undo the new version's migrations, can't, and needn't: they only added. At its start it
sees migrations it doesn't know in `_sqlx_migrations`, leaves them as they are, and runs on the
tables it knows; what the new version added (a table, a column) stays, unused, until you upgrade
again, when the new version finds its migrations already applied and applies nothing twice.
`ductus upgrade --check` lists them as "applied by a newer version than this one" (✓, not a
problem). Two things to know:

- **Data written only into what the new version added** isn't read by the older one while it
  runs. Messages themselves are in tables every version reads, so none is lost or left waiting.
- **A migration that failed** left nothing behind: each runs in one transaction, so a failure
  undoes all of it. The new version refuses to start (each time, with the reason) and the older
  one runs on the database as it was ([Database changes](#database-changes-migrations)).

Both are shown [on a server, under traffic](#going-back-under-traffic) and tested on every push:
a store test starts the engine on a database with a migration it doesn't know, and the v0.6 demo
goes back with a package while a sender sends.

## Upgrading to 1.0: names that changed

**What:** before 1.0 froze its names ([what each version promises](#versions-and-whats-supported)),
1.0.1 renamed the ones that broke a rule the rest follow. No old name still works: a
configuration file with one fails `ductus validate` (and so `ductus upgrade --check`) with the
setting's name, a script with an old option fails at once, and nothing runs half-configured.

**What to do:** run the new version's `ductus upgrade --check` against the project, change each
name it reports using the table below, and change scripts, dashboards and API clients that use
the others. The rules, so a name you add follows them too:

1. A duration in configuration or on the command line is text with its unit (`500ms`, `30s`, `7d`).
2. `certificate:` and `ca:` always name a `certificates:` entry, never PEM text.
3. A reason is `--reason`; `--message` is a stored message.
4. An API operation id is `verb_noun`.
5. In API JSON, a number with a unit ends in `_seconds`, `_ms` or `_bytes`, and a time in `_at`.

| Where | Before 1.0 | From 1.0 |
|---|---|---|
| interface.yaml | `retry.initial_backoff_ms: 1000`, `retry.max_backoff_ms: 60000` | `retry.initial_backoff: 1s`, `retry.max_backoff: 60s` |
| interface.yaml, destinations | `mllp.timeout_ms`, `http.timeout_ms`, `ductus.timeout_ms` (a number of ms) | `timeout: 10s` |
| ductus.yaml | `alerts.certificates.warn_days: [30, 14, 7]` | `warn_before: [30d, 14d, 7d]` (also in `GET /certificates`) |
| resources.yaml `certificates:` | `cert_file`, `cert`, `key`, `ca` | `certificate_file`, `certificate_pem`, `key_pem`, `ca_pem` (`key_file`, `ca_file` unchanged) |
| resources.yaml `pgp:` | `key_file`, `key` | `private_key_file`, `private_key` |
| resources.yaml `ldap:` | `insecure: true` | `plaintext: true` |
| Command line | `deploy`, `release`, `reload`, `handover`: `-m, --message <REASON>` | `-m, --reason <REASON>` |
| Command line, environment | `--db-connections`, `DUCTUS_DB_CONNECTIONS` | `--database-connections`, `DUCTUS_DATABASE_CONNECTIONS` |
| Command line | `bench --seconds 2`, `bench interface --seconds 5` | `--for 2s` |
| Command line | `cert self-signed --days 365` | `--valid-for 365d` |
| Command line | `cert request --dns <NAME> --ip <IP>` | `--name <NAME>` (an IP address is recognised) |
| Command line | `gen --cert`, `sink --cert` | `--certificate` |
| Command line, environment | `DUCTUS_PROJECT` on `run`, `dev`, `replay`, `upgrade` | on every command with `--root` (an addition) |
| REST API | `GET /audit?from=&to=` | `?since=&until=` |
| REST API JSON | `oldest_waiting_s`, `waiting_s`, `catch_up_s`, `last_sent`, `last_received`, `last_refused` (an address) | `oldest_waiting_seconds`, `waiting_seconds`, `catch_up_seconds`, `last_sent_at`, `last_received_at`, `last_refused_address` |
| REST API | 42 operation ids (`list`, `message`, `unpause`, `whoami`, …) | `list_messages`, `get_message`, `resume_destination`, `get_session`, … (every path is the same; [the reference](reference/api/index.md) has each) |
| REST API | axum's own refusals (a body that isn't JSON, the wrong shape, too big, a method a path doesn't take) in plain text | JSON, `{"error": "..."}`, like every other answer |
| Audit log | `message.release` | `message.resend` (rows already written are renamed by the upgrade) |
| Metrics | `ductus_keys_empty_total` | `ductus_empty_keys_total` |
| SDK | `parse(raw)` (the same as `parseHl7`) | `parseHl7(raw)` |
| SDK | the HL7 v2.5 segments not defined before (114 of them: `QAK`, `RGS`, `SFT`, …) read every field as a `Field` | each field typed as the standard says: a primitive one reads as a string (`msg.QAK[4]`, not `msg.QAK[4].value`) |

**Why no transition period:** nothing ran 0.9 in production, and a name kept "for now" would have
stayed for the whole of 1.x.

### Time zone rules (1.0.2)

1.0.2 reads named zones (`timezone:` in ductus.yaml and on a schedule) from a newer copy of the
IANA database: 2026f, where earlier versions had 2025b. Every zone reads the same as before
except where the clocks themselves changed since 2025b. A site in one of these zones sees its
schedules, monitor hours and quiet hours move by an hour on 1.0.2, now on the right clock:

| Zone | What changed | Earlier versions, from that date |
|---|---|---|
| `America/Vancouver` (British Columbia) | Summer time kept from 1 November 2026 (UTC-7) | fell back to UTC-8 |
| `America/Edmonton`, `America/Yellowknife`, `America/Inuvik` | The same from 1 November 2026 (UTC-6) | fell back to UTC-7 |
| `America/Winnipeg`, `America/Rainy_River` (Manitoba) | The same from 1 November 2026 (UTC-5) | fell back to UTC-6 |
| `America/Havana` (Cuba) | Summer time kept until 7 November 2027 | fell back on 1 November 2026 |
| `Africa/Casablanca`, `Africa/El_Aaiun` (Morocco) | UTC+0 from 20 September 2026 | stayed at UTC+1 |
| `Europe/Chisinau` (Moldova) | Changes at 01:00 UTC, an hour later than 2025b had them, since 2022 | changed an hour early, twice a year |

The old names for these zones (`Canada/Pacific` and the rest) follow them. Nothing to do but
check that the times a partner expects still match. If you're in one of these zones and run
`timezone:` unset, your server's own zone files decide, as before.

### SQL Server Windows logins from Linux (1.0.4)

`auth: windows` from Linux always used NTLM in 0.9. From 1.0 it asks the domain for a Kerberos
ticket first, and uses NTLM when it can't have one, so an existing login keeps working with nothing
changed. Where the domain controllers can be found but a firewall drops TCP 88 to them, the first
connection after a start, and one every 5 minutes, takes up to 3 seconds longer: open the port.
`ductus doctor` says which of the two was used, and why
([nuance](nuances/sqlserver-windows-logins.md#from-linux-kerberos-needs-to-find-a-domain-controller-level-3)).

## On a server: the v0.6 demo

**What:** an upgrade and a downgrade of the Linux package, each while a sender sends, on the
server [Your first interface](first-interface.md#on-a-new-server-start-to-finish) set up (Ubuntu
24.04, MLLP over TLS with client certificates, Postgres on another machine). The commands and
outputs are from `scripts/demo-v06.sh`, which runs them under real systemd on every push.

**Why:** "receiving never stops" is a claim; this is what a sender saw while it happened, and
what the database looks like after going back.

The demo's two packages (`0.9.0~dev.1` and `~dev.2`) hold the same program, so they show the
mechanics of an upgrade, not a version's changes; a release's files are named `0.9.0`, `0.9.1`.

### Check first, from the new version's archive

The new version's [portable archive](install/archive.md), unpacked anywhere, checks the running
server with the service's settings, and replays the last day's traffic through the new version
beside the installed one:

<!-- scripts/demo-v06.sh -->
```text
$ cd /tmp
$ tar -xzf ductus-0.9.0-dev.2-linux-x64.tar.gz
$ sudo -u ductus ./ductus-0.9.0-dev.2/ductus upgrade --check --replay 1d --env-file /etc/ductus/ductus.env --root /var/lib/ductus/project
ductus upgrade --check: what version 0.9.0 would do here (nothing is changed)

The database
✓ migrations: nothing to apply

Engines on this database
✓ 18ef5a07a47ee590-166 on ductus1 (pid 358): version 0.9.0, environment prod, since 2026-12-08 18:16 UTC, runs 1 interface(s)

The project (/var/lib/ductus/project, environment prod)
✓ validate: valid
    ⚠ database: plain, no TLS: the server doesn't offer it (sslmode=prefer); whoever answers at its address is believed: add sslmode=verify-full to DUCTUS_DATABASE_URL (sslrootcert=/path/ca.pem for a private CA)
✓ test: 1 passed, 0 failed

Between versions
✓ required stops: 0.9 (a version before 0.9 upgrades to 0.9 first; from 0.9 on, to any later 1.x)
✓ deprecated settings: none used

The last 1d replayed through 0.9.0 (nothing is sent)
✓ replay against version 0.9.0 (installed): 100 message(s), 100 comparison(s), 100 identical, 0 different

ready to upgrade to 0.9.0 (checked in 0.4 s)
```

On the server, the replay found the installed version (`/usr/bin/ductus`) and ran it beside the
new one, so every output was compared whole: "100 identical", where the lab example
[above](#ductus-upgrade---check) could only compare decisions. (The database warning is the
demo's database server offering no TLS; a real one should.)

### The upgrade, under traffic

A sender keeps 4 connections open and sends 1,000 messages at 200 a second, over TLS with its
client certificate; 1.5 s in, the package is installed:

<!-- scripts/demo-v06.sh -->
```text
$ sudo apt install ./ductus_0.9.0~dev.2_amd64.deb
…
Unpacking ductus (0.9.0~dev.2) over (0.9.0~dev.1) ...
Setting up ductus (0.9.0~dev.2) ...
$ journalctl -u ductus -o cat --no-pager | grep "^handed over"
handed over to ductus 0.9.0 (pid 683): receiving never stopped, sending paused 39 ms
```

What the sender saw (`ductus gen`'s last line), and what the receiver got:

```text
retries 4, rejected 0, refused 0, dropped 4, longest wait 274 ms
unique 1000 | duplicates 0 | out of order 0 | patients 100
```

- **Refused 0**: no connection was turned away at any moment.
- **Dropped 4, retries 4**: each of the 4 open connections was closed once, by the old engine
  as it let go, with no message lost on it, and opened again at once on the new one. A sender's
  MLLP client does this by itself; to its operators it looks like nothing.
- **Longest wait 274 ms**: the slowest ACK, from first try to ACK, for a message that waited
  out the close, the reconnect and the TLS handshake.
- **Every message once and in order** at the receiver; sending paused 39 ms while the new
  engine took the interfaces.

Over six runs of the demo on a laptop (an upgrade and a downgrade each), the longest wait was
0.22–0.52 s and sending paused 14–180 ms; on CI's runner 143 ms (upgrade) and 157 ms
(downgrade), paused 14 and 18 ms. Refused was 0 and the receiver complete, with no duplicate and
nothing out of order, every time.
Without TLS, in the same kind of container, `demo-packages.sh` measured a reload at 75–81 ms
longest wait and a package upgrade at 0.30–0.45 s.

### Going back, under traffic

To see what an older version does on a database a newer one migrated, the demo first records one
migration the older program doesn't know (number 9999, with a table of its own), as if the newer
version had added it; both packages hold one program, so this stands in for a real one. Then the
same sender sends while the older package goes in:

<!-- scripts/demo-v06.sh -->
```text
$ sudo apt install -y --allow-downgrades ./ductus_0.9.0~dev.1_amd64.deb
…
The following packages will be DOWNGRADED:
  ductus
…
dpkg: warning: downgrading ductus from 0.9.0~dev.2 to 0.9.0~dev.1
…
Unpacking ductus (0.9.0~dev.1) over (0.9.0~dev.2) ...
Setting up ductus (0.9.0~dev.1) ...
$ journalctl -u ductus -o cat --no-pager | grep "^handed over" | tail -1
handed over to ductus 0.9.0 (pid 885): receiving never stopped, sending paused 25 ms
$ cd /var/lib/ductus/project
$ sudo -u ductus ductus upgrade --check --env-file /etc/ductus/ductus.env
ductus upgrade --check: what version 0.9.0 would do here (nothing is changed)

The database
✓ migrations: nothing to apply
✓ applied by a newer version than this one: 9999 (fine: migrations only add, so this version runs on them)
…
ready to upgrade to 0.9.0 (checked in 0.2 s)
```

```text
retries 4, rejected 0, refused 0, dropped 4, longest wait 216 ms
unique 1000 | duplicates 0 | out of order 0 | patients 100
```

A downgrade is a handover like an upgrade: refused 0, every message once and in order. The
newer version's migration and its table are still there, and the older engine runs beside them.
(`upgrade --check` with the installed program describes *this* version's view: nothing to apply,
and one migration it doesn't know.)

### On Windows: the same

`demo-windows.ps1` (every push, on CI's Windows runner) upgrades the MSI while a sender sends
over TLS with its client certificate: 4 connections, 200 messages a second for a minute, the
installer started 3 s in and done 4.9 s later. What the sender and the receiver saw:

```text
sent 12000 messages over 4 connection(s) in 60.0s (200/s), retries 4, rejected 0, refused 0, dropped 4, longest wait 263 ms
received 12200 | unique 12200 | duplicates 0 | out of order 0 | patients 300
```

(the receiver's count includes the 200 sent before). Nothing was refused, lost, sent twice or out
of order; the old engine closed each connection after its last ACK (dropped 4), as any handover
does, and the sender's next message went over a new one. The service's process is the same one before and after; the engine's is new. The demo
then breaks `ductus.env` and upgrades again, under traffic: the new engine can't start, `msiexec`
exits 1603, and the old one runs on with nothing refused. It also upgrades a real 0.9.0, the one
upgrade that stops the service; its sender:

```text
sent 8000 messages over 4 connection(s) in 40.0s (200/s), retries 16, rejected 0, refused 12, dropped 4, longest wait 4616 ms
```

Going back is the one thing Windows still does with a stop. It's uninstall then install: the demo upgrades to a build numbered as the
next minor version, tries the older MSI over it (refused, exit 1603: "A newer version of Ductus
is already installed. Uninstall it first to go back."), uninstalls, installs the older one, and
starts it on the same settings, project and database ([Windows installer](install/windows.md#upgrade)).

## After the upgrade: confirm

- `systemctl status ductus` shows "running N interfaces" (Windows: `Get-Service Ductus` is
  Running, and the Event Log has the start, ID 1000).
- The console's Overview says the version, and "took over from v…" after a handover; the audit log
  has an `engine.handover` entry ([audit actions](reference/audit.md)).
- `ductus status --token …` shows every interface ok within a minute; `ductus doctor` checks every
  connection from the server.
- If you kept the replay's report, file it with the change: it's the record of what the upgrade
  was expected to change.
