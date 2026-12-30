# The soak test

Days of steady traffic through a real engine on a real server, with things going wrong on
purpose, and an exact answer at the end: every message arrived, once, in order, or which didn't
and when.

- **The server** runs Postgres and the engine (`server/`): the engine is installed from its
  `.deb` under systemd, in a container, so upgrades and handovers are the real ones and the
  machine keeps nothing afterwards.
- **Another machine** sends and receives: one program, `soak`
  (`crates/ductus-mllp/examples/soak`). It shares only the MLLP framing with the engine, so a
  mistake in the engine can't hide itself.

`scripts/demo-soak.sh` runs all of it in two minutes on one machine, at each CI run.

## The load

1,001 interfaces, 120 messages a second on average (10 million a day), each about 2 KB: 76 a
second, and 600 for the last 5 minutes of every hour.

| Feeds | Part of the messages | What they do |
|---|---|---|
| `adt-main` | 60% | One dedicated interface, 17 connections, 2,001 patients; one of them has 30% of it |
| 988 `feed-…` | 30% | MLLP to MLLP on the shared pool: about 130 messages an hour each |
| `receiver-down` | 1.5% | Its receiver refuses connections for an hour every day |
| `failing-code` | 0.2% | Its code throws on every tenth message, which must be quarantined and not arrive |
| 2 `http` | 3% | JSON over HTTP, both ways |
| 2 `file` | 0.4% | Written to a file by one interface, picked up by a second |
| 2 `database` | 3% | The code writes a row and reads the answer |
| `route` | 1.5% | Routed into a second interface |

Every lane sends on a schedule worked out from the run's start, and resends until it's
acknowledged. Behind schedule (the engine was down, this machine was), it catches up as fast as
the engine answers, as a sender's queue does. `soak run --help` has the options; the project and
the run must be given the same ones.

## Running one

**1. Make the server's folder** (Linux, with Docker and Rust) and copy it there:

```sh
bash scripts/soak/bundle.sh ~/soak-bundle      # or name the packages to test: … ductus_1.0.0_amd64.deb
scp -r ~/soak-bundle server:soak
```

**2. Let the server in** on the sending machine, ports 30000–30002. On Windows, before the first
start:

```powershell
cargo build --release -p ductus-mllp --example soak
.\scripts\soak\sender.ps1 allow -Engine <server's address>
```

**3. Set up the server**, giving the sending machine's address. It needs ports 20000–20997,
15432 and 17700 free, and about 30 GB of disk for each day:

```sh
cd soak && bash setup.sh <sender's address>
```

Each run needs a server set up fresh: a second run sends the same message ids, which the first
one's database takes for repeats.

**4. Start:**

```powershell
.\scripts\soak\sender.ps1 start -Engine <server's address> -Dir E:\soak\run1 -For 24h
.\scripts\soak\sender.ps1 status -Dir E:\soak\run1      # a line a minute in run.log
```

On Linux: `soak run --dir run1 --engine <server's address> --for 24h`. Stopping it loses nothing;
the same command again goes on where it was, after a reboot too. (A power cut there can lose its
last second of records, and those messages then count as lost.)

**5. Make things go wrong**, on the server. Use `event.sh`, so the report knows when:

```sh
bash event.sh kill                              # kill -9 the engine
bash event.sh handover 10
bash event.sh upgrade ductus_1.0.0~dev.2_amd64.deb
bash event.sh deploy 50                         # 50 interfaces' code changed, and a reload
bash event.sh postgres-kill                     # or postgres-restart
bash event.sh note "power button held"          # before anything it can't do for you
```

**6. The report**, at any time:

```sh
scp server:soak/data/samples.csv server:soak/data/events.csv run1/
soak report --dir run1 --samples run1/samples.csv --events run1/events.csv
```

**7. Keep the logs, then take it away.** The engine's log and Postgres's live in the containers,
and `down` deletes them: read anything odd in the report against them first. On the server:

```sh
docker exec soak_server journalctl -u ductus --no-pager -o short-iso | gzip > data/engine.log.gz
docker logs -t soak_postgres 2>&1 | gzip > data/postgres.log.gz
```

Copy `data/` (samples, events, metrics, both logs) to the run's folder, then `docker compose down
--volumes` and delete the folder (what the container wrote in `data/` belongs to root).

**8. The archive** (since 1.3), when the project was written with `--archive` (`bash
setup.sh <sender's address> --archive`: `adt-main`, most of the load, and `receiver-down`, whose messages are still waiting
when the archive reaches them). An hour after the run has ended, once `ductus retention` says both
are through to then:

```sh
docker exec -i soak_server bash -c 'set -a; . /etc/soak-sample.env; bash -s' <archived.sh >data/archived.csv
soak report --dir run1 … --archived run1/archived.csv
```

## What passes

The report ends in PASS or FAIL (exit code 1). It fails on:

- a message acknowledged and never arrived, once the run has ended;
- a patient's message arriving after a later one of theirs;
- a message with another patient or body than was sent, one that should have been quarantined, or
  one nobody sent;
- a message of an archived feed that was acknowledged and isn't in the archive (`--archived`);
- a message that arrived twice with no event in the 10 minutes before it (at-least-once: a kill
  between sending a message and recording it sends that one again);
- an engine process that ran a day or longer and grew by more than 1 MB per million messages, the
  first hour left out (`--warm-up`). Each process is judged alone: a restart starts again.

Not judged, to be read: the times to the ACK and to the receiver by the hour (also in
`hours.csv`), the memory interface code keeps, threads, open files, connections, and the bytes
each message takes in the database.

**Memory over time** (the table after "The server": the last sample of each hour, of each day past
two days) is what to read when a process ran less than a day, as in a 24-hour rehearsal, whose
last engine starts after the faults. A warm-up rises, then levels off or falls back as interface
code's heaps are first collected in full (on bot1 in December 2026: 237 MB after the upgrade, 392 MB
five hours later, back to 332 MB). A leak keeps climbing at much the same rate per message. If the
line still climbs at the end of a short run, run for longer before a release; if memory rises
while "Kept by code" stays flat, it's the allocator's, not ours (the roadmap's test of mimalloc and
jemalloc).

## What's kept

| File | Where | Holds |
|---|---|---|
| `plan.json` | the run's folder | The load and the start |
| `journal.bin` | the run's folder | 16 bytes per message acknowledged and per arrival, in order: 3.3 GB for ten days. Everything in the report about messages comes from it |
| `run.log` | the run's folder | A line a minute, and each feed's trouble sending, once |
| `samples.csv` | the server's `data/` | Every 5 minutes: memory, threads, files, heaps, queues, table and index sizes |
| `metrics/` | the server's `data/` | The engine's whole `/metrics`, once an hour |
| `events.csv` | the server's `data/` | What was done to it, and when |

## What the container may do

It isn't privileged. It uses the machine's network (a thousand published ports would be a thousand
proxy processes) and has `SYS_ADMIN` with Docker's seccomp and AppArmor profiles off, which
systemd needs for its mounts. It can't change the machine's network, clock or kernel modules, but
someone who takes over the engine in it would have more to work with than in an ordinary container:
use a machine on a trusted network, for the length of the test. The senders' ports are open to
whoever can reach the server; the messages are made up.
