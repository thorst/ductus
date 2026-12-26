# The database's health

The engine keeps its messages in Postgres tables it designed for the job: partitioned by
retention tier and day, so old messages go by dropping a whole partition and nothing has to
delete rows one by one. That design leaves Postgres little to clean up, but not nothing. Every
hour the engine reads Postgres's statistics of **its own tables and indexes**, decides what they
call for, and (by default) does it itself. This page is what it looks at, what it runs, when, and
how to have a DBA run it instead.

**What the engine never does:** change the server's settings (memory, connections, autovacuum's
own settings: those are the DBA's, and [`ductus doctor`](../reference/doctor.md) reports them),
touch backups, touch a table or an index it didn't make, or drop an index of its own.

## What it looks at

Once an hour, right after the retention run drops expired partitions, the engine reads the
catalogs and the statistics views for its tables (`pg_class`, `pg_stat_user_tables`,
`pg_index`, `pg_stats`): nothing is scanned, and it takes well under a second on a database with
years of partitions. From that:

| Finding | Measured | What's done | When |
|---|---|---|---|
| `DOC015` autovacuum is behind | dead rows over twice the table's own autovacuum trigger, no vacuum within the hour, at least 10,000 | `VACUUM (ANALYZE)` of the table | any hour (it blocks no read or write) |
| `DOC016` statistics are stale | rows changed since the last analyze over twice the autoanalyze trigger, none within the hour, at least 10,000 | `ANALYZE` of the table | any hour |
| `DOC017` a partition is mostly empty space | a partition whose period is over, half or more of it free (estimated), at least 64 MB, not expiring within two days | `VACUUM (FULL, ANALYZE)` of the partition | in the window |
| `DOC018` an index of ours is invalid | marked invalid (an interrupted build) | `REINDEX INDEX CONCURRENTLY` | in the window |
| `DOC019` an interrupted rebuild left a copy | an index named `…_ccnew` or `…_ccold` | `DROP INDEX CONCURRENTLY` of the copy | any hour, when no index is being built |
| `DOC020` an index Ductus didn't make | on the engine's tables, not in its migrations | nothing: whoever made it decides | |
| `DOC021` maintenance has waited a day | a task above needed for a day and not done | the `database` alert | |
| `DOC022` autovacuum is off for a table | `autovacuum_enabled = off` on it, set by someone | nothing: whoever turned it off owns it | |
| `DOC023` an index of ours isn't on every partition yet | a partitioned index added by an upgrade (1.3.4's search indexes), with partitions made before it that have none | `CREATE INDEX CONCURRENTLY` on one partition, then `ALTER INDEX … ATTACH PARTITION`, for each such partition | in the window |

