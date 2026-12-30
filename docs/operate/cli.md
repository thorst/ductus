# The CLI day to day

Everything the console does, the `ductus` command does from a terminal, for runbooks, scripts
and the moments you're already on the server. Every command's options are in the
[command-line reference](../reference/cli/index.md); this page is which one to reach for, and
what it tells you. The outputs below are from a real engine.

## Which engine, as whom

Commands that act on the running engine talk to its REST API (`--api`, `DUCTUS_API_URL`,
`http://127.0.0.1:7700` by default) with a token (`--token`, `DUCTUS_API_TOKEN`). Commands that
read the database directly need its URL (`DUCTUS_DATABASE_URL`). On the server, the service's
environment file already has the URL; give the token yourself:

```text
$ ductus token create ops-probe --role operator --permission payloads
dux_12b318581a5c9072d1603a927b0fd7c869aea43730050f668b48a94597568401
token `ops-probe` (operator) created. This is the only time it's shown: keep it in a secret store.
Use it as `Authorization: Bearer <token>`, or DUCTUS_API_TOKEN for `ductus drain`.
```

- **One token per person or tool**, named after it (`ops-desk`, `monitoring`, `ci`): every
  action made with it is in the audit log under that name, and revoking one
  (`ductus token revoke ops-desk`) stops only it.
- **The smallest role that does the job**: `viewer` for status, hotspots and metrics; `operator`
  to pause, resend, drain. A token reads payloads only with `--permission payloads`.
- `ductus token create` and `ductus user` work on the database directly (that's how the first
  admin is made), so they need `DUCTUS_DATABASE_URL`, not a token.

| Command | Does | Needs |
|---|---|---|
| `ductus status` | Counts by interface and status; with a token, health | database; token for health |
| `ductus pause` / `resume` | Pause or resume one destination (`--key`: one ordering key of it) | operator token (`--key`: with `payloads`) |
| `ductus resend` | Send a period again to one destination: what it quarantined, didn't get, or everything; counts first | operator token (`--key`: with `payloads`) |
| `ductus hotspots` | Where a backlog sits, and why; `--traffic`: where an interface's messages arrive | viewer token |
| `ductus drain` / `resume` | Stop taking messages, deliver what's stored | operator token |
| `ductus alerts` | What's open; `alerts test` sends a test notification | viewer token; the project for `test` |
| `ductus retention` | Retention per interface, changes, confirmations | viewer token; operator to `confirm` |
| `ductus doctor` | Every connection the project needs, checked from here; the database's settings | the project |
| `ductus bench` | What this machine and its database do: messages a second, fan-out, files, respond mode, memory ([measuring](bench.md)) | database, with `CREATE` |
| `ductus audit export` | The audit log, as JSON lines | database |
| `ductus user`, `token` | Accounts and tokens | database |
| `ductus export` / `import` | The database without its messages, to a file and into a new database ([moving an engine](moving.md)) | database, `DUCTUS_SECRET_KEY` |

## How things are: `ductus status`

```text
$ ductus status
adt-in               sent         300

by destination:
adt-in → archive     sent         300
adt-in → lab         sent         300

health:
adt-in               ok, received 3s ago
  → archive          ok, sent 3s ago
  → lab              ok, sent 3s ago
```

