# High availability and lanes

What keeps interfaces running through a restart, an upgrade, a dead server or a database
failover, and how the work inside an interface is spread so one slow patient or one bad message
doesn't hold up the rest. Read the first section before you plan a second server: Ductus runs
**one engine per interface**; a standby server **takes over by itself** in the official build
(`ductus run --standby`), and is started by hand in the community edition; the official build's
**clusters** (`ductus run --cluster`) share an interface's lanes between engines.

## What protects what

| Event | What happens | Senders see |
|---|---|---|
| A restart (Linux) | systemd keeps the listening sockets across it | nothing refused; ~0.2–0.3 s wait for an ACK ([measured](../nuances/upgrades.md#on-linux-a-restart-refuses-no-connection-senders-wait-for-it-level-2)) |
| A crash (Linux) | systemd restarts it after 5 s, with the same sockets | nothing refused; ~5 s wait |
| The engine hangs (any service) | the service ends it after 30 s silent and starts it again, as after a crash ([nuance](../nuances/engines.md#a-hung-engine-is-ended-after-30-s-and-started-again-level-3)); the next start alerts `hung`, and a third hang within 10 minutes leaves it stopped for a person ([what a hang leaves](../nuances/engines.md#a-hang-leaves-a-report-and-a-third-within-10-minutes-leaves-the-service-stopped-level-3)) | nothing refused; a wait of 20–46 s (Linux), 21–31 s (Windows) |
| A project deploy (any system) | `ductus reload` / `systemctl reload`: in place, only the changed interfaces take the change ([applying the folder](deployments.md#applying-the-folder-ductus-reload)) | nothing refused; the changed interfaces' sending pauses for milliseconds, the others' not at all |
| An upgrade, or a change only a start reads (Linux) | `systemctl reload`: the new engine starts beside the old one and takes over | nothing refused; sending paused ~35 ms (1 interface) to ~0.6 s (1,001) ([measured](../nuances/upgrades.md#systemctl-reload-hands-over-receiving-never-stops-sending-pauses-briefly-level-2)) |
| A restart (Windows) | the service stops and starts | a short gap: 0 refused, a few connections dropped, longest wait for an ACK ~0.7 s ([measured](../nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)) |
| A crash (Windows) | the service starts the engine again after 1 s, with the same sockets | nothing refused; ~1.4 s wait ([measured](../nuances/windows.md#an-engine-that-crashes-is-started-again-by-the-service-level-2)) |
| An upgrade, or a change only a start reads (Windows) | the MSI, `ductus reload`: the new engine starts beside the old one and takes over | nothing refused ([measured](../nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)); only the upgrade from 0.9 stops the service |
| The database restarts or fails over | sending, file pickup and schedules pause; receiving goes on; the engine reconnects and catches up | nothing, as long as the database takes writes ([nuance](../nuances/engines.md#losing-the-database-connection-pauses-sending-not-receiving-level-3)) |
| A receiver is down | its destination retries, in order, until it's back; other destinations carry on | nothing |
| The engine's server dies | with a standby (official build): it takes over, at once after a crash and within ~25 s when the host vanished ([below](#a-standby-that-takes-over-by-itself-official-build)); without: nothing runs until an engine is started on another server | refused until the standby runs |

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
Two engines on one interface would both send each message, and one patient's order would break. (The
official build's [clusters](#a-cluster-engines-that-share-interfaces-official-build) share an
interface between engines, each lane read by one of them.)

The Overview's **other engines on this database** card, and `GET /api/v1/engine` `others`, list
them. A refused start is in the audit log (`engine.refused`).

The exception is an HTTP source in `respond` mode: it has no queue, so several engines can answer
it behind your load balancer.

## A standby that takes over by itself (official build)

Run the engine on two servers (or more), with the same project, database and environment, each
with `--standby` (`DUCTUS_STANDBY=1` in ductus.env). The first to start finds nothing running its
environment and runs as any engine does; the others wait. When the running engine ends, a waiting
one starts and takes its interfaces over:

- **A crash, a `kill -9`, a stop**: at once (its database lock goes with its process). Measured
  with one interface on one machine (the official build's `demo-failover.sh`): the standby was
  running 0.26 s after the `kill -9`, and had sent the 50 messages that were waiting 0.37 s after
  it. A larger project takes as long as its start.
- **A host that vanished** (powered off, network gone): within about 25 s, when the database's
  keepalive probes notice (the same window as by hand), then as fast.
- **The engine that ended**, started again by its service manager, finds the interfaces run and
  waits in turn: the pair swaps roles, nobody intervenes.
- **A handover** on the running server (an upgrade, `systemctl reload`) doesn't wake the standby
  for good: the old engine passes the interfaces to the new one in one statement, and the standby
  waits on the new one.

```text
$ ductus run --standby --env failover-demo
INFO ductus_runtime::standby: standby: waiting until nothing runs this environment (no API or listener until then) environment=failover-demo
INFO ductus_enterprise: standby: waiting for the engine running this environment to end engines=["18f1ee868b687104-546a"]
INFO ductus_enterprise: standby: the running engine ended engine=18f1ee868b687104-546a
INFO ductus_runtime::standby: standby: starting, to take over environment failover-demo
```

**While it waits, a standby runs nothing**: no interface, no listener, no REST API, and it asks
the database nothing (it waits on the running engine's lock, which Postgres hands over the moment
that engine's session ends). So a load balancer that checks a listener's port sends only to the
running engine. The Overview's **other engines on this database** card, `GET /api/v1/engine`
`others` (`standby: true`) and `ductus upgrade --check` list it.

**What it starts with** is what the project, the release and the settings are when it takes over,
read then, as any start reads them: deploy to both servers in folder mode; in release mode the
standby runs the release deployed to its environment. Check the standby's copy with `ductus
validate` on it: a project it can't load is found when it takes over
([nuance](../nuances/engines.md#a-standby-reads-its-project-when-it-takes-over-not-when-it-starts-level-3)).

**Senders** follow through the site's virtual IP or DNS name (keepalived, a cloud load balancer,
a Kubernetes Service): Ductus doesn't move addresses. With a load balancer that health-checks the
listener's port, nothing else is needed. One that can call HTTP should check `GET /api/v1/ready`
instead (1.2.6, no token): 200 once the engine has started and holds its interfaces, 503 with why
(`starting`, `stopping`, `draining`, `drained`, `cut off from the database`) otherwise, so traffic
leaves an engine as it begins to stop or drain, not after its port closes. `GET /api/v1/health`
answers whenever the process does: use it to tell whether the engine is alive (Kubernetes'
liveness probe), `ready` to tell whether to send to it (its readiness probe).

**Two engines never send for the same interface:**

- An engine cut off from the database pauses sending within ~2 s (its lock check), long before a
  standby can take over (~25 s after a host vanishes).
- **The fence**, for what that can't cover (a frozen VM that wakes and sends before its check
  notices): each status an engine saves checks it still runs that interface, in the same
  statement. An engine another took over from stops at its first save, saying so, and goes back to
  waiting. At most the messages it had in hand are sent twice, which [at least
  once](../nuances/engines.md#an-engine-cut-off-by-a-frozen-vm-sends-what-it-had-in-hand-once-more-level-4)
  allows; the receiving end's dedupe, or the link's ids, take care of them.

**Licensing:** in production (`--env prod`), a license that includes `failover`
([editions and license files](license.md)); one that ends keeps the standby standing by (nothing
stops messages), with a warning. Other environments need none, so test the switch freely. The
community edition refuses `--standby` and runs the standby below.

**Under systemd and the Windows service** (1.2.10): put `DUCTUS_STANDBY=1` in the service's
`ductus.env` (`/etc/ductus/ductus.env`, `C:\ProgramData\Ductus\ductus.env`) on every server of
the pair. A waiting standby is a started service:

- **It says so.** `systemctl start ductus` returns at once and `systemctl status ductus` shows
  `Status: "standing by: takes environment prod over when the engine running it ends"`; on Windows
  the service is Running, and Event Log 1008 says it stands by. Nothing listens meanwhile.
- **It stops at once** (`systemctl stop`, `Stop-Service`, a shutdown): measured 0.04 s on Windows.
- **An upgrade reaches it** like any engine. The package's `systemctl reload ductus`, the Windows
  installer, `ductus handover` and `ductus reload` start a new standby on the binary and
  `ductus.env` installed now beside it; once that one stands by, it's the service's (systemd's
  `MAINPID`, the Windows service's launcher) and the old one ends. Nothing was running, so nothing
  pauses. `ductus reload --in-place-only` answers that there's nothing to apply in place.
- **A standby that took over is an engine**: its upgrade is the ordinary handover. The engine
  started by that handover reads who it replaces first: a standby, and it stands by in its place;
  a running engine, and it takes over as any new engine does.

Measured with the official build (`demo-failover.sh` on Linux with a stand-in for systemd's
notify socket, `demo-failover-windows.ps1` under the Windows service's launcher): the reload
replaced the waiting standby in under 0.1 s; then the running engine was killed and the new
standby took over, its 30 waiting messages sent 0.27 s after the kill (Linux), ready 0.52 s
after it (Windows).

```text
$ ductus reload --control /run/ductus/control --with-environment
a standby runs no interface: the reload starts a new standby, which reads the settings and binary as they are now
started /usr/bin/ductus (pid 1357): it stands by in this one's place once it has read its settings
handed over to ductus 0.9.0 (pid 1357): it stands by in this one's place
```

**Not yet:** a standby that's loaded and ready before it takes over (it starts then: a quarter of
a second for one interface, measured above, more for a large project).

## A cluster: engines that share interfaces (official build)

A standby waits while one engine does the work. A **cluster** shares it: start the engine on two
servers or more with the same project, database and environment, each with `--cluster NAME`
(`DUCTUS_CLUSTER=east` in ductus.env). Every member runs every interface (of its pool, if you
give interfaces pools: [below](#pools-and-roles-machines-of-its-own-for-a-feed-separate-tiers)):

- **Every member listens and stores** what it receives, so senders (through your load balancer)
  may connect to any of them. A Ductus engine sending over the link needs no load balancer: its
  destination names one member as `host` and the others in
  [`standby`](../configure/link.md#a-standby-receiver-standby), and moves to the next when one
  ends.
- **Each lane is read by one member**: an interface's lanes (`ordering.partitions`) are shared out,
  so a patient's messages are sent in order by one member, whichever member stored them. A
  message stored on a member that doesn't read its lane wakes the member that does, over the
  database (`NOTIFY`); measured below
  ([nuance](../nuances/engines.md#in-a-cluster-a-message-stored-on-one-member-may-be-sent-by-another-level-2)).
- **When a member ends**, the others read its lanes at once (a crash, a `kill -9`, a stop; within
  ~25 s when its host vanished, as for a standby). Measured below.
- **When a member starts** (a new server, or one back after a restart), lanes move to it until
  the members read about as many each. A lane moves only once the member reading it has saved
  what it had in hand: never read by two at once
  ([nuance](../nuances/engines.md#a-lane-moves-only-once-its-member-saved-what-it-had-in-hand-level-4)).
- **File pickup and schedules** run on one member, the one listed as running the interface; when
  it ends, another takes them
  ([nuance](../nuances/engines.md#file-pickup-and-schedules-run-on-one-member-of-a-cluster-level-3)).

```text
$ ductus run --cluster east --env prod
INFO ductus_runtime::cluster: joined the cluster cluster=east
INFO ductus_enterprise::cluster: coordinating the cluster: this engine decides which member reads which lane cluster=east
INFO ductus_runtime::cluster: this engine's lanes changed interface=adt takes=[0, 1, 2, 3, 4, 5, 6, 7] gives_up=[]
```

**Who decides:** one member, the cluster's coordinator, leases the lanes; the others wait to take
that role, asking the database nothing (as a standby waits). It plans when a member starts or
ends, and when the members' load reports show a busy worker (below). The Overview's **Cluster**
card lists every member, the engine you're looking at first: its host, version and start, the
interfaces it runs (whether or not it holds their owner row), how many lanes it reads, its role
and its pools. A delivering member that reads no lane yet says so ("reads no lane yet": it just
joined, or the coordinator hasn't leased it any). `GET /api/v1/engine` gives the same (`cluster`
and `lanes`, and each of `others` with the same `cluster`); engines outside the cluster stay under
**other engines on this database**. The table `lane_leases` says who reads each lane
([schema](../schema.md)).

**Measured** (the official build's `demo-cluster.sh`, two members on one machine, one interface of
8 lanes, 800 messages in through both members' listeners): from the ACK to the send, the 400 messages read by the other member took 12–14 ms on average (p95 26–31 ms) and the 400 read where they were stored 12–13 ms (p95 23–27 ms), over two runs: the wake costs about a millisecond. A member killed with
60 messages waiting in its lanes: the other member read all 8 lanes 0.05–0.07 s after the kill, and sent the 60 about 1 s after (the receiver had been down: the member waited out its retry back-off before sending, see [retries](../configure/delivery.md#failures-retry)). Lanes moving back to a member that started again
while 600 messages flowed lost none and kept every patient's order.

**Pauses hold on every member.** A destination paused or resumed on one member (by a person, the
API, or the destination's own [`hold_after`](../configure/destinations.md#when-the-receiver-is-down-fallback-and-hold_after)),
or one of its keys, is told to the others over the cluster's channel, and each reads the pauses
again and holds or sends: in `demo-cluster.sh`, the other member said *paused* 0.05 s after the
pause, sent none of 40 messages stored while it lasted, and all 40 after the resume. A member
whose listening connection dropped meanwhile reads the pauses again when it's back.

**Lanes move by load, not only by count.** What a busy interface runs out of first is a
destination's worker: it sends one message at a time, for every lane of its slot its member reads
(a shared interface has one per destination; one with `isolation: dedicated` has `workers:`). So each member times
how long its workers spend on each lane's messages (handling them: not waiting out a retry, a rate
limit or a pause) and, every 10 s it did any work, tells the cluster. The coordinator uses it
twice:

- **Which lanes move** when the counts say some should (a member started or ended): those that
  leave the workers on each side closest to even, not simply the newest.
- **A busy worker gives a lane away.** While a worker is at least half busy, one of its lanes moves
  to another member, or swaps with one of that member's lanes so the counts stay even, when that
  lowers the busiest worker involved by 10 points or more. A lane moves this way at most once a
  minute, and below half busy nothing moves at all: moving costs a lane a short pause while its
  worker saves and lets go, and buys little when messages rarely wait for one another
  ([nuance](../nuances/engines.md#in-a-cluster-lanes-move-while-messages-flow-level-3)).

```text
INFO ductus_enterprise::cluster: lanes move to even out their workers' load interface=adt lanes=[2, 7] from=… to=… busiest_before=89% busiest_after=46%
```

**A lane that keeps its worker busy on its own** (80% or more) can't be helped by moving it, and
isn't split: a lane is how a patient's messages keep their order. The coordinator says so, once in
ten minutes per lane, and moves nothing for it
([nuance](../nuances/engines.md#a-lane-that-keeps-its-worker-busy-on-its-own-isnt-split-level-3)):

```text
WARN ductus_enterprise::cluster: one lane keeps its worker busy on its own: moving it wouldn't help, and a lane isn't split (its keys keep their order); a few keys carry most of the interface's messages, or its code or receiver is slow interface=adt lane=5 reader=… busy=92%
```

What to do then is what you'd do with one engine: more lanes (`ordering.partitions`) spread keys
thinner, `isolation: dedicated` with more `workers:` gives a member's lanes more workers, and a faster receiver or code makes
each message take less. A single key (one patient) can't be spread at all. To see which keys
fill the lane and which member reads it, open the interface's
[traffic](monitoring.md#where-messages-arrive-traffic) (`ductus hotspots adt --traffic`): per
lane, per key, and messages per member by the lanes each reads.

**Measured, by load** (the official build's `demo-rebalance.sh`, two members on one machine, one
interface of 8 lanes, a receiver taking 10 ms a message): two patients whose lanes one member read, 20 messages a second each, kept its worker about 70% busy (the other member's idle); the coordinator swapped one of those lanes for one of the other member's 8.5–8.9 s after the traffic started (its first report: busiest worker 65–74% → 33–37%), and from the ACK to the send messages took 26–28 ms on average (p95 41–43 ms) before the swap and 15–16 ms (p95 17–18 ms) after, over six runs. One patient at 70 a second kept its lane's worker 82–84% busy: said within 20 s, nothing moved. Every message sent, each patient's in order.

### Pools and roles: machines of its own for a feed, separate tiers

**Pools** keep interfaces on the members you choose. Give an interface
[`pool: epic`](../reference/config/interface.md#pool) in its interface.yaml, and start the members that should run it with `--pool epic` (`DUCTUS_POOL=epic`):
only they listen for it, store what it receives and read its lanes; members of other pools never
touch it. Interfaces without `pool:` are in the pool `default`, which members started without
`--pool` run. A member may run several (`--pool epic,default`). Use one for:

- a busy or critical feed that must never wait behind others (an ADT feed beside nightly batch
  files): its own members, so another interface's code or receiver can't slow it;
- a feed that needs what only some hosts have (the VPN to one vendor, a mounted share);
- several sites or teams on one database, each with its servers.

A route (`destinations: { b: { interface: b } }`) stores into its target on the member that
sends it, so both ends must be in one pool: `ductus validate` and the start refuse one that crosses
(DUC201). A member none of whose pools any interface names is refused at its start, with the pools
the project has. An engine outside a cluster runs every interface, whatever its pool.

**Roles** split what a member does. `--role intake` (`DUCTUS_ROLE=intake`): it listens, stores what
its interfaces receive and runs their file pickup and schedules, but reads no lane, so it sends
nothing. `--role deliver`: it reads the lanes the coordinator leases it and sends, but listens for
nothing (no listener, file pickup, schedule or respond-mode interface). The default, `both`, does
both. Separate tiers are members with roles, nothing more: intake members behind the address the
senders use (small machines, near the network edge), delivery members where your code and the
receivers run best (more CPU, near the receivers). The coordinator leases lanes only to members
that deliver, and gives an interface's file pickup and schedules only to one that takes input.

```text
$ ductus run --cluster east --pool epic --role deliver --env prod
INFO ductus_runtime::cluster: this member runs its pools' interfaces only: the cluster's members in other pools run the rest pools=epic role=Deliver runs=1 of=3
INFO ductus_runtime: this member only delivers (`--role deliver`): it listens for nothing, and reads the lanes leased to it
```

Each interface needs, in its pool, a live member that takes input and one that delivers. When
every member running an interface only takes input, what it stores waits; when every one only
delivers, nothing listens for it. The coordinator says either once in ten minutes while it lasts
([nuance](../nuances/engines.md#a-pool-or-role-with-no-live-member-leaves-its-interfaces-waiting-level-3)):

```text
WARN ductus_enterprise::cluster: no live member of the cluster delivers this interface: those that run it were all started with `--role intake`, so what they store waits; start a member with `--role deliver` (or `both`) in its pool interface=adt
```

**Measured** (the official build's `demo-pools.sh`, three members on one machine: one with
`--role intake --pool epic,default` listening for two interfaces of 8 lanes, one `--role deliver
--pool epic`, one `--role deliver`; 400 messages into each through the intake member): every
lane read by its pool's delivery member and none by the intake member; from the ACK to the send
13–17 ms on average (p95 26–37 ms) for the `epic` interface and 16–19 ms (p95 36–42 ms) for the
other, over three runs, every message woken on another member (the cluster's own wake costs
about a millisecond, above). The intake member killed: both delivery members kept their lanes and
the coordinator said nothing takes input; started again, it owned both interfaces again and the
next 200 messages were sent.

So run at least two of each kind a pool needs: a pool of one member, or one member of a role, is a
single server again. `GET /api/v1/engine` gives each member's `pools` and `role` (this engine's and
each of `others`).

**Two members never send the same lane:** a member reads only the lanes leased to it, and a lane
moves only when its holder lets go. For what that can't cover (a member cut off from the database
long enough for its lanes to go to the others, then waking), each status a member saves checks,
in the same statement, that it still reads that lane, and the member stops at its first save in
a lane that moved
([nuance](../nuances/engines.md#a-member-cut-off-from-the-database-stops-at-its-first-save-in-a-lane-that-moved-level-4)).

**Changing a cluster (a rolling upgrade):** put the new project or binary on every member, then
hand the members over one at a time (`systemctl reload` or `ductus handover`, each once the one
before it answers `GET /api/v1/ready`). Each new engine joins the cluster beside the old one; once
it is ready, the old one stops cleanly and its lanes go to the members, the new one among them.
Receiving never stops, and only the old member's lanes pause, for as long as the move takes.
Members run the old and new versions side by side until the last is handed over: a message runs
the code of the member reading its lane, so keep a change compatible across one version while it
rolls. Measured (the official build's `demo-cluster.sh`, two members on one machine, one handed
over while 600 messages flowed at 300 a second): the new engine was ready beside the old one after
0.4 s, the old one stopped in 10 ms, and all 600 were sent, each patient's in order. Changes in place
(a deploy through the API, `--in-place-only`) are refused on a member. A
change of an interface's `ordering` can't roll: stop every member, then start them (a member that
would read lanes the others don't know is refused while they run)
([nuance](../nuances/engines.md#a-clusters-members-change-one-at-a-time-by-a-handover-level-3)).

**Licensing:** in production, a license that includes `clustering`; one that ends lets the
cluster go on (nothing stops messages), with a warning. Other environments need none. The
community edition refuses `--cluster`.

**When to use which:** a standby when one server carries the load and you want another to step in;
a cluster when you want the servers to share the work too, or to add one without stopping
anything. The database still stores every message: a cluster spreads sending (your interfaces'
code, the receivers' round trips), not storing ([the database is the single point to
protect](#the-database-is-the-single-point-to-protect)).

**Not yet:** counts of the busiest keys (1.2.7: today the warning names the lane, not the key).

## A standby server started by hand (community edition)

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
   Another Ductus engine sending over the link needs neither: its destination lists this server
   in [`standby`](../configure/link.md#a-standby-receiver-standby) and moves to it by itself.
4. It sends what was waiting, in order, then everything new.

Practice it: start the standby against a test database with the same project, and time the
switch. Where the standby server fits with a standby database and a second site, and what each
costs: [reference architectures](reference-architectures.md#4-redundant-a-standby-engine-server-and-a-standby-database).

In the official build, `--standby` does this by itself (above), with a fence against the split
network a person guards against here.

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
- **Kubernetes**: the [Helm chart](../install/kubernetes.md)'s cluster rolls a new image one pod at
  a time: a new pod joins the cluster and is ready before an old one stops, so receiving goes on
  and sending pauses only on the old pod's lanes ([measured](../install/kubernetes.md#upgrading-a-new-image)).
  One engine there is replaced (Recreate), a gap of one start.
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