The codes and what to do for each are on [doctor's findings page](../reference/doctor.md#database-health).
The thresholds are fixed on purpose: twice autovacuum's own trigger means autovacuum is already
late, not merely about to run, so the engine only steps in where Postgres's own cleaner has fallen
behind (busy elsewhere, or held back by a long-open transaction).

**How "free" is estimated** (`DOC017`): the live rows Postgres has counted, times the columns'
average widths plus a row's 28 bytes of overhead, against the partition's size on disk now. Both
counts are current the moment a delete commits (within the ~10 seconds a session takes to report
them), so a partition emptied by a retention change shows as free at the next look, before any
vacuum. A partition never analyzed has no widths yet; then the dead rows' share of all its rows
stands in. After a crash or a statistics reset, Postgres's counters start from zero, and the engine
falls back to the planner's row estimate until a vacuum or analyze has counted the table again.

**The score** is 100, less 15 for each warning; notes (a compaction scheduled for the window,
autovacuum turned off by someone) don't count.

## Who runs it: `auto` or `report`

```yaml
# ductus.yaml
database:
  maintenance: auto        # the default; `report`: the engine runs nothing
  window: "01:00-05:00"    # the default, on `timezone`'s clock
```

- **`auto`** (the default): the engine runs what's found, one statement at a time, each followed
  by a pause as long as it took (busy at most half the time, as retention's changes are), and
  never while one of its destinations is behind: its deliveries come first. A run goes in up to
  three rounds, so the statistics a `VACUUM` refreshes can show a partition worth compacting in the
  same run. One engine at a time maintains a database (an advisory lock): the others sharing it
  skip their run. Each statement is logged and recorded in the audit log (`database.maintenance`,
  with its size before and after).
- **`report`**: nothing runs. The findings, with the statement for each, are on the Database page,
  in `GET /database` and in `ductus doctor`, for a DBA to run in their own window. Use it where a
  DBA team runs all maintenance on the server.

What **holds a table** waits for **`window`**: a compaction (`VACUUM FULL` rewrites the partition
and holds it throughout: seconds for a few hundred MB, minutes for gigabytes) and a rebuild of an
invalid index. Each waits at most 2 s for its lock and gives up rather than queue the engine's
own statements behind it; it's tried again the next hour. Pick your quietest hours.
([nuance](../nuances/store.md#the-engine-maintains-its-own-tables-and-compacts-a-partition-only-in-its-window-level-3))

## When it waits a day: the `database` alert

A task needed for a day and not done opens the **`database`** alert, one for the database whichever
engines share it. With `auto` it means the engine couldn't (the finding says why: its last error,
or that the window never came while it ran); with `report`, that nobody ran the statement. Route
it to whoever runs the database:

```yaml
# ductus.yaml, in part
alerts:
  rules:
    - { when: [database], severity: warning, to: [dba-team] }
```

([nuance](../nuances/store.md#maintenance-report-runs-nothing-work-waiting-a-day-alerts-level-3))

## After a shorter retention

Shortening an interface's retention ([retention](retention.md)) deletes its messages past the new
window from partitions no new row goes to. Postgres reuses that space only for new rows, so the
disk stays used until the partitions expire, up to seven weeks later. That's the case compaction
is for: the next hourly look after the change finds those partitions (`DOC017`) and compacts them
in the window. A partition expiring within two days is left to expire.

## Autovacuum's settings on the engine's partitions

Every new partition of `messages` and `deliveries` is made with
`autovacuum_vacuum_scale_factor = 0.05` and `autovacuum_analyze_scale_factor = 0.02` (since 1.3.2;
schema.md, `ductus_create_tier_partition`). Every delivery is updated at least once (pending,
then sent), so a day's partition ends up all old row versions; at the server's default 20%,
autovacuum waits for 2 million dead rows in a 10-million-row day before it cleans, at 5% for half
a million: smaller runs, more often, and the planner's numbers current within the hour. The
server's own autovacuum settings stay the DBA's.
([nuance](../nuances/store.md#partitions-made-before-132-keep-the-servers-autovacuum-settings-level-5))

## Indexes Ductus didn't make

**Adding indexes to the engine's tables, changing them or querying them directly is strongly
advised against** ([schema](../schema.md)): their indexes and statements are tuned together,
every index slows each insert into the busiest tables, and one we didn't plan for can conflict
with a later migration. Once the tables are changed, we can't vouch for the engine's speed. If you
need a search or a report the API doesn't give you, [open an
issue](https://github.com/thorst/ductus/issues). An index the engine finds on its tables that its
migrations didn't make is a warning (`DOC020`) with its size and whether it has been used; the
engine never drops it.
([nuance](../nuances/store.md#an-index-you-add-to-the-engines-tables-is-reported-never-dropped-level-3))

## Seeing it

- **The Database page** (Engine → Database): the score, the findings with their statements, what's
  waiting and since when, what the last run did, the largest tables (dead rows, estimated free
  space, last vacuum and analyze) and indexes (size, scans, valid, ours), and the slowest
  statements.
- **`GET /api/v1/database`**: the same, as JSON.
- **`ductus doctor`**: a `health` line under the engine database, and each finding after it.
- **Metrics**: `ductus_database_health_score` and `ductus_database_maintenance_waiting`.

The slowest statements need `pg_stat_statements`, which the DBA adds: it goes in
`shared_preload_libraries` (a restart) and `CREATE EXTENSION pg_stat_statements` in the engine's
database. Without it the page says so and the rest works the same.

## What it looks like

`scripts/demo-database.sh` gives a partition 100,000 messages a month old, then shortens their
interface's retention so the change deletes them all (200 messages of another interface stay in the
same partition). This is what it printed, first with `maintenance: report`, then with `auto` and the
window open:

```text
== 1. maintenance: report; dbh's retention shortened to 3w, which deletes its history
   confirmed: dbh                          3w  changing from 7w
   log: retention change done interface=dbh retention=21 moved=0 deleted=100000 kept_in_old_tier=0
   $ curl /api/v1/database (in part)
     score 100, maintenance report, window 03:00-06:00
     DOC017 note: messages_t49_20261123: about 100% of its 119 MB is free (119 MB), its period is over, it expires 2027-01-18
       to fix it: VACUUM (FULL, ANALYZE) "messages_t49_20261123"
   nothing run: messages_t49_20261123 is 118 MB
== 2. maintenance: auto, the window open now (03:00-06:00 UTC): the next look runs it
   log: database maintenance: VACUUM (FULL, ANALYZE) "messages_t49_20261123" action="compact" target=messages_t49_20261123 took_ms=92 bytes_before=124600320 bytes_after=294912 why=about 100% of its 119 MB is free (119 MB), its period is over, it expires 2027-01-18
   $ ductus audit --action database.maintenance (the engine's record)
     compact|messages_t49_20261123|92 ms|124600320|294912
   messages_t49_20261123: 118 MB before, 0 MB after
   metrics: ductus_database_health_score 100
   metrics: ductus_database_maintenance_waiting 0
   $ ductus doctor (the engine database's health line)
       health   100 of 100: 103 tables and partitions, 105 indexes, 0.1 GB, nothing needs doing
PASS
```

The compaction is a note, not a warning, so the score stays 100: it's planned for the window and
nothing is late. 92 ms is the time for a partition holding 200 live rows; a compaction copies the
live rows and rebuilds the indexes, so its time grows with what's kept, not with what was deleted
(a partition half full of live messages takes about as long as copying them would). The partition
went from 119 MB to 288 KB.
