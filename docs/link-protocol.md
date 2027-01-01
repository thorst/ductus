# Ductus link: the protocol

> **Status: accepted by Todd 2026-12-01 (Q1–Q7 as recommended; Q5 asked what repeated failures
> do: "Failing again and again" below). Being built (0.8.10.2–.4).** This page is the protocol's
> specification, published in the open core so that anyone can write a peer.

**What it is.** A way for one Ductus engine to send an interface's messages to an interface on
another Ductus engine, across a WAN, without MLLP's stop-and-wait. Off by default; Ductus to
Ductus only; MLLP, HTTP and files stay the way to talk to everything else, and stay the default
between engines too.

**Why.** MLLP sends one message, then waits for its ACK. At 40 ms between two sites, one
connection can't pass 25 messages a second, whatever either end could do; at 100 ms, 10. Sites
work around it with many connections and lose order across them. The link keeps many messages
in flight on one connection, in order per ordering key, each acknowledged by its id once the
receiver has stored it, so it runs at what the two engines and their databases can do
(measured target below), and it keeps what an interface engineer needs from MLLP: nothing
acknowledged is ever lost, nothing is stored twice, and a patient's messages arrive in order.

## The guarantees

Each holds across a crash of either engine, a lost connection, and a restart in the middle of
any of them:

1. **Persist before acknowledge, end to end.** The receiver acknowledges a message only after
   it's committed in its own store (the engine's invariant 1). The sender marks a delivery
   `sent` only for an acknowledged message.
2. **Stored once.** A message the sender sends again (after a lost ACK, a reconnect, a crash) is
   recognized by its link id and acknowledged without being stored again.
3. **In order per ordering key.** Two messages of the same lane of the sending destination are
   stored by the receiver in the order the sender stored them. (The same key always maps to the
   same lane: architecture.md invariant 3.) Messages of different lanes may interleave.
4. **Stalls are said, not guessed.** A receiver that can't take messages says so and for how
   long (`pause until 02:30`), and the sender shows that instead of alerting on a silent peer.

## Transport

- **TCP with TLS 1.3, mutual authentication, always.** There is no plain-text mode and no
  option for one. Each engine presents a certificate (the engine's own client and listener
  certificates, as configured today) and verifies the other's: the sender checks the
  receiver's name as any client does (`verify-full`); the receiver checks the sender's
  certificate chains to a CA it trusts and that its name is one the receiving interface allows
  (`from:` below). ALPN protocol id `ductus-link/1`: a TLS server that doesn't speak it ends the
  handshake, so a link never talks to an MLLP or HTTP port by mistake.
- **One connection per sending destination**, each carrying one stream (below). A destination's
  workers share it.
- **The receiver listens on one port per engine** (`link.listen` in ductus.yaml, e.g.
  `0.0.0.0:7701`), not one per interface: the sender names the interface in its `hello`. One
  firewall rule between two sites, whatever the number of interfaces.

## Framing

Every frame: a 4-byte length (big-endian, of what follows), a 1-byte type, then the body. The
body of `message` is a small binary header and the message's bytes as stored (no encoding, no
escaping: HL7's `\r`, binary payloads and anything else pass as they are). Every other frame's
body is a JSON object (UTF-8): these are rare, and readable in a capture.

