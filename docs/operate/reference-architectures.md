# Reference architectures

Five shapes to run Ductus in, from one server to two sites, each with what it buys, what it costs
and what it doesn't buy, and the numbers measured for it. Pick the smallest one that covers what
you can't afford to lose, then size it with [`ductus bench`](bench.md) on your own machines
([sizing](sizing.md)).

**Why this page:** the question after "does it work?" is "what do we run it on?", and the answer
depends on what kind of work it is (a feed, an API, a nightly batch) and on what an outage costs.
The shapes here are the ones the engine's design supports today; each is measured, so the
trade-offs are numbers rather than opinions.

**When not:** it doesn't replace your own measurement. Every number below was taken on one
workstation (8 cores, an SSD, Postgres 18 on the same machine, networks simulated), as recorded in
the [performance notes](../architecture.md#performance-notes-measured-wsl-25-ms-fsync-disk): read
them as how the shapes compare, and bench your servers for what they do.

## What decides the shape

Two things the engine does decide most of it:

- **A strict message's ACK waits for one commit in the database**: the database's disk flush plus
  one round trip of the network to it. That's all a queued feed's sender waits for, so **the
  database's disk and its distance from the engine** set what one sender connection gets. Many
  connections share their flushes, so the engine as a whole goes much further
  ([nuance](../nuances/store.md#each-strict-ack-waits-for-one-round-trip-to-the-database-and-its-flush-level-3)).
- **Everything the engine knows is in the database**, and an interface runs on one engine at a time
  ([high availability](high-availability.md)): the database is the single point to protect, and an
  engine server is replaceable by a standby that someone starts.

So the shapes differ in where the database is, whether it has a standby, and whether a second
engine server waits beside the first.

| Your work is mostly | What limits it | Shapes that fit | Watch for |
|---|---|---|---|
| **Queued feeds**: MLLP, files, HTTP `accept` mode (strict) | the database's commit time and distance | Basic or Split; Redundant when the feed can't stop | a synchronous standby or a distant database adds to every ACK |
| **Respond-mode APIs**: HTTP `respond` mode | your code's lookups; nothing is stored | any; for more capacity, more engines behind a load balancer | lookups (`db()`, `api()`) near their systems |
| **Scheduled and batch**: a nightly file, a `schedule:` | rows a second into the store, then the receivers | Basic or Split | the batch window: rows ÷ the bench's rows a second |
| **Fan-out**: one feed to many receivers | delivery rows written before each ACK | Split, with the database on fast storage | ingest falls as destinations grow: split with routes |

## 1. Basic: one server

```text
   senders ──MLLP/HTTP/files──▶ ┌───────────────────────────────┐ ──▶ receivers
                                │ server                        │
                                │   ductus  ──socket──  Postgres│
                                └───────────────────────────────┘
```

The engine and Postgres on one machine, Postgres reached over its Unix socket or `localhost`.

- **Buys:** the shortest path to the database, so the most a sender connection gets from a given
  disk: measured 619 strict messages a second on one connection, 5,272 on 16, 9,397 relaxed on 16
  (0.07 ms to the database, ~0.8 ms commits). One machine to patch, back up and watch. Restarts and
  upgrades on Linux refuse no connection ([what protects what](high-availability.md#what-protects-what)).
- **Costs:** one server. The engine and Postgres share its CPUs, memory and disk: size it for both
  (Postgres's memory is its own `shared_buffers` and the operating system's cache).
- **Doesn't buy:** surviving the server. If it dies, nothing runs until it's back or rebuilt, and
  what's on its disk is what the backups have.
- **For:** a first install, a department's feeds, a test or staging environment, any site where a
  restore from backup within hours is acceptable.

## 2. Split: an engine server and a database server

```text
   senders ──▶ ┌──────────────┐   network    ┌─────────────────┐
               │ engine server│ ──────────▶ │ database server │
   receivers ◀─│   ductus     │  round trip  │   Postgres      │
               └──────────────┘              └─────────────────┘
               (more engine servers, each running other interfaces, may share it)
```

The database on a server of its own, run by a DBA, and one or more engine servers using it, each
with its own interfaces ([several engines on one database](high-availability.md#one-engine-per-interface)).

- **Buys:** the database on hardware chosen for it (fast storage for its write-ahead log, memory for
  its cache), managed, backed up and replicated as your other databases are; engine servers that
  can be added for more interfaces (feeds on one, APIs on another).
- **Costs:** the network's round trip on every strict ACK. Measured with the database 1.2 ms away:
  391 strict messages a second on one connection (from 619 beside it), 4,080 on 16, 7,853 relaxed;
  5.4 ms away: 148, 2,213 and 2,800. A data centre's own network is usually 0.1–0.5 ms, which costs
  far less than these.
- **Doesn't buy:** surviving the loss of either server: add a standby (Redundant) for that.
- **For:** most production sites with a DBA, and any site running several engine servers.
  Keep the database on the engine servers' network segment: `ductus bench` says when the round
  trip is over 1 ms.

## 3. Cloud: engines on VMs or containers, a managed Postgres

```text
   ┌─────────────── region ───────────────┐
   │  VM or container       managed       │
   │  ┌────────┐   TLS     ┌───────────┐  │
   │  │ ductus │ ───────▶ │ Postgres  │  │   (Azure Database for PostgreSQL,
   │  └────────┘           │ (+standby)│  │    Amazon RDS / Aurora, Cloud SQL)
   │                       └───────────┘  │
   └──────────────────────────────────────┘
```

The Split shape where the database is a cloud service, in the same region (and zone, where the
service allows) as the engines.

- **Buys:** backups, patching and a standby that fails over by itself, as a service; no database
  server to run.
- **Costs:** TLS on every connection (required by these services: about 8% of what 16 strict
  connections get, measured in [TLS to Postgres](../install/postgres.md#tls-to-the-database)); the
  service's own disk, whose commit time is often longer than a local SSD's; and the round trip to
  it. All three show in one `ductus bench` run from the engine's VM: bench before choosing an
  instance size or a storage tier, and compare two with `ductus bench compare`.
- **Doesn't buy:** a faster commit than the service's storage gives. A managed service with a
  synchronous standby across zones adds that standby's round trip to every commit too (shape 4's
  cost, measured below).
- **For:** sites already in a cloud, and those without someone to run Postgres.

## 4. Redundant: a standby engine server and a standby database

```text
                       ┌──────────────────┐        ┌─────────────────┐
   senders ──▶ VIP ──▶ │ engine server A  │ ─────▶ │ Postgres primary│
               or DNS  │   ductus (runs)  │        └────────┬────────┘
                  ┊    └──────────────────┘                 │ streaming replication
                  ┊    ┌──────────────────┐        ┌────────▼────────┐
                  └┈┈▶ │ engine server B  │ ┈┈┈┈┈▶ │ Postgres standby│
                       │   ductus (stopped)│        └─────────────────┘
                       └──────────────────┘
```

Split, with a second engine server installed and configured the same, its service stopped, and a
standby database the DBA can promote. Senders reach the engine through a name or address that
moves ([a standby started by hand](high-availability.md#a-standby-server-started-by-hand-community-edition);
with the official build, `ductus run --standby` on both servers makes the switch by itself:
[a standby that takes over by itself](high-availability.md#a-standby-that-takes-over-by-itself-official-build)).

- **Buys:** a dead engine server is replaced by starting the other one: it claims the interfaces at
  once if the first engine's process ended, within about 25 s if its host vanished, and sends what
  was waiting. A database failover is the DBA's promotion: measured on one machine, the engine
  stored its first message on the promoted standby 0.06 s after the promotion, with a sender's
  longest wait 0.22 s and nothing it had been acknowledged missing (a strict sender at 100
  messages a second, the primary stopped at once).
- **Costs:** a second engine server (idle until needed) and a second database server. **What the
  standby costs every ACK depends on how it's replicated:**
  - asynchronous (Postgres's default): nothing measurable; but a failover can lose what the
    primary acknowledged in its last moments before it died and hadn't yet sent to the standby
    (none in the test above, where the standby was on the same machine; a distant one lags more).
  - synchronous (`synchronous_standby_names`, `synchronous_commit = on`): every strict commit also
    waits for the standby's disk. Measured with the standby on the same machine: strict ingest ×0.65
    on one connection and ×0.56 on 16, the ACK 1.1 ms longer; `remote_write` (the standby has it,
    not yet on its disk) ×0.91; `remote_apply` ×0.59. Relaxed interfaces don't wait for it.
    Over a network, add its round trip to each commit: 5 ms away, one strict connection got 120 a
    second (338 with it beside the primary), 20 ms away 42
    ([nuance](../nuances/store.md#a-synchronous-standby-adds-its-flush-and-round-trip-to-every-strict-ack-level-4)).
- **Doesn't buy:** a failover with nobody acting. Starting engine server B and promoting the
  standby are a person's (or your cluster manager's) decision; an engine that takes over by itself
  is planned with clustering (v1.2). Both servers in one building share its power and network.
- **For:** feeds that can't wait for a rebuild: ADT, orders and results, anything a clinic waits
  on. Choose synchronous replication when no acknowledged message may ever be lost, and size for
  its cost; asynchronous when the source systems can resend the last moments.

## 5. Two sites: a disaster-recovery site

```text
   site A (primary)                              site B (disaster recovery)
   ┌──────────────────────────────┐   WAN     ┌──────────────────────────────┐
   │ ductus (runs) ─▶ Postgres    │ ───────▶ │ Postgres replica (async)     │
   │ (+ shape 4 inside, if needed)│ replication│ ductus (installed, stopped) │
   └──────────────────────────────┘           └──────────────────────────────┘
          senders reach whichever site's engine runs, by a name that moves
```

Shape 2 or 4 at the main site, and at a second site a database replica fed over the WAN and an
engine server ready to start.

- **Buys:** surviving the loss of the whole site: promote site B's replica, start its engine,
  move the senders' name. Everything the replica had is sent from there, in order.
- **Costs:** a second site's servers, and the replication's bandwidth: measured, the store wrote
  about 1.2 KB of write-ahead log per message over a `ductus bench` run (its synthetic ADT, about
  1.4 deliveries a message: the message, its deliveries and their updates), so a million such
  messages a day is roughly 1.2 GB a day to ship. Larger messages and more destinations write
  more: Postgres's `pg_stat_wal` says what yours write.
- **Doesn't buy:** zero loss for free. Replication across a WAN is asynchronous in practice: a
  synchronous standby 20 ms away cut one strict connection from 338 to 42 messages a second and 16
  connections from 2,455 to 655. With asynchronous replication, what site A acknowledged in its last
  moments before it was lost isn't at site B: get it resent from the sources for that gap
  ([backups](../install/postgres.md#backups-are-the-dbas)). Keep a synchronous standby, if any,
  inside site A (shape 4).
- **For:** organisations required to run from a second site after a disaster, with a recovery
  point measured in seconds and a recovery time measured in minutes.

## Respond-mode APIs, in any shape

An HTTP source in `respond` mode stores nothing and has no queue, so it isn't claimed by one engine:
**several engines can answer it behind a load balancer**, in any of the shapes above. Its capacity
is the engines' and your code's, not the database's: measured 4,000 calls a second on one
kept-alive connection and about 30,000 on 16, what the engine adds being 0.2–0.5 ms a call; a
database 5 ms away changed neither, since nothing is stored. What your code looks up (`db()`,
`api()`) is usually the time: keep those systems close, and measure the code with
[`ductus bench interface`](../write/load-testing.md).
