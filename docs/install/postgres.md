# PostgreSQL

Ductus keeps everything in PostgreSQL: every message as received, each destination's delivery
and its status, the queue, the audit log, accounts, alerts. There is no other store and no
message broker. This page is what to ask your DBA for, and why; it's written so you can hand it
to them.

**What the engine does in its database, by itself:** creates its tables at its first start, and
applies a new version's changes at that version's first start (they only ever add: the version
before keeps working on them); makes each day's partitions ahead of time, hourly; drops whole
partitions once their messages are past retention (no row-by-row deletes, so no bloat from them);
holds one session for the whole time it runs, with an advisory lock that says which engine owns
which interfaces. It needs no superuser, no extension, and no cron job or scheduled task.

**What it doesn't do:** back the database up, replicate it, or tune it. Those are the DBA's, as
for any database that matters ([backups](#backups-are-the-dbas)).

## Version

**PostgreSQL 18 is what Ductus is tested on**, on every push, and what `ductus dev` runs. Any
version from **14** on should work: the oldest feature the engine relies on is
`DETACH PARTITION … CONCURRENTLY` (new in 14), which lets it drop old messages without blocking
anyone. 14–17 aren't tested yet. For a new install, use 18.

**Each major version is supported for five years** by the PostgreSQL project, then gets no more
fixes, security fixes included: 14 ended on 2026-11-12, 15 ends on 2027-11-11, 16 on 2028-11-09,
17 on 2029-11-08, 18 on 2030-11-14 (postgresql.org/support/versioning). `ductus doctor` prints
the database's version with its date, adds a note within a year of it and warns after it
([nuance](../nuances/doctor.md#doctor-knows-when-your-postgres-stops-getting-fixes-from-dates-it-carries-level-2)).
A major upgrade (`pg_upgrade`, or a dump and restore onto a new server) needs nothing changed in
the engine: stop it for the window, start it after. Minor releases (18.5 to 18.6) are a restart
of Postgres; take them as they come.

Managed services work the same: Azure Database for PostgreSQL (flexible server), Amazon RDS and
Aurora PostgreSQL, Google Cloud SQL. They require TLS: see [TLS](#tls-to-the-database).

## The login and its database

Give Ductus **a database of its own, owned by its login**:

```sql
CREATE ROLE ductus LOGIN PASSWORD '…';
CREATE DATABASE ductus OWNER ductus;
```

(Or, on the database server, `sudo -u postgres createuser --pwprompt ductus` and
`sudo -u postgres createdb --owner ductus ductus`.)

- **Why the owner:** the engine creates and changes its own tables, functions and partitions: at
  each new version's first start, and every hour for partitions. Owning the database (and so its
  `public` schema) is the one grant that covers all of it, now and in later versions.
- **Why its own database:** its tables are named for it (`messages`, `deliveries`, `users`…) and
  live in `public`; sharing a database with an application invites a clash. Several *engines*
  share one database without trouble: each runs its own interfaces, and an engine started with
  interfaces another runs is refused
  ([nuance](../nuances/engines.md#an-interface-runs-on-one-engine-at-a-time-a-second-one-is-refused-level-2)).
- **No superuser**, no `CREATEDB`, no `CREATEROLE`, no extensions.
- **A read-only login** for checks and audits: `ductus upgrade --check` and `ductus replay` only
  read, so give them one that can't write (Postgres 14+):

  ```sql
  CREATE ROLE ductus_check LOGIN PASSWORD '…';
  GRANT pg_read_all_data TO ductus_check;
  ```

Then the engine's URL, in `DUCTUS_DATABASE_URL`:

```text
postgres://ductus:PASSWORD@db1.hospital.org:5432/ductus?sslmode=verify-full
```

A password with `@`, `:`, `/`, `?` or `#` in it must be percent-encoded in the URL (`@` is `%40`).
The URL means what it means to `psql` and every libpq tool, so a URL that works there works here.

**Postgres on the engine's own server** can skip the password and TLS: connect over its Unix
socket, `postgres:///ductus?host=/var/run/postgresql`, and Postgres's `peer` login maps the
`ductus` service user to the `ductus` role (`local ductus ductus peer` in `pg_hba.conf`, often
there already as `local all all peer`). It's also the fastest connection.

## Connections

The engine opens up to **32 connections** to its database (`DUCTUS_DATABASE_CONNECTIONS`), as it needs
them, **plus one** it holds for its lock. Budget for:

- each engine on the database: 33;
- **twice that for a few seconds during a Linux upgrade or deploy**: the new engine starts beside
  the running one, with its own pool, before the old one leaves
  ([handover](../nuances/upgrades.md#systemctl-reload-hands-over-receiving-never-stops-sending-pauses-briefly-level-2));
- a few more for the command line (`ductus status`, `doctor`, `user`) and the DBA's own tools.

The pool is for the engine's own database only. The databases interfaces query (`db()`, in
resources.yaml) have pools of their own, set per entry
([`max_connections`](../reference/config/resources.md#databases)).

**PgBouncer and other poolers:** session mode only. In transaction mode the engine's lock is
lost at once, since each transaction lands on another server connection
([nuance](../nuances/engines.md#pgbouncer-in-transaction-mode-cant-hold-the-engines-lock-level-3)). The
engine pools its own connections, so a pooler in front of it saves little.

## TLS to the database

Without `sslmode` in the URL, the connection is libpq's `prefer`: TLS when the server offers it,
and **the server's certificate is never checked**. That stops someone listening, not someone
answering in the database's place. For a database on another machine, ask for its certificate
to be checked
([nuance](../nuances/tls-postgres.md#without-sslmode-the-database-connection-is-tls-when-offered-and-nobody-is-checked-level-3)):

| `sslmode` | TLS | Checked | Use for |
|---|---|---|---|
| `disable` | no | | A database on this machine over TCP, when nothing else is possible (prefer the Unix socket). |
| `prefer` (the default) | if offered | nothing | Nothing you'd choose: it's the default only so a URL that works in `psql` works here. |
| `require` | yes | nothing | A network you trust, against listening only. |
| `verify-ca` | yes | a trusted CA issued it | Rarely: the name isn't checked. |
| `verify-full` | yes | a trusted CA issued it, **for this host name** | **Every database on another machine.** |

The CA is trusted when the engine's server trusts it (Linux: `update-ca-certificates`; Windows:
the machine's store), or when the URL names it: `&sslrootcert=/etc/ductus/tls/db-ca.pem`
([nuance](../nuances/tls-postgres.md#a-ca-installed-on-this-server-counts-level-2)). The engine's start log,
`ductus validate`, `ductus doctor` and the web UI's Connections page all say how the connection
is protected ("TLS 1.3, verified (sslmode=verify-full)"), and warn when a database on another
machine isn't verified. A verified database's certificate is also watched: its expiry alerts at
30, 14 and 7 days like every other certificate the engine uses.

**Managed Postgres** ([nuance](../nuances/tls-postgres.md#cloud-postgres-requires-tls-level-1)):

- **Azure**: `sslmode=verify-full`. Its certificates chain to public roots servers already
  trust.
- **Amazon RDS / Aurora**: `sslmode=verify-full&sslrootcert=/etc/ductus/tls/rds-global-bundle.pem`,
  with Amazon's RDS CA bundle downloaded from AWS: its CAs aren't in the system's store.
- **Google Cloud SQL**: `sslmode=verify-full&sslrootcert=…` with the instance's server CA,
  downloaded from the console. Connect by a name its certificate has.

Always connect by the endpoint's DNS name, the one on its certificate, not its address.

**A client certificate** instead of (or beside) a password, where the DBA logs the engine in by
certificate (`cert` in `pg_hba.conf`): `&sslcert=/etc/ductus/tls/db-client.pem&sslkey=/etc/ductus/tls/db-client.key`.
A renewed pair is used by the next new connection
([nuance](../nuances/tls-postgres.md#a-client-certificate-renews-at-the-next-connection-level-3)).

A verified connection's certificate (`verify-full`, `verify-ca`) is watched like any other:
alerts at 30, 14 and 7 days ([nuance](../nuances/tls-postgres.md#the-databases-certificate-is-watched-when-the-engine-checks-it-level-3)). Opening a
connection over TLS costs about 5 ms more than plain, which pools hide
([measured](../nuances/tls-postgres.md#opening-a-database-connection-over-tls-costs-5-ms-more-level-4)).

## Sizing

**The disk decides the speed.** Every message acknowledged with `durability: strict` (the
default) waits for one durable commit, so a sender that sends one message at a time can't go
faster than the database's disk can flush: about 400 a second at 2.4 ms a flush. Commits from
many senders at once are grouped, so the engine as a whole goes much faster. `ductus doctor`
measures the commit time from the engine's server and says what it means
([nuance](../nuances/doctor.md#the-commit-time-is-the-stores-disk-and-the-ceiling-per-strict-sender-level-4)).
Put Postgres's write-ahead log on the fastest disk you have (NVMe, or a cloud disk with low write
latency). For scale: a million HL7 messages a day averages 12 a second.

**Measure it rather than guess:** `ductus bench`, run on the engine's server against this
database, says what senders get on 1 and 16 connections, fan-out, files, respond mode and memory
per interface, each with what it means; it works in a schema of its own and drops it, so the
production database is safe to bench before the engine starts
([measuring this machine](../operate/bench.md)). `ductus doctor` reads the database's settings and
warns about the ones that can lose messages or stop a handover
([doctor findings](../reference/doctor.md)).

**Space** is roughly messages a day × their average size × the days kept, plus a row per
destination per message and the indexes: the formula, with what `save_output` and held messages
add and an example, is on [sizing a server](../operate/sizing.md#space), with worked examples for
a feed, an API, a batch and a fan-out. **The shape** (one server, a database server of its own, a
standby, a second site) and what each costs every ACK: [reference architectures](../operate/reference-architectures.md).

**Long queries** against the message tables (a report run on the store) can make the engine's
hourly partition work wait; keep them short, or run them on a replica
([nuance](../nuances/store.md#a-query-that-holds-the-message-tables-for-days-can-pause-intake-level-4)).

## Tuning

**What moves the engine's numbers is the disk and the distance, not `postgresql.conf`.** Each
setting below was measured on its own against Postgres's defaults with `ductus bench` (0.8.5, one
workstation with an SSD, Postgres 18 beside the engine, three passes each, the defaults measured
first and last so their own spread is the yardstick;
[recorded](../architecture.md#performance-notes-measured-wsl-25-ms-fsync-disk)). "No change" means
within that spread, which was up to a quarter on 16 connections
([nuance](../nuances/store.md#postgress-tuning-settings-barely-move-what-the-engine-gets-the-disk-and-the-distance-do-level-3)).

| Setting | Measured | Advice |
|---|---|---|
| `synchronous_commit = off` | one strict connection 641 → 2,240 messages a second, 16 connections 4,891 → 9,209 | **Leave `on`.** Off, no ACK means "on disk" for any interface ([nuance](../nuances/store.md#turning-synchronous_commit-off-on-the-server-makes-every-interface-relaxed-level-4)); give [`durability: relaxed`](../configure/delivery.md#when-senders-get-their-ack-durability) to the interfaces that can afford it instead (it got as much on 16 connections) |
| `commit_delay = 1000` (`commit_siblings = 5`) | no more stored; ACKs on 16 connections 1.5× slower | Leave it at 0 |
| `wal_compression = lz4` | no change | Optional: it shrinks the full-page images written after a checkpoint, little of the engine's log |
| `shared_buffers` 4 GB (a quarter of RAM) | no change at the bench's scale | On a database server of its own, about a quarter of its RAM, as usual (DOC004): it serves searches and history across weeks of messages, not ACKs |
| `max_wal_size` 8 GB | no change (one checkpoint a run fewer) | Optional; raise it if Postgres's log says checkpoints come too often |
| `random_page_cost = 1.1`, `effective_cache_size` | no change | Set them for SSD and the server's RAM, as usual (DOC005, DOC008): they guide the planner's choice for searches |
| `autovacuum = off` | no change in two minutes; 243,656 dead rows left in the deliveries tables, none cleaned | **Leave it on** (DOC010). Its defaults are fine: it ran twice on the deliveries tables and twice on the messages tables in each two-minute run |
| `fillfactor` on `deliveries` | none of ~242,000 status updates could be HOT, with or without it | Leave the default: the status is in the queue indexes' predicates, so a status change always writes a new index entry (a delivered row leaves the queue index; that keeps it small) |

`ductus doctor` reads these settings and says which are risks (warnings) and which are left at
Postgres's defaults (notes): [the database's settings](../operate/bench.md#the-databases-settings-ductus-doctor).
To try a change on your own database, bench before and after it and compare the two runs
([`ductus bench compare`](../operate/bench.md#comparing-runs-ductus-bench-compare)).

## Disk layout

- **The write-ahead log is what every strict ACK waits for.** Each commit flushes it, so its
  disk's write latency is the commit time `ductus bench` and `ductus doctor` report. Put it on the
  lowest-latency storage the server has: NVMe or SSD; on hardware RAID, a controller with a
  battery-backed write cache; in a cloud, the storage tier with the lowest write latency (it is
  often priced by IOPS: bench two tiers and compare). A commit over 10 ms makes doctor warn.
- **A disk of its own for the log** (`initdb --waldir`, or a symlink for `pg_wal`) keeps the
  tables' writes and reads from waiting in the same queue as the flushes. On one machine's SSD the
  bench didn't need it (the commit time was the flush itself); measure it with `ductus bench`
  where the data disk is busy or slow.
- **The tables** (messages, deliveries) are written once and updated once or twice per delivery,
  then dropped whole partitions at a time: their disk needs capacity for the retention window
  ([space](../operate/sizing.md#space)) more than speed, unless people search weeks of messages
  often.
- **Postgres on Windows**: its default `wal_sync_method = open_datasync` doesn't flush the drive's
  own write cache, so a commit can return before it's on the disk. Unless the drives protect their
  cache against power loss, set `wal_sync_method = fsync` (doctor warns, DOC011;
  [nuance](../nuances/doctor.md#a-postgres-on-windows-can-acknowledge-commits-its-drive-hasnt-stored-level-4)).
- **Not on a network filesystem** (NFS, SMB) for either: Postgres's documentation advises against
  it, and a flush there takes as long as the network does.

## Backups are the DBA's

Back the database up as you back up any database that holds records you must not lose: with
continuous WAL archiving and base backups (pgBackRest, Barman, or the managed service's own
point-in-time restore). The engine doesn't take backups and needs nothing from them; nothing in
it is scheduled outside the database.

What a backup means for messages:

- **A restore to an earlier point loses what was acknowledged after it.** Senders were told those
  messages arrived, so they won't send them again: get them resent from the source systems for
  the gap. The same holds for a failover to a replica that was behind (asynchronous replication):
  if no message may be lost, the DBA's answer is synchronous replication to the standby.
- **The engine reconnects by itself** after a restart or failover of the database. While it's
  cut off, nothing can be stored, so nothing is acknowledged and senders try again; when it
  can't hold its lock, it pauses sending until it can
  ([nuance](../nuances/engines.md#losing-the-database-connection-pauses-sending-not-receiving-level-3)).
  Right after the database is back, a busy engine can fail a statement or two on connections it
  used a moment before (a message not acknowledged, resent by its sender)
  ([nuance](../nuances/store.md#a-database-connection-that-broke-in-the-last-second-fails-one-statement-level-4)).
- **Messages are kept 1, 3 or 7 weeks** by design, not forever: longer history belongs in the
  source systems or an archive, not in backups of this database.
- **A new database without the messages** (another cloud, a database split out of a shared one)
  isn't a restore: `ductus export` and `ductus import` carry the people, tokens, pauses, progress
  and audit log across ([Moving an engine](../operate/moving.md)).