| Type | Name | From | Body |
|---|---|---|---|
| 1 | `hello` | sender | `{"versions":[1],"interface":"adt-in","stream":"<id>","engine":"<name>","resume":true}`, with `"contract":{...}` (below) since 1.1 |
| 2 | `welcome` | receiver | `{"version":1,"window":256,"engine":"<name>"}`, with `"pause":{...}` (as `pause`'s body) when the receiver is paused and `"contract":{...}` since 1.1; or `refused` with a reason, then close |
| 3 | `message` | sender | header + payload (below) |
| 4 | `ack` | receiver | `{"stored":[[lane, id], ...],"duplicate":[[lane, id], ...]}` |
| 5 | `nack` | receiver | `{"lane":L,"id":N,"error":"...","retry":"transient"\|"never"}` |
| 6 | `window` | receiver | `{"window":N}`: how many may be in flight from now |
| 7 | `pause` | receiver | `{"until":"2026-12-01T02:30:00Z"\|null,"reason":"planned maintenance"}` |
| 8 | `resume` | receiver | `{}` |
| 9 | `ping` / 10 `pong` | either | `{}`: every 15 s when idle; no frame for 45 s ends the connection |
| 11 | `bye` | either | `{"reason":"..."}`: a clean close (a drain, a stop) |

A frame larger than 64 MB is a protocol error (the connection is closed with `bye` naming it).
An unknown frame type closes the connection: there are no optional frames in version 1; a later
version is agreed in `hello`/`welcome`.

**The `message` header** (fixed width, big-endian): `id` (u64: the sending engine's message id),
`lane` (u32: the sending destination's lane), `resend` (u32: how many times a person has resent
this delivery; 0 at first), `received_at` (i64, µs since the epoch: when the sending engine
received it), then a u16 length and that many bytes of JSON for what may grow, then the payload.
The JSON part's keys:

- `key`: the ordering key as the sender computed it; `interface`: the sending interface.
- `origin` (since 1.1): `{"engine":"<name>","id":N,"received_at":µs}`, the engine that first
  received the message, when the sender had it over a link itself (a relay). Absent when the
  sender received it first.
- `trace` (since 1.1): the sender's trace of this delivery as W3C `traceparent`, when its traces
  sampled it.

- `provenance` (since 1.4): what each engine on the message's way signed ([Provenance](#provenance)).

`origin` and `trace` are for people, not delivery: a receiver reads one it can't parse as absent.
Any other key is kept as it came.

**The contract** (since 1.1, `hello`'s and `welcome`'s optional `contract`):
`{"format":"hl7","key":"PID-3.1","types":["ADT^A01"],"version":"2.5.1"}`: the format the
sender sends or the receiving interface reads, the ordering key as configured, and, when
declared, the message types and the HL7 version. The receiver compares the sender's with its
own on `hello` and may refuse the stream with what differs (`on_mismatch: refuse`); the sender
compares the receiver's on `welcome` and shows what differs. Format is always compared; the key
when both have one; types and version when both declare them (a receiver's `ADT` covers every
ADT event). A peer without `contract` (1.0) gets no comparison.

## Provenance

Since 1.4, optional, in a message's JSON part. Each engine that signs adds one **step** to those
that came with the message:

```json
{ "provenance": {
    "steps": [ { "said": "{\"v\":1,...}", "cert": "<sha256>", "alg": 1027, "sig": "<base64>" } ],
    "certs": { "<sha256>": ["<base64 DER>", "..."] } } }
```

- `said` is a JSON object *as text*, and that text is what's signed, so two implementations never
  have to write JSON the same way. Its keys: `v` (1), `engine` (the signer's name, from its
  certificate: CN, else the first DNS name), `interface`, `destination`, `id`, `resend` and
  `received_at` (as in this message's header when the signer sent it), `in` and `out` (SHA-256, in
  lower-case hex, of the message as the signer received it and of the payload it sent), and
  `before` (SHA-256 of the previous step's `said`; absent in the first).
- `cert`: SHA-256, in hex, of the signer's certificate (DER): the one it presents on the link.
- `alg`: TLS's `SignatureScheme` number (RFC 8446, 4.2.3); ECDSA P-256 and P-384, Ed25519 and
  RSA-PSS are used. `sig`: the signature over the bytes `ductus-link-provenance/1`, a line feed,
  then `said`.
- `certs`: the signers' certificates, each with its intermediates (its own first). **Each goes
  once per connection**, with the first message that needs it; the receiver remembers them for the
  connection's life. One that isn't what its name says counts as absent.

A receiver that checks requires: a first step without `before`, and each later one's `before` and
`in` to match the step before it; every certificate issued for client authentication by a CA it
trusts for this, valid when the *next* engine received the message (the last one's: now), and
naming `engine`; every signature to match; and the last step's `engine`, `id`, `resend`,
`received_at` and `out` to be this connection's sender and this message. At most 16 steps. One that
doesn't check keeps the steps, and passes them on if it signs. An engine that doesn't sign sends no
`provenance`.

A message refused for its provenance gets a `nack` with `never`, alone: the rest of its batch is
stored as usual.

## Identity: streams and link ids

- **A stream** is one sending destination's flow to one receiving interface:
  `(sending engine's name, sending interface, destination name)`, written once in `hello` as an
  opaque id (a hash of those three). The engine's name is its certificate's name, so two
  engines can't claim each other's streams.
- **A link id** is `(stream, lane, id, resend)`. It names a message on the wire, in `ack`s and
  `nack`s, and in the receiver's store.
- **The receiver dedupes by link id**: before storing, it looks the id up in the stream's
  received ids (a table of its own, `link_received`, kept as long as the receiving interface
  keeps messages, its retention tier; dropped with the partitions, like everything else). Found:
  acknowledged as `duplicate`, not stored. Not found: stored, with the id, **in the same
  transaction** as the message, so "stored" and "known" can't disagree after a crash.
- `resend` is in the id so that a person's resend of an old message (in the sender's console) is
  a new message to the receiver, as it would be over MLLP; a retry after a lost ACK isn't.

## Sending: many in flight, in order

1. The destination's workers hand each message ready to go (after its code ran) to the link's
   connection, each lane's in id order, as they deliver today.
2. The connection sends at once, up to the **window** (`welcome`'s, then the latest `window`
   frame's) messages not yet acknowledged; a worker whose message can't be sent yet waits, as a
   worker waits for MLLP's ACK today.
3. The receiver stores what arrives **in arrival order**, in batches (one transaction per batch,
   as intake batches today), and sends one `ack` per committed batch listing every link id in
   it. TCP keeps the order of one connection, so a lane's messages are stored in the sender's
   order.
4. The sender marks each acknowledged delivery `sent` (batched, as today).

**A message the receiver can't store** (its transaction failed): the receiver sends `nack` for
the first message of the failed batch and **drops everything after it on that connection**,
unstored, then closes. The sender sends again from each lane's first unacknowledged message.
Order holds because nothing after a failure is ever stored ahead of it. `retry: "never"` (the
receiving interface refuses this message for good: no such interface, a message over its
limit) quarantines that delivery on the sender's side with the receiver's reason, as an `AR`
does; `transient` retries with the usual back-off.

**Failing again and again** never stops the sending interface (stopping an interface is only
for runaway code: architecture.md). A message that keeps getting `transient` is retried with
the destination's back-off (1 s → 60 s) until the receiver takes it, or until the destination's
`retry.max_attempts` is reached, which quarantines it, as for an MLLP `AE`. Meanwhile only the
lanes behind it on that destination wait (order per key); the interface's other lanes, other
destinations and intake go on, the destination's stall alert fires, and its page shows the
receiver's reason. A message a receiver can never store but calls transient blocks its lanes
until someone acts: `retry.max_attempts` is the setting for that, as with MLLP (a nuance in
0.8.10.3).

## Reconnecting and resuming

The sender keeps nothing about the link but its deliveries: what's pending is what to send.
After any reconnect (`hello` with `resume: true`), it sends each lane's pending deliveries from
the oldest, in id order. Some were stored before the connection went: the receiver finds them in
`link_received` and acknowledges them as `duplicate`, stored once. Nothing to agree on at
connect, no sequence numbers to keep in step, and the same rule after a crash of either side.
The cost: after a break, up to one window of messages crosses the WAN twice.

## Backpressure and planned pauses

- **The window** bounds what's in flight. The receiver lowers it (`window`) when its store falls
  behind, and raises it back; at 0 the sender sends nothing and holds its workers, as a slow MLLP
  receiver holds them today, without alerting: the destination's page says "the receiver asked
  for less" with the number. Ductus's receiver judges by each batch's commit: over 1 s halves the
  window (never below 16: stopping a sender is a pause's job, with a reason), four batches in a row
  under 250 ms double it back, up to 256. Another receiver may judge otherwise; the sender only
  obeys the number.
- **`pause`** says the receiver won't take messages until a time (or until `resume`), with a
  reason: an operator's planned maintenance on the receiving engine, or its drain. The sender
  keeps the connection, sends nothing, and shows "paused by `<engine>` until 02:30: planned
  maintenance" on the destination; the destination's stall alert waits until that time plus its
  usual threshold. A receiver that stops (`bye`) without a pause is an ordinary disconnect: the
  sender retries and alerts as it does for any receiver that's down.
  - A receiver that's paused when a sender connects says so in `welcome` (its `pause`), and the
    sender sends nothing until `resume`. Not in a `pause` frame right after: a sender starts
    sending on `welcome`, and what it sent before reading that frame would be stored while paused
    (0.8.10.5: 19 messages were, in a CI run). On a connection already open, the receiver says
    `pause` when a pause begins and again whenever it changes (a reason added, a new `until`);
    `resume` when it ends, including at its `until`.
  - Messages already on their way when a pause is said are stored, as any others: a pause asks the
    sender to send no more. A draining receiver can't store them: it says `pause` first, then
    `nack`s them (`transient`). A sender treats a `nack` that comes after a `pause` as **held**,
    not failed: it counts no attempt (so `retry.max_attempts` can't quarantine a message during
    planned work) and sends it again once the receiver takes messages.
  - A pause with an `until` still ahead outlives the connection: if the receiving engine restarts
    in its window, the sender goes on showing the pause, and holds without counting, until that
    time. One without an `until` ends with the connection: a receiver gone without saying when
    it's back is down.

## Configuration

The sending side is a destination type; the receiving side a source type and one setting
(the guide: [The Ductus link](configure/link.md)). Certificates are named, as everywhere else in
the engine: `certificates:` entries in resources.yaml, and `from:` takes the same subject patterns
as a TLS listener's `clients.subjects`.

On the sending engine:

```yaml
# interfaces/adt-out/interface.yaml, in part
destinations:
  site-b:
    ductus:
      host: ductus-b.hospital.org
      port: 7701
      interface: adt-in                              # on the receiving engine
      tls: { ca: site-b-ca, certificate: engine-a }  # its CA; the certificate this engine presents
```

On the receiving engine:

```yaml
# ductus.yaml, in part
link:
  listen: 0.0.0.0:7701
  tls: { certificate: engine-b, clients: { ca: site-a-ca } }
```

```yaml
# interfaces/adt-in/interface.yaml, in part
source:
  link:
    from: ["CN=ductus-a.hospital.org"]   # the sending engines this interface takes messages from
```

The receiving interface is an ordinary queued interface: its ordering, dedupe, destinations and
retention work as for any source; its ordering key is its own (`ordering:`), computed from the
message as usual. The link adds the origin to each message's record (who sent it, its id there,
when that engine received it, and since 1.1 the first engine of a relayed message), shown on the
message page.

## What it doesn't do (in version 1)

- No fan-in of one stream from several senders (each destination is its own stream). A relay
  (A → B → C) is two streams; since 1.1 it carries the first engine on (`origin`).
- No end-to-end status (the receiver's deliveries reported back to the sender). Since 1.1 the
  contract and tracing use the header's JSON part and `hello`/`welcome`'s optional fields,
  within version 1.
- No compression in version 1: measure first (most HL7 is small; TLS doesn't compress).

## Measured before it ships (0.8.10's last part)

`tc netem` between two engines at 0, 40 and 100 ms: one MLLP connection, 16 MLLP connections,
and one link, each sending 50,000 ADT messages with 2,000 patients; messages a second, each
message's time from send to stored, order per patient checked at the receiver, and the same with
the receiver's engine killed (`kill -9`) halfway and the connection cut halfway (nothing lost,
nothing twice, order kept). The docs then say when to use it, with those numbers. **Target**:
at 40 ms, one link at least 20 times one MLLP connection (500 vs 25 msg/s), bounded by
`window / RTT` (256 / 0.04 s = 6,400/s) or the receiver's store, whichever is lower.

**Measured (0.8.10.4, `scripts/bench-link.sh`)**: at 40 ms, one link 1,069 msg/s against 23 for
one MLLP connection (46 times; the target met) and 350 for sixteen; with four sending workers on
the link, 2,683. Order kept and nothing stored twice in every run; nothing lost, nothing twice
and order kept through a `kill -9` of the receiver and a cut connection. Neither bound above is
what limits one worker: it waits for a batch's answers before reading the next, one round trip
per 200 messages, and more workers overlap those waits. The table and what it means:
[configure/link.md](configure/link.md#how-fast-it-is).

## Parts

| Part | What | Usable alone because |
|---|---|---|
| 0.8.10.1 | This spec, reviewed | The shape is agreed before code |
| 0.8.10.2 | Framing, TLS and `hello`; sending, `ack`, dedupe and resume; the destination and source types; `link_received` (a migration) | Two engines link with every guarantee above |
| 0.8.10.3 | `window`, `pause`/`resume`, the console's words for them, `nack` cases | Backpressure and maintenance said, not guessed |
| 0.8.10.4 | Measured across netem; docs, nuances, a demo | The numbers that say when to use it |
| 0.8.10.5 | `welcome`'s `pause` | A sender connecting to a paused receiver sends nothing |

**Background cost**: one connection per link destination when configured (a `ping` every 15 s
when idle), one listener per engine when `link.listen` is set; nothing otherwise.

## Questions for Todd (with my recommendation)

- **Q1 One port per engine**, the interface named in `hello`, rather than a port per receiving
  interface like MLLP? One firewall rule between sites instead of one per feed.
  **Recommendation: one per engine.**
- **Q2 A binary header and the raw payload** for `message`, JSON for the rest, rather than all
  JSON (base64 payloads, +33%) or a schema format (protobuf: a dependency and a build step for
  anyone writing a peer)? **Recommendation: as drafted.**
- **Q3 The sending engine's identity is its certificate's name**, rather than a name in
  ductus.yaml? A name in a file can be copied; a certificate can't be used without its key.
  **Recommendation: the certificate's name.**
- **Q4 Dedupe by a table of received link ids** in the receiver's store (one row per message,
  kept with the interface's retention), rather than a high-water mark per lane? A mark is
  smaller but wrongly drops a person's resend of an old message, and needs the lanes of both
  ends to stay in step through a lane change. **Recommendation: the table.**
- **Q5 After a failed store, drop the rest of the connection and resend**, rather than keeping
  later messages and filling the gap? Simpler and order-safe; costs a window's resend on a rare
  failure. **Recommendation: drop and resend.**
- **Q6 A window of 256 by default**, the receiver free to lower it? At 40 ms that's ~6,400/s at
  most, far above any one feed; memory ~256 messages per link. **Recommendation: 256.**
- **Q7 The parts as listed**, 0.8.10.2 the largest? **Recommendation: yes.**
