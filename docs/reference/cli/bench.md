# `ductus bench`

Measure what this machine and its database do with the real engine, and what the numbers mean for sizing: durable commits, the round trip to the database, messages stored per second over MLLP (strict on 1 and 16 connections, relaxed on 16) with each ACK's wait and delivery's pace, fan-out to 1, 5 and 25 destinations, a CSV file's rows, HTTP respond mode, the guides' ORU transform per CPU thread, and the memory of 100 and 1,000 idle interfaces. Every scenario runs three times, alternated, and each number is the range they gave (`--quick`: once). Runs in a schema of its own in the database, made and dropped by it (the engine's own data is never read or touched), so the login needs `CREATE` on the database. Nothing is sent anywhere but this machine. `ductus bench compare` puts saved runs (`--json`) side by side.

```text
ductus bench [OPTIONS]
       ductus bench <COMMAND>
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--for <DURATION>` | How long each timed scenario (MLLP, HTTP, transforms) measures for, after a second's warm-up, in whole seconds from `1s` to `10m`. Fan-out, file and memory run a set amount of work instead. | `2s` |  |
| `--quick` | One pass instead of three: quicker, and the numbers come without their range. |  |  |
| `--json` | As JSON (the machine, the database, each scenario's numbers and the advice), to keep or compare with another machine's. |  |  |
| `--yes` | Bench although an engine is running on this database (both are slower meanwhile; its data is still never touched). |  |  |
| `--budget` | Instead of the scenarios, the cost budget Ductus's CI holds every change to: an engine with 1,001 interfaces started (timed), idle for a minute (its statements to the database, rows written, CPU, tasks, threads, memory), then 100 strict messages one at a time (rows and statements per message), and the binary's size, each against the limit set for it in this version. Exits with an error when one is over, naming it and the statements counted. About 80 s. |  |  |
| `--database-url <DATABASE_URL>` | The database to bench, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`. |  | `DUCTUS_DATABASE_URL` |
| `--database-connections <DATABASE_CONNECTIONS>` | The most connections the bench's engine opens to the database, as `ductus run --database-connections` (the same variable): an engine run with fewer is benched with fewer. Its lock and the bench's measuring take two more. `--budget` keeps its own, the one its limits are set for. | `32` | `DUCTUS_DATABASE_CONNECTIONS` |

## `ductus bench compare`

Put saved runs of `ductus bench --json` side by side (two machines, two instance types, a database near and far, two versions): each number is its run's median, matched by scenario and number, and with two runs the last column is the second's over the first's where their ranges don't overlap (`≈` where they do: within one run's own spread).

```text
ductus bench compare [OPTIONS] <FILE> <FILE>...
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<FILE>` | Two or more files, each saved with `ductus bench --json > name.json`; each column is headed by its file's name. |  |  |

## `ductus bench interface`

Run one interface's real code on its fixtures in a loop, on as many threads as the engine would give it, with its databases and APIs mocked at a set latency, and say what it does on this machine: messages a second, each message's time (p50/p95/p99), what each destination decided, and each lookup per message. Nothing is connected, stored or sent, and no database is needed. Mocked lookups answer no rows unless given some (`--rows`): code that takes another path then (a quarantine, say) is counted and said. With `--real`, the environment's own databases and APIs answer instead (never production's). A respond-mode HTTP interface is run on requests (each fixture a body, or a `*.request.json`), its answers counted by HTTP status.

```text
ductus bench interface [OPTIONS] <INTERFACE>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The interface: its name, or a file or folder inside its folder. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--file <FILE>` | A file to run instead of its `fixtures/` (repeat for more), split into records as its source would (`split: records`). |  |  |
| `--threads <THREADS>` | Threads, each with its own JavaScript engine. Default: what the engine gives it (one in the shared pool or without an ordering key; `workers` when dedicated, up to its lanes). |  |  |
| `--for <DURATION>` | How long to measure for, after a second's warm-up, in whole seconds from `1s` to `10m`. | `5s` |  |
| `--count <COUNT>` | Run this many messages (after the warm-up) instead of for `--for`. |  |  |
| `--mock <KIND|NAME=LATENCY>` | A lookup's latency, by kind (`db`, `api`, `fetch`) or by resources.yaml name, which wins over its kind: `--mock db=5ms --mock empi=120ms`. Default: `db=5ms`, `api=40ms`, `fetch=40ms`. |  |  |
| `--rows <NAME=FILE>` | What a mocked resource answers, from a JSON file: a database's rows (an array of objects), or an API's body: `--rows provider_db=rows.json`. Default: no rows; `{}`. |  |  |
| `--real` | Use the environment's real databases and APIs (resources.yaml for `--env`) instead of mocks, as the engine would: its reads and its writes are made, at the rate the code runs, so a test environment's systems get the load. For when the mocks' latency is a guess and the real one matters. Refused for a production environment (`prod`, `production`, `prd`, `live`, and `prod-…`). Asks first, naming the environment; `--yes` to run without asking (a script). Default: mocks. |  |  |
| `--yes` | With `--real`: don't ask first. |  |  |
| `--peak <PER_SECOND>` | The interface's busiest rate, messages a second: the report says what share of what it does here that is, and when it's more, the threads and config it would take. Default: 150 (a busy feed's peak), said as such. |  |  |
| `--json` | As JSON: the machine, the mocks, every number and the verdict's sentences. |  |  |
| `--root <ROOT>` | The project folder: the one with `interfaces/` and ductus.yaml. | `.` | `DUCTUS_PROJECT` |
| `--env <ENV>` | The environment whose variables and secrets the code reads (and with `--real`, whose databases and APIs answer). | `dev` | `DUCTUS_ENV` |

