# Editions and license files

Ductus comes as two builds of the same engine:

- **The community edition**, built from this repository (Apache-2.0). It's complete: every
  connector, the store, the console, high availability with lanes, link failover, everything in
  these docs that isn't marked paid. It has no paid features, so it takes no license file and
  never asks for one.
- **The official build**: every release's files from 1.2 (the packages, the installer, the
  archives and the image `ghcr.io/thorst/ductus`: [which edition the files
  are](../install/download.md#which-edition-the-files-are)). The same engine with the
  paid features for large, multi-site organizations added ([LICENSING.md](https://github.com/thorst/ductus/blob/main/LICENSING.md)
  lists them). Those features read a **license file**: who it's for, until when, how many
  production engines, which features (today `failover`: [a standby that takes over by
  itself](high-availability.md#a-standby-that-takes-over-by-itself-official-build)).

Which build is running is the first line of `ductus license`, and the top of the console's
**License** page.

**Why a file:** it works offline. The engine checks the file's signature itself, with a key
built into the official build; nothing calls home, so an engine on a hospital network with no
way out runs licensed the same as any other.

**When you don't need this page:** on the community edition there's nothing to do.

## What a license changes, and what it never does

- **Nothing stops messages.** A license that ends, a file that isn't accepted or no file at all
  never pauses an interface, drops a message or refuses a start. What's configured keeps
  running.
- **What a lapsed license locks** is changing a paid feature's settings: until a renewed file is
  installed, those settings stay as they are. A deploy that doesn't touch them goes through.
- **Thirty days before the end**, every console page shows a banner naming the date, and
  `ductus license` says so, so the renewal is installed before anyone notices a lock.
- **The community edition ignores license files.** A file installed in a shared database by the
  official build is kept, but a community engine on that database neither reads it nor shows a
  banner.

## Looking at it

```text
$ ductus license
edition: community
license: none needed (the community edition has no paid features; the official build from getductus.com runs the same engine and takes license files)
```

On the official build, with a file installed:

```text
$ ductus license
edition: enterprise
license: lic_2027_0042 for Mercy Health, valid until 2027-12-31 (380 days)
features: failover
production engines: 2
installed: 2026-12-16 21:04 by todd
```

`ductus license show --json` prints the same as JSON (what `GET /api/v1/license` answers):
`edition`, `takes_licenses`, `state` (`none`, `valid`, `ending`, `lapsed` or `refused`),
`license` (the file's contents), `days_left`, `refused` (why a file isn't accepted),
`installed_at`, `installed_by` and `banner`. A monitoring check that wants a warning before the
end can read `state` and `days_left`.

The command reads the database (`--database-url` or `DUCTUS_DATABASE_URL`), like
`ductus users`: run it on the server, or anywhere with the database's address.

The console's **License** page (any signed-in person) shows the same; the banner above every
page says when someone should act.

## Production engines against the license (official build)

The license says how many production engines it covers. The official build's console has a
**Production engines** page (under **Engine**, any signed-in person) that lists the engines
running in production on this database and the number the license allows, refreshed every 30
seconds. `GET /api/v1/license/usage` answers the same, for a monitoring check: `counted` (each
engine: `host`, `pid`, `version`, `started_at`, `cluster`), `standbys`, `licensed` (none without
an accepted license) and `over`.

- **What counts:** each engine alive in the environment `prod` (`ductus run --env prod`), and in a
  cluster each member. Other environments never count: test and staging engines need no license.
- **A standby waiting to take over doesn't count.** It runs nothing until the engine it watches
  ends, so the count stays the same through a failover.
- **More than the license allows stops nothing.** The page says so in red, with what to do:
  stop an engine you don't need, or ask for a license that covers them and install it. The count
  goes over briefly during a handover (`systemctl reload`, an upgrade), while the new engine gets
  ready beside the old one; that's expected and ends with the handover.
- The community edition has neither the page nor the operation: it counts nothing.

## Installing a license file

The file comes from getductus.com when you buy or renew. Install it on any engine of the
database (every engine sharing it reads the same file):

```text
$ ductus license install mercy-2027.ductus-license
edition: enterprise
license: lic_2027_0042 for Mercy Health, valid until 2027-12-31 (380 days)
...
```

Or on the **License** page: **License file**, then **Install a license file** (admins). Either
way it's in the audit log as `license.install`, with the license's id as the subject and what
it grants in the detail.

- **The newest file installed is the one in force.** A renewal replaces the old file by being
  installed; earlier ones stay in the database, so the audit log can always show what was in
  force when.
- **A file is refused, and nothing changes, when** its signature doesn't check (a damaged or
  edited file), it's for a newer format than this build reads, or it has already ended. The
  refusal says which. On the community edition every file is refused: there's nothing for it to
  unlock.
- **No restart:** engines read the license from the database each time they need it, so it's in
  force at once on every engine sharing it. Other people's open consoles show it within the hour
  (they check hourly), or when they reload the page.

## Moving to the official build, and back

The official build reads the same database, the same project and the same `ductus.yaml`: switch
the binary like an upgrade ([upgrade](../upgrade.md)), then install the file. From 1.2 a release's
own files are the official build, so upgrading with them is the switch; nothing else changes until
a file is installed. Going back to the community edition (built from the tag's source) is the
same in reverse, before any paid feature is configured.
