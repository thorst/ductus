# The Ductus link: engine to engine

**What it is.** A way for an interface on one Ductus engine to send its messages to an interface
on another Ductus engine, across a WAN, with many messages in flight at once. The sending side is
a [`ductus:` destination](../reference/config/interface.md#destinationsnameductus); the receiving
side is an interface with [`source: { link }`](../reference/config/interface.md#sourcelink) and
the engine's one [link listener](../reference/config/ductus.md#link) in ductus.yaml. The protocol
itself is open: [the Ductus link protocol](../link-protocol.md).

**Why.** MLLP sends one message and waits for its ACK before the next. Between two sites 40 ms
apart, one MLLP connection can't pass 25 messages a second, whatever either engine could do; at
100 ms, 10. The link keeps up to the receiver's window (256) of messages in flight on one
connection, each acknowledged by its id once the receiving engine has stored it, and keeps what an
interface engineer relies on from MLLP:

- **Nothing acknowledged is lost.** The receiver acknowledges a message only once it's committed
  in its own database, and the sender marks it sent only then.
- **Nothing is stored twice.** A message sent again (after a lost acknowledgement, a dropped
  connection, a crash of either engine) is recognized by its id and acknowledged as a duplicate.
- **A patient's messages arrive in order.** Messages of one lane (one ordering key) are stored by
  the receiver in the order the sender stored them.

**When to use it.** Two Ductus engines far apart (two hospitals of one system, a data center and a
cloud region) with a feed between them that MLLP's round trips hold back, or that you'd otherwise
split over many MLLP connections and lose order across. As a rule of thumb from [the
measurements](#how-fast-it-is): with 40 ms between the sites, one MLLP connection tops out near
23 messages a second and the link near 1,000 (2,700 with four workers). If the feed's busiest
hour needs more than one MLLP connection can carry at your round trip (about 1,000 divided by the
round trip in milliseconds, a second), the link is the way; below that, MLLP does the job too.

**When not.** Anything that isn't a Ductus engine: MLLP, HTTP and files stay the way to talk to
every other system, and they stay the default between engines too (nothing uses the link unless an
interface names it). Two interfaces on the *same* engine route to each other with an
[`interface:` destination](../reference/config/interface.md#destinationsnameinterface) instead: no
network at all.

## Setting it up

The link is always TLS 1.3 with a certificate on each side: there is no plain-text mode. You need
a CA (your own, or your PKI team's) that issues a certificate for each engine:

- the **receiving engine's** certificate, for the host name senders connect to;
- each **sending engine's** certificate, whose name (its CN) the receiving interface lists in
  `from:`.

Both are `certificates:` entries in each engine's resources.yaml ([TLS and
certificates](tls.md)).

On the **receiving engine**, ductus.yaml opens one port for every link interface (each sender names
the interface it sends to, so one firewall rule between two sites covers them all):

```yaml
# ductus.yaml (receiving engine)
link:
  listen: 0.0.0.0:7701
  tls: { certificate: engine-b, clients: { ca: site-a-ca } }
  allow: [10.2.0.0/16]          # optional: the sending engines' network
```

and each receiving interface says which sending engines may send to it:

```yaml
# interfaces/adt-in/interface.yaml (receiving engine)
name: adt-in
source: { link: { from: ["CN=ductus-a.hospital.org"] } }
ordering: { key: PID-3.1 }
destinations: { lab: { mllp: { host: lab.hospital.org, port: 7001 } } }
```

The receiving interface is an ordinary queued interface: its `ordering`, `dedupe`, destinations
and retention work as for any source, and its ordering key is computed from the message as for any
other. `from:` takes the same patterns as a TLS listener's `clients.subjects` (`CN=...`,
`O=..., OU=...`, `DNS=...`, with `*` and `?`).

On the **sending engine**, the destination names the receiving engine, its port, the interface
there, and the certificates:

```yaml
# interfaces/adt-out/interface.yaml, in part (sending engine)
destinations:
  site-b:
    ductus:
      host: ductus-b.hospital.org
      port: 7701
      interface: adt-in
      tls: { ca: site-b-ca, certificate: engine-a }
```

`tls.certificate` (what this engine presents) is required; `tls.ca` is needed when the receiving
engine's certificate comes from a CA this server doesn't already trust. `timeout` (default
`10s`) bounds connecting and the receiver's answer to `hello`.

## How it behaves

- **The connection opens at the first message** and stays open; an idle one is kept alive by a
  ping every 15 s (45 s without a word from the other side ends it).
- **A receiver that's down** is retried with the destination's [`retry`](../reference/config/interface.md#retry)
  back-off, as for any destination; the messages wait, in order, and the destination's stall alert
  fires as it would for MLLP. A destination with a [`standby`](#a-standby-receiver-standby) tries
  that first.
- **A message the receiver can't store** (its database is down) is sent again with the back-off;
  everything after it on that connection is dropped by the receiver, unstored, and sent again from
  each lane's first unacknowledged message, so order holds. A message the receiving interface
  refuses for good is quarantined here with the receiver's reason.
- **Failing again and again** never stops the sending interface: only that destination's lanes
  behind the message wait; `retry.max_attempts` quarantines a message that never gets through, as
  for MLLP.
- **A person's resend** (from the message page, or `ductus resend`) is a new message to the
  receiving engine; a retry after a lost acknowledgement isn't.
- **A sender the receiving interface doesn't list** is refused at its `hello`; the reason is in
  the sending engine's log and on its destination ("interface `adt-in`'s `from:` doesn't list this
  engine's certificate (stranger.demo.org)").
- **A lost acknowledgement** counts as one failed attempt on the sending side (it can't tell it
  from a message that wasn't stored): [keep `retry.max_attempts` at 5 or more](../nuances/link.md#a-lost-acknowledgement-counts-as-a-failed-attempt-level-4).
  A message the receiver calls transient forever [blocks its lanes until `max_attempts`](../nuances/link.md#a-message-the-receiver-cant-store-but-doesnt-refuse-blocks-its-lanes-level-4).

## What each side expects: the contract

When it connects, the sending destination says what it sends and the receiving interface says what
it takes. **What differs is named before any message flows**: an ORU feed pointed at an ADT
interface, or 2.3 against 2.5.1.

```yaml
# interfaces/adt-out/interface.yaml, in part (sending engine)
destinations:
  site-b:
    ductus:
      host: ductus-b.hospital.org
      port: 7701
      interface: adt-in
      tls: { ca: site-b-ca, certificate: engine-a }
      contract: { types: [ADT^A01, ADT^A08], version: "2.5.1" }
```

```yaml
# interfaces/adt-in/interface.yaml, in part (receiving engine)
source:
  link:
    from: ["CN=ductus-a.hospital.org"]
    contract: { types: [ADT], version: "2.5.1", on_mismatch: refuse }
```

- **Always compared**: the format (the destination's output against the interface's `format`)
  and the ordering key, when both sides have one.
- **Compared when both declare them**: `types` (MSH-9; `ADT` takes every ADT event) and `version`
  (MSH-12). Undeclared on either side: not compared.
- **A difference warns** by default: the stream is taken, both engines log it once per
  connection, and the sending destination's page and `ductus status` say it ("the receiving
  interface's contract differs: types: the sender may send ORU^R01, which the receiving
  interface doesn't take (it takes ADT)"). **`on_mismatch: refuse`** on the link source refuses
  the stream instead: the sender's messages wait, its destination stalls with the reason, and its
  alert fires. Fix either side's `contract` (or what it sends), and the next connection flows.
- The contract is what each side declares, not a check of each message
  ([nuance](../nuances/link.md#a-contract-is-what-each-side-declares-not-a-check-of-each-message-level-2)).
  An engine before 1.1 says nothing, and nothing is compared.

## Where a message came from

The receiving engine's message page says where a linked message came from: the sending engine,
its interface, the message's id there, and how long the hop took ("from engine-a.demo.org
(link-demo-out, message 61249096), 40 ms on the way"). The API has it as the message's `link`.

- **Through more than one engine** (A → B → C, each a link), each hop carries the first engine's
  name, id and received-at on, so C's message page also says "first received by engine-a (message
  812331), 4.10 s before here". The relaying engine reads it once per message, only for
  interfaces whose source is a link.
- **With traces on** (`telemetry.otlp.traces`), a delivery the sender traced carries its trace
  on: the receiving engine adds its receipt to the sender's trace, so the trace viewer follows the
  message from one engine to the next
  ([nuance](../nuances/link.md#a-trace-crosses-the-link-only-when-the-sender-traced-it-level-3)).

## Prove it: `sign` and `signed`

**What it is.** Each engine on a message's way signs what it received and what it sent, with the
certificate it already presents on the link. The last engine checks the whole chain: which engine
received the message first, which ones it came through, and which of them changed it.

**Why.** TLS proves who your neighbour is, not who was before it. When a message comes from a
clinic through a hub, the lab sees the hub's certificate and has the hub's word for the rest
("first received by", above, is that word). With signatures, a hub that made a message up, or
changed one without signing for it, shows.

**When to use it.** Messages that come through an engine somebody else runs, and feeds where you
may have to show later where a message came from and that it's still what was sent. **When not.**
Two engines of your own with nothing between them: TLS says it all already, and signatures cost
half a kilobyte to a kilobyte per engine per message.

Each sending destination signs:

```yaml
# interfaces/adt-out/interface.yaml, in part (every sending engine on the way)
destinations:
  hub:
    ductus:
      host: hub.hie.org
      port: 7701
      interface: adt-relay
      tls: { ca: sites-ca, certificate: engine-a }
      sign: true
```

and the interface at the end checks:

```yaml
# interfaces/adt-in/interface.yaml, in part (the last engine)
source:
  link:
    from: ["CN=hub.hie.org"]
    signed: { ca: sites-ca, origins: ["CN=ductus-a.hospital.org"], on_failure: refuse }
```

- **`ca`**: the CA that issued the certificates of *every* engine on the way, as a
  `certificates:` entry. An engine whose certificate another CA issued isn't proven.
- **`origins`**: which engines a message may come from first, as patterns like `from`'s. Left
  out, any engine whose certificate `ca` issued. `from` says who may hand messages over, `origins`
  who they may come from.
- **`on_failure`**: `warn` (the default) takes the message, logs why once a minute and counts it
  (`ductus_link_unproven_total`); `refuse` sends it back, and it's quarantined on the sending
  engine with the reason ("where it comes from isn't proven: it comes first from `hub.hie.org`,
  which `signed.origins` doesn't list"). Start with `warn`, and go to `refuse` once the counter
  stays at 0: an engine on the way that doesn't sign yet shows there first.

The message page then says "Proven (ductus-a.hospital.org sent it as it came, hub.hie.org changed
it)". It checks again each time it's opened, against the message as it's stored now: a payload
changed in the database says "Not proven: it isn't what `hub.hie.org` signed for". The API has it
as the message's `link.signed`.

An engine before 1.4 takes signed messages as always and doesn't pass the signatures on. What else
starts a chain again, and what a signature doesn't say:
[the nuance](../nuances/link.md#a-chain-of-signatures-starts-again-where-a-message-does-level-3) and
[what proven means](../nuances/link.md#proven-says-who-signed-not-that-the-content-is-right-level-4).
How it works on the wire: [the protocol](../link-protocol.md#provenance).

**What it costs** (`SIGN=ec scripts/bench-link.sh`, one link with `workers: 4`, two runs each of
30,000 messages, every message signed and checked): at 40 ms between the sites, about 2,500
messages a second against 2,900 without, which is within what one run differs from the next. With
no distance between them, about 3,000 against 5,500. ECDSA and RSA keys measured the same.
The receiving engine also [stores the signatures](../nuances/link.md#signatures-add-to-what-the-receiving-engine-stores-level-4),
525 to 775 bytes per engine on the way, as long as the message's link id.

(Tried with `scripts/demo-provenance.sh`, which runs three engines in a row.)

## A standby receiver: `standby`

When the receiving site runs a second engine for the same interfaces (a standby server, by hand
or [`--standby`](../operate/high-availability.md#a-standby-that-takes-over-by-itself-official-build),
or another member of its cluster), the sending destination can name it, and moves to it when the
first doesn't answer:

```yaml
# interfaces/adt-out/interface.yaml, in part (sending engine)
destinations:
  site-b:
    ductus:
      host: ductus-b1.hospital.org
      port: 7701
      interface: adt-in
      tls: { ca: site-b-ca, certificate: engine-a }
      standby: [{ host: ductus-b2.hospital.org }]   # its port: the destination's, unless given
```

- **Connecting** tries `host`, then each standby in order, until one takes the connection (TCP,
  TLS and its `welcome`, each within `timeout`). The first message waits for that, not for the
  destination's back-off; when none answers, the destination's error names each ("ductus-b1…:
  refused; ductus-b2…: refused") and it tries again with the back-off.
- **It stays with the one that answered** until that one fails: it doesn't go back to `host`
  while a standby takes messages. A standby that took over is where the site's messages go now,
  and moving back and forth would gain nothing
  ([nuance](../nuances/link.md#a-link-stays-with-its-standby-until-that-one-fails-level-3)).
- **A pause isn't a failure**: a receiver that pauses the link (its drain, planned maintenance)
  holds the messages there, as without a standby.
- **Stored once** when the receivers share a database (a standby pair, a cluster): the receiver
  knows each link id, so a message sent to the first, then again to the standby after a lost
  acknowledgement, is a duplicate there. Receivers with databases of their own each store what
  they get ([nuance](../nuances/link.md#receivers-with-databases-of-their-own-can-each-store-a-message-level-4)).
- **Certificates**: each standby's certificate is for its own host name, from the destination's
  `tls.ca`; the receiving interface's `from:` is the same on each.

The destination's page says where it sends, and its state stays *ok* (a standby that took over is
where messages go now, not a fault):

```text
$ ductus status
  → site-b           ok, sent 0s ago; sending to its standby 127.0.0.1:7704 since 09:00
```

with, in the log, `link: switched to another receiver from=localhost:7703 to=127.0.0.1:7704`, and
in the metrics `ductus_link_standby` (1 while on a standby) and `ductus_link_switches_total`.
`ductus doctor` checks each standby too. A standby that refuses the connection is a warning, since
a standby that waits for its active doesn't listen:

```text
⚠ Ductus link (standby)  127.0.0.1:7704 Ductus link (standby)
    used by  failover-out → site-b
    address  127.0.0.1 (an address, nothing to look up)
  ⚠ connect  127.0.0.1:7704 from 127.0.0.1: refused
```

`scripts/demo-link-failover.sh` runs it: engine A sends to B1 with B2 as its standby, on one
database; B1 is killed (`kill -9`) while A sends 2,000 messages at 400 a second, and B2 started in
its place. A moved to B2 by itself; the sink received 3,000 of 3,000, no duplicate, none out of
order. Then B2 stopped and B1 started again, and A moved back.

## Planned maintenance, drains and a slow receiver

The receiving engine tells its senders when it can't take messages, and for how long, so they
hold them instead of failing and alerting.

**Pausing a link interface** (on the receiving engine): its sending engines send nothing more
until the time you give, or until you resume it. Its destinations, and every other interface on
the engine, go on.

```console
$ ductus pause link-demo-in --link --until 10m --reason "planned maintenance"
`link-demo-in`'s links paused by link-demo-ops-1274 at 2026-12-02 09:44: its sending engines hold their messages until 2026-12-02 09:54 (or `ductus resume link-demo-in --link`)
reason (shown on their destination's page): planned maintenance
$ ductus resume link-demo-in --link
`link-demo-in`'s links resumed (paused since 2026-12-02 09:44): its sending engines send their backlog, in order
```

(From `scripts/demo-link.sh`, which runs both engines; the name after "paused by" is the API
token's, or the person's who signed in.)

`--until` takes a duration from now (`90m`, `2h`) or a time (`2026-12-03T02:30:00Z`); without it,
the pause lasts until `ductus resume <interface> --link`. Running `pause` again adds a reason or
changes the end. The pause is saved, so a restart of the receiving engine keeps it; at its `until`
it ends by itself. The same is `POST`/`DELETE /api/v1/interfaces/{name}/link/pause`
(operator), audited as `interface.link_pause` and `interface.link_resume`, and shown on the
interface's page in the web UI, which has the buttons too.

On each **sending engine**, the destination's page and `ductus status` say it, and its state is
*paused*, which doesn't alert (`ductus status` there, in part):

```text
  → site-b           paused by `engine-b` until 09:54: planned maintenance, 200 waiting
```

`engine-b` is the name of the certificate the receiving engine's link presents (`link.tls.certificate`).

Nothing held counts as a failed attempt. The stall alert waits until `until` plus a minute: a
pause that outlasts the end it gave is *stalled* again, and says so. [The details](../nuances/link.md#a-receivers-pause-holds-your-messages-without-counting-a-failure-level-3),
including what a restart of either engine does to a pause. On the receiving side, a paused
interface [isn't *silent*](../nuances/link.md#a-link-interface-paused-on-purpose-isnt-silent-level-3).

**A drain** (`ductus drain` on the receiving engine) is said to every sender as a pause ("paused by
`engine-b`: the receiving engine is draining"), and its end as a resume. An upgrade by drain needs
nothing more on the sending side.

**A slow receiver** asks its senders for fewer messages in flight (the window): halved while its
database takes over a second to store a batch, down to 16, and doubled back once it's fast again,
up to 256. The sending destination's page says "the receiver asked for less: 64 in flight (of
256)"; nothing alerts. [What it means and what to look at](../nuances/link.md#the-receiver-asks-for-fewer-in-flight-when-its-store-is-slow-level-4).

**Checking the connection.** `ductus doctor` on the sending engine connects to each `ductus:`
destination's receiver as the link does (TLS 1.3, both certificates, ALPN `ductus-link/1`) and
says whether it speaks the link; it doesn't say `hello`, so the receiving interface and its
`from:` are checked at the first message (a refusal shows on the destination, as above).

## How fast it is

Measured with `scripts/bench-link.sh`: two engines and their database on one 8-core machine, the
network between them simulated (`tc netem` on the receiving engine's port, half the round trip
each way), 50,000 ADT messages for 2,000 patients stored at the sending engine with its
destination paused, then resumed. Messages a second stored by the receiving engine:

| Round trip | One MLLP connection | 16 MLLP connections (`workers: 16`) | One link | One link, `workers: 4` |
|---|---|---|---|---|
| 0 ms (same machine) | 575 | 3,940 | 1,859 | 4,628 |
| 40 ms (across a region) | 23 | 350 | 1,069 | 2,683 |
| 100 ms (across a continent) | 10 | 154 | 709 | 1,258 |

In every run, each patient's messages were stored in order and none twice. Then the faults, at
40 ms: killing the receiving engine (`kill -9`) halfway and starting it again, and cutting the
connection halfway (TCP resets for 3 s). Over the link, with one worker or four: nothing lost,
nothing stored twice, order kept. Over 16 MLLP connections, the kill left 2 messages stored twice
(the receiver had stored them; their ACKs died with it, so the sender sent them again), as MLLP
does by design: it has no way to ask "did you get it?". Each message's time from
stored at the sending engine to stored at the receiving one, at a few messages a second, is the
one-way delay plus a few milliseconds for MLLP and the link alike (28 ms at 40 ms): the link
doesn't make one message faster, it keeps many on the way at once.

What the numbers say:

- **Across a WAN, the link wins by far**: at 40 ms one link is 46 times one MLLP connection and
  3 times sixteen of them, on one connection instead of sixteen (each patient's order holds
  either way: the sending engine's lanes keep it).
- **On a LAN it doesn't need to**: with no round trip to wait for, sixteen MLLP connections are
  faster than one link with one worker. Between engines in one data center, use MLLP unless you
  want the link's other guarantees (nothing stored twice after a crash, the receiver's pauses).
- **A busy link wants more than one worker.** A worker sends a batch (up to 200 messages), then
  waits for the receiver's answers before reading the next: one round trip per batch. With
  `isolation: dedicated` and `workers: 4`, one worker's batch is on its way while the others
  read and send theirs, on the same connection. Most feeds don't need it (1,000 a second is
  3.6 million an hour); see [`workers`](../reference/config/interface.md#workers) for what each
  costs, and [the nuance](../nuances/link.md#one-sending-worker-waits-one-round-trip-per-batch-level-3)
  for why.
- Numbers on your own servers will differ: these are one machine's (both engines and one
  Postgres sharing 8 cores), and a run to run spread of about 20% is normal. To see your own:
  measure the round trip between the sites (`ping`), then run the script on a server like
  yours with the environment variable `RTTS` set to it in milliseconds (the script is in the
  source repository's `scripts/`; it needs sudo for `tc`, and its header says what else it takes).