The counts come from the database, so they work while the engine is down (on the server, after
a crash, to see what's waiting). The **health** lines come from the running engine and need a
token: each interface and destination in the words the console uses. When something's wrong it
says what and how much:

```text
health:
adt-in               ok, received 1 min ago
  → archive          ok, sent 1 min ago
  → lab              stalled: nothing sent for 1 min, 30 waiting; retrying: Connection refused (os error 111)
```

## Pause and resume a destination

For a receiver's planned downtime (an upgrade, a weekend cut-over), pause its destination
**before** it goes down: nothing is sent or retried, messages keep arriving and wait in order,
and a paused destination never alerts ([nuance](../nuances/destinations.md#pausing-a-destination-at-once-no-questions-and-it-holds-level-2)).

```text
$ ductus pause adt-in lab
`adt-in` destination `lab` paused by ops-probe at 2026-10-31 06:34: nothing is sent until `ductus resume adt-in lab` (0 waiting)
no reason yet: add one when you can with `ductus pause adt-in lab --reason "..."`
$ ductus pause adt-in lab --reason "lab system upgrade until 14:00, ticket CHG0042"
`adt-in` destination `lab` paused by ops-probe at 2026-10-31 06:34: nothing is sent until `ductus resume adt-in lab` (0 waiting)
reason: lab system upgrade until 14:00, ticket CHG0042
```

- **Act first, explain after**: in an incident, pause without a reason and add it when you can.
  The reason shows on the destination's card, in `status` and in the audit log, so the next shift
  knows why and until when.
- **The interface keeps receiving**: senders get their ACKs as usual. Only this destination
  waits; the interface's other destinations carry on.
- **Resume** sends the backlog in order:

```text
$ ductus resume adt-in lab
`adt-in` destination `lab` resumed (paused since 2026-10-31 06:34): sending 80 waiting, in order
```

**When not to pause:** for an unplanned outage you haven't seen yet, nothing is needed: the
destination retries by itself and sends everything when the receiver is back. A pause is for
when you *know* it's down and want it quiet.

### Pause one key

When one patient or one order needs sorting out at the receiver (a merge, a wrong order), hold
just that key for the destination with `--key`: the value the interface's `ordering.key` reads,
such as the MRN. Every other key goes on, and resuming sends what was held first, in order
([nuance](../nuances/destinations.md#pausing-one-key-that-patient-waits-in-order-and-everyone-else-goes-on-level-3)).

```text
$ ductus pause adt-in lab --key 102001 --reason "merging MRN 102001 into 102044 at the lab, CHG0057"
`adt-in` destination `lab` key `102001` paused: its messages are held, to be sent in order when it's resumed, until `ductus resume adt-in lab --key 102001`; other keys go on
reason: merging MRN 102001 into 102044 at the lab, CHG0057
$ ductus resume adt-in lab --key 102001
`adt-in` destination `lab` key `102001` resumed (paused since 2026-12-15 01:12): sending the 3 it held first, in order
```

- `--until 2h` (or a time, `2026-12-15T06:00:00Z`) ends the pause by itself, within 30 seconds.
- `--quarantine` quarantines the key's messages instead, for someone to resend, edit or dismiss
  one by one.
- The destination's page lists its paused keys and what each holds, with a button to resume;
  `ductus status` says how many keys each destination has paused (not which).
- It needs `ordering.key`: without one, the whole interface is one key; pause the destination.
- It takes an operator token with the `payloads` permission: a key is usually a patient
  identifier. The engine's log and the interface's history say only that a key was paused; the
  audit log has which, and why.

## Send a period again: `ductus resend`

A receiver lost yesterday, or a destination was just added and should get the last week: send
that period again to that one destination. The command prints what would go first, by what each
delivery was; `--dry-run` stops there.

```text
$ ductus resend resend-adt lab --since 2026-12-15T04:22:00Z --missing --dry-run
`resend-adt` destination `lab`: 50 messages to send again (missing), received 2026-12-14 23:22 to 2026-12-14 23:22: 50 filtered
nothing sent (--dry-run)
$ ductus resend resend-adt lab --since 2026-12-15T04:22:00Z --missing
`resend-adt` destination `lab`: 50 messages to send again (missing), received 2026-12-14 23:22 to 2026-12-14 23:22: 50 filtered
sent 50 messages again: each goes ahead of what waits in its lane (50 filtered)
```

(From `scripts/demo-resend.sh`: the lab took only women at first, then everyone.)

- `--quarantined` (default), `--missing` (also filtered, and messages from before the destination
  was added) or `--all` (sent too). Waiting and key-paused deliveries are never touched.
- `--until` ends the period (a time; default now); `--key` narrows it to one ordering key, with a
  `payloads` token.
- Each message goes first in its lane, so that destination's new messages wait until the period
  is through: at most 100,000 per resend
  ([nuance](../nuances/resend.md#a-period-resend-goes-ahead-of-the-destinations-new-messages-until-its-through-level-3)).
  More on each choice: [resend a period](resend.md#resend-a-period-to-one-destination).

## Where a backlog sits: `ductus hotspots`

```text
$ ductus hotspots adt-in --lanes 3
adt-in → lab: 30 waiting in 8 of 8 lanes; blocked by message 381 (key 102001, lane 1, 7 attempts, waiting 1 min): Connection refused (os error 111); all 29 behind it wait (one worker: order)
  lane   worker    waiting  first msg    key                     age attempts  last error
  1      0               6  381          102001                1 min        7  Connection refused (os error 111)
  6      0               6  388          102008                1 min        0
  0      0               3  382          102002                1 min        0
  (5 more lanes waiting: --lanes N lists more)
```

The first line is the diagnosis. Here every message waits behind message 381, which can't reach
the lab: the receiver is down, and nothing is to be done on this side. When instead the others
were sent and one lane is stuck, it says "look at this message": one message the receiver keeps
refusing with a temporary error, holding up its patient's lane
([monitoring](monitoring.md#where-a-backlog-sits-hotspots)).

`ductus hotspots <interface> --traffic` says where its latest messages *arrived* instead (1.2.7):
per lane, per worker, its busiest keys and, in a cluster, per member. `--last N` counts the latest
N messages (default 1,000, at most 10,000), `--lanes N` lists more lanes. A lane with most of the
messages means one key sends far more than the rest, and is sent one message at a time
([traffic](monitoring.md#where-messages-arrive-traffic)).

## Drain before a change

`ductus drain` stops taking new messages (MLLP listeners close, queued HTTP answers 503, file
pickup and schedules pause) and delivers everything stored. Use it before moving the engine to
another server. A change of `ordering` doesn't need it: the waiting messages are sent first
([nuance](../nuances/ordering.md#after-a-change-of-ordering-new-messages-of-a-key-wait-for-its-older-ones-level-4)).

```text
$ ductus drain --wait
not taking new messages; delivering what's stored
draining: 31 pending (adt-in)
drained
$ ductus resume
accepting: taking new messages
```

- `--stop` exits the engine once drained (the service manager then sees a clean stop).
- **Senders are refused while it drains**, on purpose: they hold their messages and resend once
  the engine takes them again ([nuance](../nuances/upgrades.md#a-stopped-service-a-failed-start-and-a-drain-refuse-connections-on-purpose-level-2)).
- **A drain isn't needed for a project deploy or an upgrade**: `ductus reload` applies a project
  change in place, and an upgrade's `systemctl reload ductus` hands over, neither refusing anything
  ([high availability](high-availability.md#deploying-and-upgrading-without-a-gap)).
- A drain finishes only when every destination has caught up, so a receiver that's down keeps it
  draining ([nuance](../nuances/drain-and-api.md#a-drain-finishes-only-when-every-destination-has-caught-up-level-4)).
  Drain mode isn't remembered across a restart.

What a drain does to each kind of interface: MLLP listeners close (a message half received when
it started is the sender's to send again: no AE is answered,
[nuance](../nuances/drain-and-api.md#draining-closes-mllp-listeners-it-doesnt-answer-ae-level-4)); respond-mode HTTP keeps answering, since
nothing waits in a queue for it ([nuance](../nuances/drain-and-api.md#respond-mode-http-keeps-answering-while-draining-level-4)); and a drain isn't
remembered across a restart: a restarted engine takes messages again
([nuance](../nuances/drain-and-api.md#drain-mode-isnt-remembered-across-a-restart-level-4)).

## Alerts

```text
$ ductus alerts
CRITICAL  adt-in → lab: stalled since 2026-10-31 06:35  [alert 3]
          stalled: nothing sent for 1 min, 30 waiting; retrying: Connection refused (os error 111)
```

What's open now. `ductus alerts test chat` sends a test notification to the `chat` channel
straight from ductus.yaml, without an engine: try every channel before going live
([alerts in practice](alerts.md)).

## Check every connection: `ductus doctor`

Run on the engine's server (where the firewall rules apply), it checks every connection the
project needs: DNS, TCP from which address, TLS and the certificate, then each system's own login.
It never sends a message to a destination.

```text
$ ductus doctor
ductus doctor · environment dev · 2026-11-26 18:50:22 -05:00
on DESKTOP-GCT6E6V · ductus 0.7.0
checked 4 connection(s) in 0.2 s: 3 ok, 1 warning(s), 0 failed

✓ engine database  localhost:5432 Postgres
    used by  the engine (DUCTUS_DATABASE_URL)
    DNS      localhost → 127.0.0.1 (0.8 ms)
    connect  127.0.0.1:5432 from 127.0.0.1 in 0.3 ms
    TLS      not verified (sslmode=prefer), and sslmode=verify-full would refuse it: the certificate is for DESKTOP-GCT6E6V.localdomain, not localhost; certificate for DESKTOP-GCT6E6V.localdomain, self-signed, valid until 2036-10-03 (3598 days)
    login    as `todd`, database `ductus_doclab`: PostgreSQL 18.6 (Ubuntu 18.6-0ubuntu0.26.04.1); TLS 1.3, not verified (sslmode=prefer): the server's certificate isn't checked
    commits  1.2 ms median of 20 (each waits for the disk): strict ingest ≈ 860 msg/s per sender connection, one commit per ACK; more connections share commits. A 1M/day ADT feed averages ~12 msg/s.
    settings Postgres 18.6 (supported until 2030-11-14), synchronous_commit on, fsync on, wal_sync_method fdatasync, shared_buffers 128 MB, effective_cache_size 4 GB, max_connections 100 (7 open now), random_page_cost 4, effective_io_concurrency 16, autovacuum on
    health   100 of 100: 103 tables and partitions, 105 indexes, 0.1 GB, nothing needs doing
  → DOC004 (tuning): shared_buffers is 128 MB, Postgres's default or less: on a database server of its own, about a quarter of its RAM is usual (a restart applies it).
  → DOC005 (tuning): effective_cache_size is 4 GB, Postgres's default: on a database server of its own, half to three quarters of its RAM is usual (it's the planner's guess and allocates nothing).
  → DOC008 (tuning): random_page_cost is 4, priced for hard disks: on SSD or NVMe, 1.1 is usual, so the planner uses indexes as readily as they deserve.

✓ MLLP destination  127.0.0.1:6670 MLLP
    used by  adt-in → lab
    address  127.0.0.1 (an address, nothing to look up)
    connect  127.0.0.1:6670 from 127.0.0.1 in 0.6 ms

✓ destination folder  ./interfaces/adt-in/out
    used by  adt-in → archive
    folder   doesn't exist yet; the engine creates it on the first message

⚠ listening port  0.0.0.0:6661 MLLP
    used by  adt-in
  ⚠ port     in use: by a running engine, or another program
  → If the engine isn't running on this server, another program holds port 6661: find it with `ss -ltnp` (Linux) or `netstat -ano` (Windows).
```

- **Run it after any network change**, a firewall request, a certificate renewal, and when a
  destination is stalled and you want to know whether the receiver is reachable at all.
- A **pass** means "can connect and log in", not "will accept your messages"
  ([nuance](../nuances/doctor.md#a-pass-means-can-connect-and-log-in-not-will-accept-your-messages-level-2)).
- The `commits` line is the store's disk: on a laptop (here) it's quick; on a server, what it
  says per sender connection is the ceiling for strict senders. A port "in use" while the engine
  runs is expected, as here.
- The `settings` line is the database's own settings, and each `DOC` code after it says what
  one means: a **warning** is a risk to messages or a start (act on it), a `(tuning)` **note** is
  Postgres's default where a server of its own is usually tuned, and leaves the check ✓
  ([nuance](../nuances/doctor.md#postgress-own-defaults-are-notes-only-risks-are-warnings-level-3),
  [every code](../reference/doctor.md)). What a change does there:
  [`ductus bench`](bench.md#the-databases-settings-ductus-doctor) before and after.
- The engine runs the certificate part of it on its own every 6 hours
  ([`doctor`](../reference/config/ductus.md#doctor) in ductus.yaml); the console's
  **Connections** page shows the last runs and has **Check now**.

- **It checks from where it runs.** DNS, routes, firewalls and the source address in a firewall
  request are this machine's: a laptop on the VPN and the engine's server can get opposite
  answers. Run it on the server ([nuance](../nuances/doctor.md#doctor-checks-from-where-it-runs-level-2)).
- **A name with several addresses** (IPv4 and IPv6, a cluster) passes when one of them works,
  with a warning: the engine may try a failing one first and be slow
  ([nuance](../nuances/doctor.md#one-working-address-is-enough-to-pass-with-a-warning-level-3)).

## Who did what: `ductus audit export`

```text
$ ductus audit export --since 2026-12-08
{"id":1,"at":"2026-12-08T18:04:54.507011Z","actor_kind":"system","actor":"engine","via":"engine","ip":null,"action":"engine.start","subject":null,"interface":null,"message":null,"outcome":"ok","detail":{"host":"DESKTOP-GCT6E6V","version":"0.9.0","instance":"18ef596b734f15aa-1725","previous":"first","environment":"dev","previous_start":null}}
{"id":2,"at":"2026-12-08T18:04:54.694211Z","actor_kind":"system","actor":"todd","via":"cli","ip":null,"action":"token.create","subject":"ops-probe","interface":null,"message":null,"outcome":"ok","detail":{"role":"operator","permissions":["payloads"]}}
{"id":3,"at":"2026-12-08T18:04:54.714772Z","actor_kind":"token","actor":"ops-probe","via":"token","ip":"127.0.0.1","action":"destination.pause","subject":"adt-in/lab","interface":"adt-in","message":null,"outcome":"ok","detail":{"reason":null}}
{"id":4,"at":"2026-12-08T18:04:54.732649Z","actor_kind":"token","actor":"ops-probe","via":"token","ip":"127.0.0.1","action":"destination.resume","subject":"adt-in/lab","interface":"adt-in","message":null,"outcome":"ok","detail":null}
4 entries
```

One JSON object per line, oldest first: for a SIEM, or an auditor's question ("who resent
messages for this patient last month?" is `--action message --interface adt-in --since …`).
Filters: `--since`, `--until`, `--actor`, `--action` (an action or a group: `message`, `user`,
`session`; several by commas, 1.3.9), `--interface` (the partitions dropped with its messages in
them too), `--message`. `--action retention,archive` is
[what was deleted, moved and locked](retention.md#the-record-what-was-deleted-moved-and-locked). The export is itself logged. Every action is listed in
[audit actions](../reference/audit.md).

## Retention

```text
$ ductus retention
adt-in                       7w
```

Each interface's retention, and, when there are any, changes in progress, shorter values waiting
for `ductus retention confirm <interface>`, and expired partitions that had to stay because they
held messages someone still needs ([retention and storage](retention.md)).

## License

```text
$ ductus license
edition: community
license: none needed (the community edition has no paid features; the official build from getductus.com runs the same engine and takes license files)
```

Which build this is and, on the official build, the license in force; `ductus license install
FILE` installs a renewed one ([editions and license files](license.md)).

## On the server: the service

| | Linux | Windows |
|---|---|---|
| Start, stop | `systemctl start\|stop ductus` | `Start-Service Ductus`, `Stop-Service Ductus` |
| Deploy a project change | `sudo ductus reload -m "why"` or `systemctl reload ductus` (in place, no gap) | `ductus reload -m "why"` from an elevated shell (in place, no gap) |
| Start a new engine without a gap (a changed setting, whatever changed) | `sudo ductus handover` | `ductus handover` from an elevated shell |
| Is it running | `systemctl status ductus` | `Get-Service Ductus` |
| Its logs | `journalctl -u ductus` | `C:\ProgramData\Ductus\logs`, the Event Log |

[Linux](../install/linux.md#start-stop-look), [Windows](../install/windows.md#start-stop-look),
[logs](logs.md).
