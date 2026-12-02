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
split over many MLLP connections and lose order across.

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
# interfaces/adt-out/interface.yaml (sending engine)
destinations:
  site-b:
    ductus:
      host: ductus-b.hospital.org
      port: 7701
      interface: adt-in
      tls: { ca: site-b-ca, certificate: engine-a }
```

`tls.certificate` (what this engine presents) is required; `tls.ca` is needed when the receiving
engine's certificate comes from a CA this server doesn't already trust. `timeout_ms` (default
`10000`) bounds connecting and the receiver's answer to `hello`.

## How it behaves

- **The connection opens at the first message** and stays open; an idle one is kept alive by a
  ping every 15 s (45 s without a word from the other side ends it).
- **A receiver that's down** is retried with the destination's [`retry`](../reference/config/interface.md#retry)
  back-off, as for any destination; the messages wait, in order, and the destination's stall alert
  fires as it would for MLLP.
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

Measured numbers (messages a second at 0, 40 and 100 ms between sites, against MLLP) come with the
link's measurement; see [the protocol's measurement plan](../link-protocol.md).
