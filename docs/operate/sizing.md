# Sizing a server

How to work out what a Ductus server and its database need, from your own traffic and from
[`ductus bench`](bench.md)'s numbers on the machines you have: what each number limits, worked
examples for a feed, an API, a nightly batch and a fan-out, and how much disk the store takes.

**Why:** "how big a server?" has an answer in numbers you can check: what your busiest minute
asks for, against what the machine measured. Sizing from a vendor's table guesses at the two
things that decide most of it, the database's disk and its distance.

**When not:** for a server already running, watch what it does instead
([monitoring](monitoring.md)): a destination's backlog and its age say whether it keeps up better
than any estimate. And the shape comes first (one server or two, a standby or not):
[reference architectures](reference-architectures.md).

## The numbers that size it

Run `ductus bench` on the engine's server against the database it will use (or on one like it),
then read your workload against these. Every example below uses one workstation's run (8 cores,
an SSD, Postgres on the same machine; [the run](bench.md#a-run)); yours will differ, which is why
you run it. On an older server (a 2014 Xeon with 4 cores and a budget SATA SSD, beside other
work), strict MLLP stored about 450 messages a second on one connection and 3,500–4,900 on 16,
relaxed 11,000–17,500, a CSV 11,000–19,000 rows a second
([the numbers](../architecture.md#performance-notes-measured-wsl-25-ms-fsync-disk)).

| Your traffic | The bench's number | Limits | When it's not enough |
|---|---|---|---|
| A feed's peak on **one sender connection** (strict) | MLLP strict, 1 connection, stored/s | one ACK per commit: 1 ÷ (round trip + flush) ([nuance](../nuances/store.md#each-strict-ack-waits-for-one-round-trip-to-the-database-and-its-flush-level-3)) | ask the sender for more connections; move the database closer; a faster disk for its log; `durability: relaxed` if a lost message can be resent |
| All feeds together | MLLP strict, 16 connections, stored/s | the database's flushes, shared | a faster disk; several engines on several databases |
| One destination's sustained rate | MLLP delivered/s | one worker per destination of a shared interface | [`isolation: dedicated`](../reference/config/interface.md#isolation) with [`workers`](../reference/config/interface.md#workers) and an ordering key |
| One message to many destinations | Fan-out stored/s at 1, 5, 25 | each destination's delivery row written before the ACK | split the feed with routes ([nuance](../nuances/destinations.md#many-destinations-on-one-interface-when-to-split-level-3)) |
| A file or batch window | File ingest, rows/s | rows stored a second | a bigger window, or the file split |
| An API's calls | HTTP respond, requests/s | what the engine adds (lookups not included) | more engines behind a load balancer |
| CPU | Transforms, per thread/s | the code's own work | more cores, or less work per message |
| Memory | Memory, each, per GB | an idle interface's cost | more RAM |

**Leave room.** Size for the busiest minute, not the day's average (a million a day averages 12 a
second, and a morning's admissions or a batch resend can be ten times that), and keep the peak
under about half of what the bench measured: a backlog after an outage is sent as fast as the
receivers take it, on top of what keeps arriving.

## Worked examples

### An ADT feed

A hospital's ADT feed: a million messages a day, on one sender connection, `durability: strict`,
to three receivers.

- **The rate:** a million a day averages 12 a second; plan for a peak of ten times that, 120.
- **One connection:** the bench measured 619 a second beside the database, so the peak uses about
  a fifth of what one connection gets. With the database 1.2 ms away it measured 391 (a third);
  5.4 ms away, 148: the peak would be 80% of it, too close. The answer there is a database nearer
  the engine, or a second connection from the sender, not a bigger engine server.
- **Fan-out:** three destinations sit between the bench's 1 (4,911 stored a second) and 5 (3,433),
  far above 120.
- **Delivery:** one worker per destination delivered 1,590 a second to a file; a real receiver
  that answers in 20 ms takes at most 50 a second on one connection, so the receiver is the
  limit: a peak of 120 a second to it builds a backlog that it works off after the peak. Check
  each receiver's own pace, and give a slow one `isolation: dedicated` with `workers` (with an
  ordering key, so patients go in parallel).
- **CPU and memory:** the guides' ORU transform ran 26,000 times a second on one thread, so 120 a
  second keeps 0.5% of one thread busy with code like it. Three interfaces add about 0.1 MB beside
  the engine's ~110 MB.
- **So:** 2 cores and 2 GB for the engine are plenty; spend on the database's disk and on keeping
  it near.

### An API's peak

A patient portal asks for lookups through an HTTP source in `respond` mode: 300 calls a second at
its busiest, each answered by code that runs one database query.

- **The engine's part:** the bench answered 3,865 calls a second on one kept-alive connection and
  30,267 on 16, with 0.2–0.5 ms added per call: 300 a second is about 1% of that. Nothing is
  stored, so the engine's database isn't on the path at all.
- **The code's part:** the lookup is the time. `ductus bench interface portal --mock db=5ms`
  ([load testing](../write/load-testing.md)) says what one engine does with your code and a 5 ms
  lookup, and names the lookup as the limit when it is.
- **More capacity:** respond-mode interfaces aren't claimed by one engine, so a second engine
  behind the load balancer doubles it; nothing else needs to change.
- **So:** size the database the code queries for 300 queries a second, and keep it near the
  engines; the engines themselves need little.

### A nightly batch

A finance system drops a CSV of 200,000 rows at 2 a.m., each row a message for one receiver, and
everything must be delivered by 6.

- **Reading it in:** the bench stored 36,518 rows a second, so 200,000 rows are in within about
  6 s (with the database 5.4 ms away it measured 15,338: about 13 s).
- **Sending it:** one worker delivered 1,590 a second to a file, about 2 minutes for 200,000; a
  receiver taking 10 ms a message on one connection needs 33 minutes. The window holds either.
- **The disk:** a batch's rows are stored like any message, for the interface's retention: 200,000
  rows of 200 bytes is 40 MB a night plus their deliveries ([space](#space)).
- **So:** the receiver's pace decides the window; check it, and split the file or add `workers`
  only if it doesn't fit.

### A fan-out

A lab's results go to 12 systems (the EHR, billing, a registry, …) at a peak of 200 a second on 4
sender connections.

- **Ingest:** each message's ACK waits for its 12 delivery rows too. The bench stored 3,433 a
  second with 5 destinations and 1,967 with 25 (16 connections): 12 sits between, well above 200.
- **Delivery:** 12 destinations of a shared interface are 12 workers, each at its receiver's pace;
  the bench made 10,916 deliveries a second at 25 destinations, so the engine isn't the limit.
- **When it would be:** at 25 destinations ingest fell to 40% of one destination's. A feed going to
  dozens of systems whose senders' ACKs must stay fast is split with routes: one interface
  receives and routes to a few others, each with some of the destinations.

## CPU and memory

- **CPU:** the engine itself uses very little: idle, 0.5% of a core with 1,001 interfaces
  ([what an idle engine costs](bench.md#what-an-idle-engine-costs-ductus-bench---budget)). What uses
  CPU is your code: the bench's "Transforms, per thread" says what one realistic transform costs;
  multiply your peak by your code's cost (`ductus bench interface` measures it) and leave half
  free. Two cores are enough for most feeds; give more to code-heavy interfaces and to a server
  running Postgres too.
- **Memory:** the engine's own ~110 MB, about 0.04 MB for each idle interface with its code, and
  what's in hand at the peak: messages being transformed, connections (~15 kB each, ~23 kB with
  TLS), and what your code keeps (code tables, caches)
  ([nuance](../nuances/bench.md#memory-is-measured-idle-level-3)). A server running Postgres too
  gives Postgres its own share (its `shared_buffers` and the operating system's cache).

## Space

The store's size is roughly:

- **messages a day × their average size × the days kept** (retention: 7, 21 or 49 days;
  [retention](../reference/config/ductus.md#retention)),
- **plus a small row per destination per message** (its delivery and status) and the indexes,
- **plus what destinations keep** with
  [`save_output`](../reference/config/interface.md#destinationsnamesave_output) (about 1.15 GB per
  million deliveries, measured),
- **plus anything waiting or quarantined past its window**, kept until it's resolved
  ([the held area](../nuances/retention.md#pending-messages-are-never-purged-past-the-window-theyre-held-level-2)).

For example, a million 2 KB ADT messages a day to three destinations, kept 21 days: 42 GB of
messages, plus the deliveries and indexes. Measure it on your own traffic after a week:
`SELECT pg_size_pretty(pg_database_size('ductus'))`. Space comes back as whole partitions are
dropped, a day or a week at a time: there's nothing to vacuum away.

The write-ahead log is written at about the rate messages come in, and a standby is sent all of
it: about 1.2 KB per message in a bench run (a small ADT, 1.4 deliveries a message). Backups that
archive the log need room for it until the next base backup.

## Linux or Windows

Neither is faster across the board. Measured on one workstation (0.8.5): `ductus bench` natively
on Windows against the same bench in WSL (Linux in a virtual machine, its disk a virtual one, on
the same SSD), the same Postgres version on each side, each committing to the disk
([recorded](../architecture.md#performance-notes-measured-wsl-25-ms-fsync-disk)):

| | Linux (WSL) | Windows |
|---|---|---|
| Commit, median | 0.84 ms | 0.67 ms |
| MLLP strict, 1 / 16 connections, stored a second | 641 / 4,891 | 746 / 5,932 |
| One worker delivering to files, a second, while 1 / 16 connections store | 640 (all of it) / 973 | 350 / 75 |
| One message to 25 folders, all delivered | 5.0 s | 34.7 s |
| CSV rows a second | 33,699 | 31,567 |
| Respond mode, 1 / 16 connections, a second | 3,665 / 27,316 | 5,399 / 22,341 |
| Transforms on 1 / 8 threads, a second | 24,534 / 90,169 | 26,672 / 100,314 |
| 1,000 idle interfaces: memory, ready in | 150 MB, 0.47 s | 138 MB, 1.23 s |

- **Storing and answering** came out alike or a little faster on Windows, here against a Linux
  that runs in a virtual machine with a virtual disk; on a server, bench the two you'd choose
  between.
- **Writing files** was several times slower on Windows
  ([nuance](../nuances/windows.md#writing-many-small-files-is-several-times-slower-on-windows-level-3)):
  a feed delivered as many small files at a high rate belongs on Linux, or needs more workers.
- **A Postgres on Windows** must be set to flush its drive's cache, or its commits are faster
  because they aren't on the disk yet: with Postgres's default there, commits took 0.20 ms and one
  connection stored 1,416 a second
  ([nuance](../nuances/doctor.md#a-postgres-on-windows-can-acknowledge-commits-its-drive-hasnt-stored-level-4)).
- **Upgrades** refuse no connection on either: the new version takes over from the running one, and
  the server needs memory for two engines while it does. Windows's service adds a small program
  that stays (1.2 MB of memory of its own, 6 MB resident) ([what protects what](high-availability.md#what-protects-what)).

So choose the system your team runs and patches well, put file-heavy feeds on Linux, and bench
the server either way.

## arm64 servers

From 0.8.0 the Linux packages and the archive come for 64-bit ARM too (AWS Graviton, Azure's
Ampere and Cobalt VMs, Ampere servers on premises): the same program, built and tested on a
machine of that kind ([which file](../install/download.md#which-file)). Cloud providers usually
price their ARM sizes below x64 ones with the same number of cores (check your provider's
prices), so they are worth benching when the cloud is where the engine runs.

`ductus bench --quick` on GitHub's two 4-core Linux runners, one after the other in the same CI
run (2026-12-01, ductus 0.7.0 with 0.8.8's builds, Postgres 18.6 on each runner itself; one
2-second pass per scenario, so read differences under about 15% as noise):

| | x64 runner (Intel Xeon 6975P-C) | arm64 runner |
|---|---|---|
| Durable commit (median) | 0.01 ms | 0.05 ms |
| MLLP strict, 1 connection | 6,787 msg/s | 3,385 msg/s |
| MLLP strict, 16 connections | 20,222 msg/s | 12,075 msg/s |
| MLLP relaxed, 16 connections | 22,381 msg/s | 12,565 msg/s |
| 25 destinations: deliveries | 21,192 /s | 16,677 /s |
| CSV file, 100,000 rows | 86,874 rows/s | 72,757 rows/s |
| HTTP respond, 16 connections | 66,652 req/s (0.23 ms p50) | 34,992 req/s (0.43 ms p50) |
| Transforms, 1 thread | 55,860 /s | 37,452 /s |
| Transforms, 4 threads | 128,061 /s (2.3× one) | 150,250 /s (4.0× one) |
| Memory: 1,000 idle interfaces | 141.9 MB | 130.1 MB |

- **What the table is:** two of GitHub's CI machines, not two servers you'd buy: shared, with a
  virtual disk, and the database on the same machine. Every number on either is far above what
  real feeds need (a million messages a day is 12 a second); it can't tell you which of two
  instance types to buy.
- **What it shows:** the same program does the same work on both. Storing follows the commit
  time, and the arm64 runner's virtual disk took five times as long per commit (0.05 ms against
  0.01 ms): that's the runner's disk, not the processor, and it's why its MLLP rows are lower. One
  of the x64 runner's threads ran transforms faster, but its 4 vCPUs scaled like 2 cores'
  hyperthreads (4 threads: 2.3× one), while the arm64 runner's 4 scaled as whole cores (4.0× one):
  with code on every thread it did more in all. An x64 cloud vCPU is usually half a core, while
  ARM sizes (AWS Graviton, Azure's Ampere and Cobalt) count whole cores, so compare a 4-vCPU ARM
  size with an 8-vCPU x64 one when code is the load.
- **To choose between instance types**, run `ductus bench` on each against the database the
  engine will use, and put the two side by side with
  [`ductus bench compare`](bench.md#comparing-runs-ductus-bench-compare). The commit time decides
  storing on either kind, so the database's disk matters more than the engine's processor.

## When to measure again

Run `ductus bench` again, and compare with the earlier run
([`ductus bench compare`](bench.md#comparing-runs-ductus-bench-compare)), when the database moves
(a new server, a managed service, another zone), when its storage or a Postgres setting changes,
when a standby is added, and before a feed much larger than today's goes live.
