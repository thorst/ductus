# Measuring this machine: ductus bench

`ductus bench` measures what this machine and its database do with the real engine: how many
messages a second senders get ACKed, strict and relaxed, on one connection and on many; how fast
one message goes to 1, 5 and 25 destinations; a file's rows; respond-mode HTTP calls; a realistic
transform per CPU thread; and the memory of 100 and 1,000 idle interfaces. Each number comes with
what it means for sizing, in the same output. It's one command in the binary you already have,
with no scripts, no `psql` and nothing sent anywhere but this machine and its database.

**Why:** "how big a server?" and "is the new database server faster?" get answered with this
machine's own numbers instead of a vendor's. Run it on a new server before going live, after a
database move or a Postgres setting change (before and after, then [compare](#comparing-runs-ductus-bench-compare)),
and when choosing between instance types.

**When not:** it measures the engine and the database with synthetic messages delivered to
files, not your interfaces: their code, their lookups and their receivers add their own time
([nuance](../nuances/bench.md#the-benchs-messages-are-synthetic-and-its-destinations-are-files-level-2)).
For your own code, [`ductus bench interface`](../write/load-testing.md) runs one interface's code
in a loop and says what limits it. And it's not a monitoring tool:
what production does is in [monitoring](monitoring.md).

## Before you run it

- **Run it on the engine's server, against the database the engine uses, with the URL it uses**
  (`DUCTUS_DATABASE_URL`, or `--database-url`; `sslmode` included). The numbers are this machine
  to this database, not either alone
  ([nuance](../nuances/bench.md#the-numbers-are-this-machine-to-this-database-not-either-alone-level-3)).
- **It works in a schema of its own** (`ductus_bench_…`), made and dropped by it, also on Ctrl-C:
  the engine's own tables are never read or touched, so the production database is safe to bench.
  The login needs `CREATE` on the database
  ([nuance](../nuances/bench.md#the-bench-works-in-a-schema-of-its-own-and-shares-the-disk-with-whatever-else-runs-level-2)).
- **An engine running on the same database** makes it stop and say so: both share the disk and
  both would be slower meanwhile. Bench before the engine starts, or in a quiet hour with `--yes`.
- **It takes about two minutes**: three passes of every scenario, alternated, each number the
  range the passes gave. `--quick` does one pass in about 40 s, to see that it works, not for a
  number you'll decide on
  ([nuance](../nuances/bench.md#one-pass-gives-a-number-not-a-range-and-two-quick-runs-differ-by-up-to-a-quarter-level-3)).
  The timed scenarios run 2 s each by default (`--for`).
- **Its engine opens as many database connections as yours will**: up to 32 by default, or what
  `DUCTUS_DATABASE_CONNECTIONS` (`--database-connections`) says, the same setting `ductus run` reads. If you
  lowered it for a database shared with others, bench with the same value, so the numbers are the
  engine you'll run. The engine's lock and the bench's own measuring take two more (34 open at
  the default, measured), so the database needs that many free (`ductus doctor` shows
  `max_connections` and how many are open). Example: `ductus bench --database-connections 8`.

## A run

On a developer's workstation (WSL, Postgres on the same machine), as it printed:

```text
$ ductus bench
benching in the schema ductus_bench_1795736486_37f1a5 (dropped at the end, also on Ctrl-C)
timing 100 durable commits…
pass 1/3  MLLP strict, 1 connection: 2 s…
…
pass 3/3  memory: an engine with 100, then 1,000 idle interfaces…
ductus bench 0.7.0: DESKTOP-GCT6E6V and its database, 3 passes, alternated, each number the range they gave; timed scenarios 2 s after a second's warm-up

Machine    8 cores (Intel(R) Xeon(R) W-2225 CPU @ 4.10GHz), 15.6 GB, Ubuntu 26.04.1 LTS (Linux 6.18.58.1-microsoft-standard-WSL2)
Database   Postgres 18.6 on this machine (localhost), round trip 0.20 ms, synchronous_commit on
           in a schema of its own, ductus_bench_1795736486_37f1a5 (dropped at the end)

Commits    1.90 ms median, 13.82 ms p99 (100 durable commits, each waiting for the disk)

MLLP ingest (synthetic ADT, each message delivered to a file)
                              stored/s       ACK p50       ACK p99  delivered/s
  strict, 1 connection         608–650  1.40–1.47 ms  2.48–3.21 ms      609–650
  strict, 16 connections   5,245–6,360  2.49–2.88 ms  4.28–6.49 ms  1,148–1,573
  relaxed, 16 connections  6,380–6,662  2.18–2.23 ms  6.36–8.42 ms  1,298–1,399

Fan-out (strict, 16 connections, each message to every destination's folder)
                      stored/s  all delivered   deliveries/s
  1 destination    5,714–5,995    0.95–1.37 s    1,465–2,107
  5 destinations   4,287–4,564    0.96–1.03 s   9,667–10,453
  25 destinations  1,823–2,360    3.45–3.88 s  12,890–14,494

File ingest (one CSV, `split: records`, a row a message)
                       rows/s
  100,000 rows  52,654–56,194

HTTP respond mode (a GET answered by a transform; nothing stored)
                     requests/s           p50           p99
  1 connection      4,160–4,252  0.21–0.23 ms  0.49–0.57 ms
  16 connections  34,528–44,021  0.33–0.39 ms  0.99–1.59 ms

Transforms (the guides' ORU to FHIR transform in V8, no database)
                transforms/s   per thread/s
  1 thread     25,167–29,264  25,167–29,264
  8 threads  118,520–129,052  14,815–16,131

Memory (an engine of its own, idle, MLLP interfaces with a transform each)
                     100 idle  1,000 idle     each         per GB  1,000 ready in
  idle interfaces  110–113 MB  149–150 MB  0.04 MB  23,072–25,187     0.48–0.94 s

What it means
- A durable commit took 1.90 ms (median): a strict interface's sender waits for one per message, so one connection was answered about 526 times a second here. For scale, a million messages a day averages 12 a second.
- 16 connections stored 5,669 messages a second, 9.2× one connection's 616: Postgres flushes several connections' commits together, so senders on connections of their own add up.
- `durability: relaxed` stored 6,600 a second on 16 connections, 1.2× strict, about the same: 16 strict connections already share their flushes, so the disk isn't what limits them here and relaxed buys little on this machine. A crash of the database's server can lose a relaxed interface's last moments' messages (an engine crash never does).
- Delivery fell behind receiving over MLLP, strict, 16 connections (1,323 delivered a second of 5,669 received) and relaxed, 16 connections (1,323 delivered a second of 6,600 received): one worker delivers each destination of a shared interface, so a backlog grew. `isolation: dedicated` with `workers: N` shares its lanes (from `ordering.key`) among N; in production the destination's own speed decides it too.
- With 25 destinations 2,046 messages a second were stored and 14,347 deliveries a second made: ingest fell to 36% of one destination's 5,717: each message's ACK waits for its delivery rows too (one per destination). A feed to many receivers can be split with routes (`interface:` destinations) when its ACKs must stay fast.
- A CSV's rows were stored at 55,934 a second: a file of a million rows takes about 17.9 s to read in, then its rows go out as their destinations take them.
- Respond mode answered 42,026 requests a second on 16 kept-alive connections (0.34 ms p50; 0.22 ms with one caller): what the engine adds to a call. Your code's own lookups add theirs, and a caller opening a new connection per call pays the connect too.
- One thread ran the guides' ORU to FHIR transform 28,094 times a second, 124,952 on 8 threads (4.4× one): an interface at a peak of 150 messages a second keeps 0.5% of one thread busy with code like it, so code is rarely the limit; lookups (`db()`, `fetch`) usually are, and run while other messages are transformed.
- An idle interface with its code took about 0.04 MB of memory, so a GB holds about 25,000 of them beside the engine's own (~112 MB with 100). Traffic adds its own: messages in hand, connections, the code's data.

Measured in 110 s with synthetic messages delivered to files: your interfaces' code and destinations add their own time (`ductus bench interface NAME` measures an interface's code).
```

A workstation's numbers, not a limit of the engine: a server's disk, CPUs and network give its
own. For the scale of real workloads: a hospital's ADT feed of a million messages a day averages
12 a second and peaks at perhaps ten times that; a nightly batch file of 200,000 rows; an API
answering a portal's lookups at a few hundred calls a second.

## Reading it, and what to do

| The number | Means | Act when |
|---|---|---|
| **Commits** (median) | The database's disk flush: each strict ACK waits for one. One connection tops out near 1 / commit time | Over 10 ms (the advice says so): the database needs a faster disk (SSD/NVMe, a write cache with a battery). A commit over 2 ms with a sender on one connection near its peak: give it more connections, or `durability: relaxed` if losing the last moments on a database crash is acceptable ([nuance](../nuances/ordering.md#durability-relaxed-can-lose-the-last-fraction-of-a-second-level-4)) |
| **Round trip** | The network to the database: added to every strict ACK | Over 1 ms (the advice says so): put the engine on the database's network segment |
| **MLLP stored/s** | What senders get ACKed, on 1 and on 16 connections | A feed's peak above the 1-connection number: ask the sender for more connections, or split the feed |
| **MLLP delivered/s** | One worker's pace for one destination of a shared interface, not a limit. The bench's folders stand in for receivers and say `flush: false`; a real `file` destination flushes each file, a few milliseconds more each ([nuance](../nuances/files.md#a-file-destination-flushes-each-file-to-disk-before-its-delivered-level-3)) | A destination that must keep up with a sustained rate above it: [`isolation: dedicated`](../reference/config/interface.md#isolation) with [`workers`](../reference/config/interface.md#workers) ([nuance](../nuances/bench.md#mllps-delivered-a-second-is-one-workers-pace-not-a-limit-level-3)) |
| **Fan-out stored/s** | Ingest with every destination's delivery row written before the ACK | Ingest with your destination count below the feed's peak: split the feed with routes ([nuance](../nuances/destinations.md#many-destinations-on-one-interface-when-to-split-level-3)) |
| **File rows/s** | A CSV's rows stored, a row a message | A file that must be in within a window: its rows ÷ this is how long reading it in takes |
| **Respond requests/s, p50** | What the engine adds to a respond-mode call | Rarely: your code's lookups are the time; callers should keep connections alive |
| **Transforms per thread** | A realistic transform's cost, without lookups | Rarely: a peak near it means the code does far more than the guides' transform |
| **Memory each, per GB** | What an idle interface costs | Size RAM as this × your interfaces + the engine's own + what's in hand at peak ([nuance](../nuances/bench.md#memory-is-measured-idle-level-3)) |

Worked examples of reading these numbers against a feed, an API, a nightly batch and a fan-out:
[sizing a server](sizing.md). What a database server of its own, a standby or a second site does
to them: [reference architectures](reference-architectures.md).

`--json` gives the same report as JSON (the machine, the database, each scenario's numbers with
their passes, and the advice), to keep beside the server's records or to compare.

## Comparing runs: ductus bench compare

Save each run with `--json` and put them side by side: two machines, two instance types, a
database near and far, before and after a Postgres setting. Here the same database, plain and
over TLS (`sslmode=disable`, then `sslmode=require` added to a URL without options of its
own), in part:

```text
$ ductus bench --json --database-url "$DUCTUS_DATABASE_URL?sslmode=disable" > plain.json
$ ductus bench --json --database-url "$DUCTUS_DATABASE_URL?sslmode=require" > tls.json
$ ductus bench compare plain.json tls.json
ductus bench compare: 2 runs

                                        plain                 tls
ductus                                  0.7.0               0.7.0
host                          DESKTOP-GCT6E6V     DESKTOP-GCT6E6V
Machine                      8 cores, 15.6 GB    8 cores, 15.6 GB
OS                         Ubuntu 26.04.1 LTS  Ubuntu 26.04.1 LTS
Postgres                   18.6, this machine  18.6, this machine
round trip                            0.08 ms             0.11 ms
synchronous_commit                         on                  on
passes                                3 × 2 s             3 × 2 s
commit p50                            1.36 ms             0.84 ms
commit p99                            3.71 ms             4.03 ms

MLLP ingest (synthetic ADT, each message delivered to a file)
  strict, 1 connection
    stored/s                              654                 600  ×0.92
    ACK p50                           1.42 ms             1.55 ms  ×1.09
    ACK p99                           2.76 ms             3.00 ms  ≈
    delivered/s                           655                 600  ×0.92
  strict, 16 connections
    stored/s                            6,337               6,456  ≈
    ACK p50                           2.32 ms             2.47 ms  ×1.06
    ACK p99                           5.92 ms             4.52 ms  ≈
    delivered/s                         1,524               1,548  ≈
  relaxed, 16 connections
    stored/s                            7,546               6,950  ×0.92
    ACK p50                           1.90 ms             2.11 ms  ×1.11
    ACK p99                           6.16 ms             5.71 ms  ≈
    delivered/s                         1,374               1,449  ×1.05

Fan-out (strict, 16 connections, each message to every destination's folder)
  1 destination
    stored/s                            6,258               5,731  ×0.92
    all delivered                      1.27 s              1.35 s  ≈
    deliveries/s                        1,580               1,485  ≈
  5 destinations
    stored/s                            4,847               4,137  ≈
    all delivered                      0.97 s              1.01 s  ≈
    deliveries/s                       10,358               9,925  ≈
  25 destinations
    stored/s                            2,338               2,264  ≈
    all delivered                      3.28 s              3.11 s  ≈
    deliveries/s                       15,228              16,093  ≈
…
Each number is the median of its run's passes; the last column is tls's over plain's where their ranges don't overlap, ≈ where they do (the difference is within the spread of one run's own passes). `-`: not measured in that run (another ductus version, or a machine of one core: it has no all-threads transforms).
```

Read it as: TLS to this database costs about 8% of the messages a sender on one connection
gets ACKed (and of relaxed ingest), and nothing that shows on 16 strict connections, where the
commit flush is the limit either way. Not a reason to go without TLS; a reason to know the
number. The rest of the report (files, respond mode, transforms, memory) doesn't touch the
database's connection and came out `≈`.

Each number is its run's median. With two runs, the last column is the second's over the
first's where their ranges don't overlap, and `≈` where they do: the difference is within the
spread of one run's own passes, so it's noise until shown otherwise. A run made with `--quick` has
no range, so every difference shows as a ratio: compare runs of three passes
([nuance](../nuances/bench.md#one-pass-gives-a-number-not-a-range-and-two-quick-runs-differ-by-up-to-a-quarter-level-3)).
A scenario only one run has shows `-` in the other's column: another version of `ductus`, or a
machine of one core, which runs the transforms on one thread only.

### Fewer cores, on the machine you have

**What:** the bench counts the cores it may use, not the cores the machine has: a container's
CPU limit (`docker run --cpus 2`) or Linux's `taskset` counts. So one machine can stand in for a
smaller server's CPUs. **Why:** to see which of your numbers the cores decide before choosing an
instance size. **When not:** to size memory, the disk or the network: `taskset` limits only
the engine's CPUs, and the database, its disk and the memory stay the machine's. For those, bench
on the server itself.

```text
$ taskset -c 0 ductus bench --json > 1-core.json
$ taskset -c 0-3 ductus bench --json > 4-cores.json
$ ductus bench compare 1-core.json 4-cores.json
```

From `scripts/demo-v08.sh`, which runs this with `--quick` (one pass each, so every difference
shows as a ratio, noise included), in part:

```text
                                       1-core             4-cores
Machine                       1 core, 15.6 GB    4 cores, 15.6 GB
…
  strict, 1 connection
    stored/s                              737                 737  ≈
…
  relaxed, 16 connections
    stored/s                            6,248              12,090  ×1.94
…
Transforms (the guides' ORU to FHIR transform in V8, no database)
  1 thread
    transforms/s                       28,559              29,215  ×1.02
    per thread/s                       28,559              29,215  ×1.02
  4 threads
    transforms/s                            -              92,959
    per thread/s                            -              23,240
```

Read it as: a sender on one strict connection got the same 737 a second on 1 core as on 4. It
waits for the database's commit, and more cores don't change that. The code (transforms) and
many connections with no commit to wait for (relaxed) grew with the cores. Two things change the
picture on other machines. On CI's runner, whose Postgres runs without `fsync` (no commit waits
for a disk), one connection grew too, 2,669 → 3,265 a second. And the same runner's 4 vCPUs gave
1.9× the transforms of one, not 3.3×: a cloud VM's vCPUs are often hyperthreads, two to a core,
which is one more reason to bench the instance type itself. If your peak is a few
feeds of a few hundred messages a second each, a small server's cores are enough, and the
database's disk decides. If it is code-heavy or many connections at once, the cores do.

## What an idle engine costs: ductus bench --budget

`ductus bench --budget` measures what Ductus itself costs while it waits for traffic, and what one
strict message costs, and holds each number against a limit set for it in this version. Ductus's
CI runs it on every change, so a new timer, query or background task fails the change the day it
lands instead of adding up unnoticed, as the start once did (0.4 s at v0.3, about 5 s by v0.5).

**Why you'd run it:** to see what the engine does on its own on your machine and your database:
every statement it sends while idle, by text, and every table it writes to. The limits are what
the Ductus project holds itself to; the counts (statements, rows, tasks, threads) come out the
same on any machine, so a different number on yours is worth reporting. **When not:** it isn't a
sizing tool (that's [`ductus bench`](#a-run)), and its timings are CI's: a slower machine can be
over on the start or CPU with nothing wrong.

It runs in a schema of its own like the rest of the bench (the same rules, [above](#before-you-run-it)):
an engine with 1,001 interfaces (1,000 shared ones with code importing a shared file, and one
dedicated strict interface) is started once (migrations, everything new), then again (timed),
left idle for a minute, then sent 100 strict messages one at a time, each delivered before the
next. About 100 s. On a developer's workstation (WSL, Postgres on the same machine), as it printed:

```text
$ ductus bench --budget
benching in the schema ductus_bench_1795915636_e8028b (dropped at the end, also on Ctrl-C)
writing a project of 1,001 interfaces…
a first start (migrations, everything new)…
the start, timed…
idle for 60 s, counting…
100 strict messages, one at a time…
an engine with 1,001 interfaces (1,000 shared with code, 1 dedicated strict), 4 pool threads, idle for 60 s, then 100 strict messages one at a time

                                           measured        limit
  start (to every interface up)              0.34 s       0.80 s  ok
  CPU while idle                              0.52%        1.40%  ok
  statements a minute while idle                 37           39  ok
  rows written a minute while idle                0            0  ok
  tasks alive                                 1,017        1,017  ok
  threads                                         9            9  ok
  resident memory                         179.51 MB       420 MB  ok
  rows written per strict message              4.08         4.50  ok
  statements per strict message                7.14         7.50  ok
  binary size                             153.35 MB       169 MB  ok

while idle (60 s):
  statements:
        30  SELECT 1
         2  SELECT d FROM unnest($1::int[]) d WHERE EXISTS (SELECT 1 FROM deliveries WHERE destination_id = d AND status = 0)
         1  DELETE FROM audit_log WHERE id IN ( SELECT id FROM audit_log WHERE at < now() - make_interval(secs => $1) ORDER BY id LIMIT $2)
         1  DELETE FROM engines e WHERE e.started_at < now() - make_interval(secs => $1) AND NOT EXISTS (SELECT 1 FROM interface_owners o WHERE o.instan …
         1  DELETE FROM message_actions WHERE id IN ( SELECT id FROM message_actions WHERE at < now() - make_interval(secs => $1) ORDER BY id LIMIT $2)
         1  SELECT interface, days, changing_from, rows_left, waiting, confirmed, changed_at FROM retention ORDER BY interface
         1  UPDATE message_actions SET previous_output = NULL WHERE id IN ( SELECT a.id FROM message_actions a WHERE a.previous_output IS NOT NULL AND a …
  rows written:
    (none)

for the 100 strict messages:
  statements:
       200  SELECT d.message_id AS id, d.received_at, m.payload, d.attempts, m.origin_id AS origin, d.partition_key AS lane FROM (SELECT message_id, rec …
       100  COMMIT
       100  SELECT 1 FROM messages WHERE (id, received_at) IN (SELECT * FROM unnest($1::bigint[], $2::timestamptz[])) AND received_at BETWEEN $3 AND $4  …
       100  UPDATE deliveries d SET status = u.status, last_error = COALESCE(u.reason, d.last_error), output = u.output, code_version = u.code_version,  …
       100  WITH done AS ( SELECT message_id, received_at, count(*) AS n, CASE WHEN bool_or(status = 3) THEN 3 WHEN bool_or(status = 1) THEN 1 ELSE 2 EN …
       100  WITH m AS ( INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, tier) VALUES ($1, $2, $3, $4, $5, $6, …
         7  SELECT 1
         3  UPDATE destination_activity a SET last_sent = greatest(a.last_sent, u.sent), last_error = CASE WHEN u.error_at > a.last_error_at OR a.last_e …
         3  UPDATE interface_activity a SET last_received = greatest(a.last_received, u.at), updated_at = now() FROM unnest($1::text[], $2::timestamptz[ …
         1  SELECT d FROM unnest($1::int[]) d WHERE EXISTS (SELECT 1 FROM deliveries WHERE destination_id = d AND status = 0)
  rows written:
       200  deliveries
         4  destination_activity
         4  interface_activity
       200  messages

the engine's threads, by name:
       4  V8 DefaultWorke  (V8's own, started as it needs them: not counted)
       4  budget-strict-w
       1  pool-0
       1  pool-1
       1  pool-2
       1  pool-3
       1  script-watchdog

within the budget (took 108 s)
```

Reading it: an idle engine of this size sends 37 statements a minute whatever the number of
interfaces: the engine lock's check every 2 s (`SELECT 1`, how a lost database connection is
noticed), the queue check every 30 s (one statement for every destination: what wakes a worker for
a message another engine's API put back), and five cleanups and reads once a minute. It writes
nothing. A strict message costs 7 statements and 4 rows of its own (it and its delivery, each
inserted and then marked done); the rest of that list is the timers that ran meanwhile.

| The number | What it counts | Its limit |
|---|---|---|
| **Start** | From the engine's start to every interface up, the second start (a restart) | Twice the higher of CI's and a workstation's |
| **CPU while idle** | This process's CPU over the idle minute, as a share of one core | As the start |
| **Statements a minute while idle** | Every statement sent to the database in that minute (sqlx's own log of them, so exactly what was sent) | What was measured, +2 for a timer landing either side of the minute |
| **Rows written a minute while idle** | Postgres's own count of rows inserted, updated and deleted, by table | 0 |
| **Tasks, threads** | The engine's async tasks and threads, beside the bench's own (V8's background workers listed, not counted: V8 starts them as it needs them) | Exact |
| **Resident memory** | This process, the engine in it (`ductus bench`'s [memory](#reading-it-and-what-to-do) is an engine of its own, without the bench) | As the start |
| **Rows, statements per strict message** | What the 100 messages wrote and sent, divided by 100 | Half a step above: one more per message fails |
| **Binary size** | This `ductus` file | +10%: a dependency of many MB is a line in the file with its reason |

When a number is over, it says which, exits with an error, and the two lists say what's new: a
statement that wasn't there, or a count that grew. The limits are in the source,
`crates/ductus-cli/src/bench/budget.yaml`, each with what it was set from, when and why; the binary
checks against its own version's. Linux only for threads, CPU and memory (elsewhere they show as
"not read here" and aren't held against their limits). An hour boundary would add hourly work to
the minute, so a run that would cross one waits until it has passed and says so.

## The database's settings: ductus doctor

The bench says how fast; [`ductus doctor`](cli.md#check-every-connection-ductus-doctor) says
whether the database's settings are a risk. Its engine-database check reads them (`pg_settings`)
and says what it found on a `settings` line, then a code for each one worth knowing:

```text
$ ductus doctor
ductus doctor · environment dev · 2026-11-26 18:50:22 -05:00
on DESKTOP-GCT6E6V · ductus 0.7.0
checked 4 connection(s) in 0.2 s: 3 ok, 1 warning(s), 0 failed

✓ engine database  localhost:5432 Postgres
    used by  the engine (DUCTUS_DATABASE_URL)
    …
    commits  1.2 ms median of 20 (each waits for the disk): strict ingest ≈ 860 msg/s per sender connection, one commit per ACK; more connections share commits. A 1M/day ADT feed averages ~12 msg/s.
    settings Postgres 18.6 (supported until 2030-11-14), synchronous_commit on, fsync on, wal_sync_method fdatasync, shared_buffers 128 MB, effective_cache_size 4 GB, max_connections 100 (7 open now), random_page_cost 4, effective_io_concurrency 16, autovacuum on
    health   100 of 100: 103 tables and partitions, 105 indexes, 0.1 GB, nothing needs doing
  → DOC004 (tuning): shared_buffers is 128 MB, Postgres's default or less: on a database server of its own, about a quarter of its RAM is usual (a restart applies it).
  → DOC005 (tuning): effective_cache_size is 4 GB, Postgres's default: on a database server of its own, half to three quarters of its RAM is usual (it's the planner's guess and allocates nothing).
  → DOC008 (tuning): random_page_cost is 4, priced for hard disks: on SSD or NVMe, 1.1 is usual, so the planner uses indexes as readily as they deserve.
…
```

A stock Postgres on a workstation, as here: three notes and a ✓.

A **warning** is a risk to messages or to a start: `fsync`, `synchronous_commit` or `autovacuum`
off, a Windows database server whose commits can stop in a drive's write cache (DOC011), too few
connections for two engines (a handover runs the old and the new one at once:
[nuance](../nuances/doctor.md#the-connections-check-counts-two-engines-for-a-handover-level-3)).
Act on each before going live. A **note**,
marked `(tuning)`, is a setting left at Postgres's default where a database server of its own is
usually tuned; the check still passes
([nuance](../nuances/doctor.md#postgress-own-defaults-are-notes-only-risks-are-warnings-level-3)).
Doctor can't see the database server's RAM or disks, so it says what a setting is usually set to,
not a number: change it with the DBA, then bench before and after. Every code, what it means and
what to do: [doctor findings](../reference/doctor.md).
