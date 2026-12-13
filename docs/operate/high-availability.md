# High availability and lanes

What keeps interfaces running through a restart, an upgrade, a dead server or a database
failover, and how the work inside an interface is spread so one slow patient or one bad message
doesn't hold up the rest. Read the first section before you plan a second server: what Ductus
does today is **one engine per interface, a standby you start**, and no automatic failover yet.

## What protects what

| Event | What happens | Senders see |
|---|---|---|
| A restart (Linux) | systemd keeps the listening sockets across it | nothing refused; ~0.2–0.3 s wait for an ACK ([measured](../nuances/upgrades.md#on-linux-a-restart-refuses-no-connection-senders-wait-for-it-level-2)) |
| A crash (Linux) | systemd restarts it after 5 s, with the same sockets | nothing refused; ~5 s wait |
| A project deploy (any system) | `ductus reload` / `systemctl reload`: in place, only the changed interfaces take the change ([applying the folder](deployments.md#applying-the-folder-ductus-reload)) | nothing refused; the changed interfaces' sending pauses for milliseconds, the others' not at all |
| An upgrade, or a change only a start reads (Linux) | `systemctl reload`: the new engine starts beside the old one and takes over | nothing refused; sending paused ~35 ms (1 interface) to ~0.6 s (1,001) ([measured](../nuances/upgrades.md#systemctl-reload-hands-over-receiving-never-stops-sending-pauses-briefly-level-2)) |
| A restart (Windows) | the service stops and starts | a short gap: 0 refused, a few connections dropped, longest wait for an ACK ~0.7 s ([measured](../nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)) |
| A crash (Windows) | the service starts the engine again after 1 s, with the same sockets | nothing refused; ~1.4 s wait ([measured](../nuances/windows.md#an-engine-that-crashes-is-started-again-by-the-service-level-2)) |
| An upgrade, or a change only a start reads (Windows) | the MSI, `ductus reload`: the new engine starts beside the old one and takes over | nothing refused ([measured](../nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)); only the upgrade from 0.9 stops the service |
| The database restarts or fails over | sending, file pickup and schedules pause; receiving goes on; the engine reconnects and catches up | nothing, as long as the database takes writes ([nuance](../nuances/engines.md#losing-the-database-connection-pauses-sending-not-receiving-level-3)) |
| A receiver is down | its destination retries, in order, until it's back; other destinations carry on | nothing |
| The engine's server dies | nothing runs until an engine is started on another server | refused until then |

Nothing acknowledged is lost in any of these: a message is stored in the database before its
sender gets the ACK, and stays until every destination has finished with it. What a *sender*
experiences is the column on the right; senders resend by themselves when refused, as MLLP
senders do.

## One engine per interface

Several engines can share one database, each running **different** interfaces: that's how you
spread a large project over servers (feeds on one, APIs on another). **An interface runs on one
engine at a time**: an engine started with an interface another live engine is running refuses
to start, exit 3, naming the other engine's host and pid
([nuance](../nuances/engines.md#an-interface-runs-on-one-engine-at-a-time-a-second-one-is-refused-level-2)).
Two engines on one interface would both send each message, and one patient's order would break.

The Overview's **other engines on this database** card, and `GET /api/v1/engine` `others`, list
them. A refused start is in the audit log (`engine.refused`).

The exception is an HTTP source in `respond` mode: it has no queue, so several engines can answer
it behind your load balancer.

## A standby server (disaster recovery)

Keep a second server installed and configured with the same project and database, **with the
service stopped**. When the first server is gone:

1. Make sure the first engine is really down (or its server is): if it's alive and cut off from
   you but not from the database, two engines would fight, and the second is refused anyway.
2. Start the standby's service. It claims the interfaces as soon as the first engine's database
   session is gone: **at once** if the process ended (a crash, `kill -9`: measured 0.3 s), **within
   about 25 s** if the whole host vanished (the database's keepalive probes notice)
   ([nuance](../nuances/engines.md#a-dead-engines-interfaces-are-free-at-once-a-vanished-hosts-within-25-s-level-3)).
3. Point senders at it: a DNS name or a virtual IP that moves, so nobody reconfigures an EHR
   during an outage. Its `allow:` lists and certificates must cover the names senders use.
4. It sends what was waiting, in order, then everything new.

Practice it: start the standby against a test database with the same project, and time the
switch. Where the standby server fits with a standby database and a second site, and what each
costs: [reference architectures](reference-architectures.md#4-redundant-a-standby-engine-server-and-a-standby-database).

**Not yet: a standby that takes over by itself.** An automatic failover, where a waiting engine
claims a dead one's interfaces with nobody starting it, is planned with clustering (v1.2).
Until then the switch is a person's (or your cluster manager's) decision, on purpose: a split
network that started a second engine automatically could make the duplicates the one-owner rule
prevents.

## The database is the single point to protect

Everything the engine knows is in Postgres: the messages, the queues, the audit log, the people.
**Its availability is the engine's**, so it needs what your DBA gives any critical database:

- **Backups** with point-in-time recovery (pgBackRest or WAL archiving). The engine needs no cron
  job of its own ([backups](../install/postgres.md#backups-are-the-dbas)).
- **A replica to fail over to.** The engine reconnects after a failover by itself (measured: its
  first message stored on the promoted standby 0.06 s after the promotion). With asynchronous
  replication, messages acknowledged in the last moments before the failover can be missing on the
  replica: if no acknowledged message may be lost, the DBA's answer is synchronous replication to
  the standby, which every strict ACK then waits for
  ([its cost, measured](reference-architectures.md#4-redundant-a-standby-engine-server-and-a-standby-database)).
- **A direct connection, or a pooler in session mode**: PgBouncer in transaction mode can't hold
  the engine's lock ([nuance](../nuances/engines.md#pgbouncer-in-transaction-mode-cant-hold-the-engines-lock-level-3)).

## Deploying and upgrading without a gap

- **A project change, everywhere**: `ductus reload` (`systemctl reload ductus`, `SIGHUP`, the
  Windows service's reload) applies it in place: only the changed interfaces take the change,
  between two messages or restarting alone, and every other interface goes on
  ([applying the folder](deployments.md#applying-the-folder-ductus-reload)). A project that
  doesn't load is refused, nothing changed.
- **Linux, and the Windows service**: what only a start reads (an upgrade's new version, ductus.yaml, resources.yaml,
  ductus.env) and `ductus handover` hand over: the new engine starts on the same listening
  sockets, takes over once it's ready, and the old one stops. Receiving never stops. A new version
  or project that can't start leaves the running one serving, and the reload says why
  ([nuance](../nuances/upgrades.md#a-new-version-or-project-that-cant-start-leaves-the-running-one-serving-level-2)).
  No drain, no maintenance window for the senders. Every start, reload and handover records what
  each interface runs, by whom and why: `sudo ductus reload -m "why"` instead of `systemctl
  reload` puts your name and reason on it ([what runs, recorded](deployments.md#who-and-why)).
- **Containers, a plain `ductus run`**: a handover runs inside the engine's own
  process: the new engine starts beside the running one on copies of the same listening sockets
  and takes over the same way, so receiving never stops and a project that can't start leaves the
  running one serving. Ask for a reload with `ductus reload` (through the API) or `SIGHUP`
  (`docker kill --signal HUP <container>`), for a handover with `ductus handover`, or deploy
  ([releases](releases.md#deploy-a-release)). The same binary runs on: a new version still
  needs a restart, a short gap, so pick a quiet moment for those
  ([nuance](../nuances/upgrades.md#without-a-control-socket-the-handover-runs-in-the-engines-own-process-level-2)).
- **Before every upgrade**: `ductus upgrade --check` with the new version, and `ductus replay`
  for what it does to real traffic ([replay](resend.md#replay-a-period-before-a-change)).

## Lanes: how an interface spreads its work

Inside an interface, each destination is its own queue. With an
[`ordering.key`](../reference/config/interface.md#orderingkey) (the MRN), the queue is split
into **lanes** by the key's hash (64 by default, `ordering.partitions`); each lane is read by one
worker at a time, so one patient's messages stay in order while different patients go in
parallel. Without a key, the whole destination is one lane: strict arrival order, one message at
a time ([order](../configure/delivery.md#order-ordering)).

What that means when you run it:

- **A message that keeps failing holds up its lane**, and the lanes its worker reads; the other
  workers' lanes go on ([nuance](../nuances/ordering.md#order-is-per-key-and-one-stuck-message-holds-up-its-key-level-3)).
  `ductus hotspots` shows which message. For receivers that refuse a message for good with errors
  that look temporary, `retry.max_attempts` quarantines it so its lane moves.
- **More workers help only with a key**, and only up to the number of lanes: up to about the
  number of cores for busy code, past it for a slow receiver (each waits on its own connection);
  they need `isolation: dedicated` ([dedicated threads](../configure/delivery.md#dedicated-threads-and-connections)).
- **One hot patient** (a batch load sent as one patient's updates) goes as fast as one worker,
  whatever the number of workers: that's what order per patient costs.
- **Change `partitions` (or the key) whenever you need to**, by a restart or a handover: new
  messages go to new lanes, the waiting ones are sent first, and a patient's new messages wait
  behind their older ones until those are sent
  ([nuance](../nuances/ordering.md#after-a-change-of-ordering-new-messages-of-a-key-wait-for-its-older-ones-level-4)).
- **Several destinations are independent**: one receiver down holds up only its own queue
  ([nuance](../nuances/destinations.md#one-destination-down-holds-up-only-itself-level-2)).
