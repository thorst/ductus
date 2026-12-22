# Destinations

Where an interface's messages go:
[`destinations`](../reference/config/interface.md#destinations), each by a name you choose. One
destination or ten, it's written the same way, and the name is what the web UI, alerts,
`ductus pause` and the history call it.

| Connector | Sends each message | Delivered when |
|---|---|---|
| [`mllp`](../reference/config/interface.md#destinationsnamemllp) | Over MLLP to a receiver, one connection kept open | The receiver answers AA |
| [`http`](../reference/config/interface.md#destinationsnamehttp) | As an HTTP request to a URL, or a path under an API from resources.yaml | A 2xx answer |
| [`file`](../reference/config/interface.md#destinationsnamefile) | As a file in a folder of this server or a share | The file is complete under its name |
| [`sftp`](../reference/config/interface.md#destinationsnamesftp) | As a file on an SFTP server | The same, on the server |
| [`interface`](../reference/config/interface.md#destinationsnameinterface) | Into another interface's queue | It's stored there, in the same transaction |
| [`ductus`](../reference/config/interface.md#destinationsnameductus) | To an interface on another Ductus engine, many in flight on one connection ([the Ductus link](link.md)) | The receiving engine has stored it |

## Named destinations, each with its own code

```yaml
# interfaces/adt-to-lab/interface.yaml, in part
destinations:
  lab:
    mllp: { host: ${LAB_HOST}, port: ${LAB_PORT} }
    script: lab.ts
  billing:
    http: { api: billing, path: /charges }
    script: billing.ts
    output: json
  archive:
    file: { dir: ${OUTBOUND_DIR} }
```

- **Name each for where it goes** (`lab`, `billing`, `archive`): lower-case letters, digits, `-`
  and `_`. The name is how people find it in the web UI, alerts, `ductus pause adt-to-lab lab` and
  the history, so `default` or `out` tell them nothing. Renaming one later is removing it and
  adding another ([nuance](../nuances/destinations.md#adding-removing-or-renaming-a-destination-level-3)).
- **Each destination gets every message and is delivered independently**: its own queue, order,
  retries and pause. One that's down holds up only itself; the others carry on
  ([nuance](../nuances/destinations.md#one-destination-down-holds-up-only-itself-level-2)).
- **Each destination's code is a file of its own** (`script:`, relative to the interface's
  folder, exporting `transform`): the standard shape, so each reads on its own however many
  destinations there are. Helpers they share go in a file both import (`import { visit } from
  "./shared.ts"`), and so do values they should share
  ([nuance](../nuances/destinations.md#a-destinations-own-file-has-its-own-module-level-values-level-3)).
  Each runs on the original message, never on another destination's result:
  what `lab.ts` changes, `billing.ts` never sees
  ([nuance](../nuances/destinations.md#each-destination-runs-its-own-function-on-the-original-message-level-2)).
  A destination without `script:` runs the interface's `script` if it has one (with `transform:`
  naming its function, for several destinations sharing one file), else gets messages as they
  came, like `archive` above. `output:` sets the format that destination's result is written in.
- **A message is finished** once every destination is done with it: sent, filtered or
  quarantined. Filtering and quarantine are per destination too
  ([nuance](../nuances/destinations.md#filtering-and-quarantine-are-per-destination-level-2)).
- **Adding a destination later** gives it only messages that arrive from then on (and those
  still in flight), not older ones; removing one filters what was waiting for it
  ([nuance](../nuances/destinations.md#adding-removing-or-renaming-a-destination-level-3)).
- **Many destinations on one interface**: past a handful, consider splitting
  ([when](../nuances/destinations.md#many-destinations-on-one-interface-when-to-split-level-3)).

Each destination can also set its own `retry`, `rate_limit` and `monitor` (in place of the
interface's: [delivery](delivery.md)), its own `application`, `vendor` and `owner` when they
differ from the interface's `about.to` ([about](about.md)), and `custom:` fields.

**Keeping what was sent.** By default only the original message is stored, and what a
destination was sent is reproduced by running its code again when you look
([nuance](../nuances/delivery.md#only-the-original-is-stored-outputs-are-recomputed-level-3)). Where you
must be able to prove exactly what was sent, `save_output: true` on that destination keeps it
with its delivery (about 1.15 GB per million deliveries, measured).

Each destination runs its own code, but code that runs away after an `await` can be blamed
only on its interface: every call of that interface in flight on the thread is quarantined,
whichever destination it was for ([nuance](../nuances/destinations.md#a-runaway-is-blamed-on-the-interface-not-the-destination-level-5)).

## MLLP

```yaml
# interfaces/orders-to-lab/interface.yaml, in part
destinations:
  lab:
    mllp:
      host: ${LAB_HOST}
      port: ${LAB_PORT}
      timeout: 10s            # the default: connect, send and wait for the ACK
      on_reject: quarantine   # the default: an AR is for a person to look at
      tls: true               # TLS, trusting this server's CAs
```

The engine sends a message and waits for the ACK before the next one, on one connection it keeps
open. **AA** is delivered; **AE** is tried again; **AR** follows `on_reject`: `quarantine` (the
default) or `retry`, for receivers that answer AR when they're busy. A send that takes longer
than `timeout` is dropped and tried again; the receiver may have it already, so receivers that
dedupe on MSH-10 take care of the repeat ([twice](../nuances/delivery.md#a-message-can-be-delivered-twice-level-3)).
On Windows keep `timeout` above `2s`
([why](../nuances/windows.md#a-refused-connection-takes-about-a-second-on-windows-and-localhost-may-be-1-first-level-3)).

`tls: true` sends over TLS, trusting the certificates this server trusts; `tls: { ca, certificate }`
also trusts a private CA and presents a client certificate:
[TLS to receivers](tls.md#on-what-the-engine-connects-to). A refused handshake is a temporary
error: the message waits, with the reason on the destination
([nuance](../nuances/tls-connecting.md#a-refused-handshake-is-a-temporary-error-the-message-waits-level-2)).

`ack: none` sends without reading an answer, for the rare receiver that never sends ACKs:
nothing then tells the engine a message was refused or lost.

## HTTP

```yaml
# interfaces/results-to-portal/interface.yaml, in part
destinations:
  portal:
    http:
      api: portal             # an apis: entry: its URL, token, timeout and TLS
      path: /results
      method: POST            # the default
output: json
```

Each message is a request: to `url`, or to `path` under an `apis:` entry in resources.yaml
(`api:`), which brings the base URL, headers (the token), timeout and TLS, set once for every
interface and environment ([APIs](resources.md#http-apis)). Prefer `api:` for anything with a
token. **A 2xx answer is delivered; 408, 429, 5xx and network errors are tried again; any other
4xx is quarantined**: the receiver refused this message, and sending it again won't change that.
Through an API with `oauth2:`, a 401 (even to a new token) and a token the server won't give are
tried again too: the setup is wrong, not the message
([nuance](../nuances/databases-and-apis.md#when-the-token-server-refuses-messages-wait-they-arent-quarantined-level-2)).

With a `url` of its own instead, a token belongs in a secret:
`headers: { Authorization: "Bearer ${secret:PORTAL_TOKEN}" }`.

## Files and SFTP

```yaml
# interfaces/adt-to-archive/interface.yaml, in part
destinations:
  local:
    file: { dir: ${OUTBOUND_DIR} }
  partner:
    sftp: { server: quest, dir: inbound/adt }
```

Each message is a file named by the message's id and the output format (`1234.hl7`), written
under a hidden temporary name and renamed when complete, so a reader never sees half a file. It's
on the disk before the message counts as delivered: the file and its folder are flushed (on SFTP,
where the server offers it), so a power cut right after can't leave a delivered message without its
file. That costs a few milliseconds a file; `flush: false` skips it for a folder that can lose
files in a crash
([nuance](../nuances/files.md#a-file-destination-flushes-each-file-to-disk-before-its-delivered-level-3)). A
`file` destination's `dir` is relative to the interface's folder unless written whole, and is made
if it's missing; the service must be allowed to write there (Linux:
[the sandbox](../install/linux.md#what-the-package-installs); Windows:
[the service's folders](../install/windows.md#the-services-account)). An `sftp` destination's
`server` is an `sftp:` entry in resources.yaml, and its account must be allowed to rename and
delete in that folder, not only to write
([nuance](../nuances/files.md#on-sftp-a-file-is-written-as-nametmp-and-renamed-level-3)).

A partner who wants files encrypted to their OpenPGP key, or signed with ours, gets them with
`pgp: { encrypt: payer, sign: ours }` on either: each file is sealed before it's written and named
`1234.hl7.pgp` ([OpenPGP](pgp.md#sending-encrypted-files)).

## To another interface

```yaml
# interfaces/adt-in/interface.yaml, in part
destinations:
  lab:
    mllp: { host: ${LAB_HOST}, port: ${LAB_PORT} }
  billing:
    interface: adt-to-billing
```

`interface:` puts each message into the queue of an interface with `source: internal`, in the
same database transaction that marks it sent here: no network hop, and nothing lost or sent
twice between the two ([nuance](../nuances/routes.md#a-route-is-exactly-once-inside-the-engine-not-beyond-it-level-3)).
Use it to split one feed into teams' interfaces, or to chain steps each with its own owner, code,
retries and alerts. The receiving interface's `format` must be what this destination outputs, its
own keys, dedupe and destinations apply ([nuance](../nuances/routes.md#the-receiving-interfaces-keys-dedupe-and-destinations-apply-level-2)),
and routes can't form a loop: `ductus validate` checks both, and `ductus impact` follows routes
([nuance](../nuances/routes.md#routes-are-fixed-in-interfaceyaml-and-loops-are-refused-level-2)).

A drain stops what comes in from outside; routes between interfaces keep moving, so what's
already inside reaches its last interface before the engine stops
([nuance](../nuances/routes.md#routes-keep-moving-while-draining-level-4)).

## Pausing one

A destination can be paused (from the web UI, the API or `ductus pause adt-in lab`), at once,
with a reason now or later (`--reason`): its messages wait, in order, until it's resumed, and a pause never alerts. For a
receiver's planned downtime ([nuance](../nuances/destinations.md#pausing-a-destination-at-once-no-questions-and-it-holds-level-2)).
In a cluster, a pause made on one member holds on every member within a moment.

## When the receiver is down: `fallback` and `hold_after`

By default a destination whose receiver is down waits: its messages stay in order and are
[retried](delivery.md#failures-retry) until the receiver is back, then all go. Two settings change
that for a receiver where waiting isn't the right answer:

- [`fallback`](../reference/config/interface.md#destinationsnamefallback): another receiver for
  the destination's messages while its own is down. After its sends have failed for `after`
  (default `5m`), each message goes to the fallback instead: a standby server, a second site, or a
  folder someone loads by hand. One connector (`mllp`, `file`, `sftp` or `http`) beside `after`;
  the message is the one the destination's code made, with the destination's retries, rate limit
  and owner.
- [`hold_after`](../reference/config/interface.md#destinationsnamehold_after): the destination
  pauses itself once it has delivered nothing for that long while its sends fail (to its receiver,
  and to its fallback if it has one). Its messages wait, nothing is retried, and it shows as
  *stalled* ("held by the engine"), so it alerts, until a person resumes it. For a receiver that
  must not get a backlog unannounced when it comes back (its team checks it first), or one whose
  failed tries cost something.

```yaml
# interfaces/lab-results/interface.yaml, in part
destinations:
  lab:
    mllp: { host: lab.hospital.org, port: 7001 }
    fallback:
      after: 5m                                       # failing this long: send to the fallback
      mllp: { host: lab-dr.hospital.org, port: 7001 } # the lab's disaster-recovery server
  device:
    mllp: { host: monitor.icu.local, port: 7002 }
    hold_after: 15m                                   # then pause, until someone resumes it
```

While a destination is on its fallback, the engine tries the receiver again with a real message
at most every `retry` back-off (doubling to `max_backoff`, a minute by default), one worker at a
time; a failed try sends that message to the fallback at once. The first try that works ends it:
the next messages go to the receiver. Here (`scripts/demo-fallback.sh`) a lab that was down got
its fallback a folder, with `after: 3s`, and then came back; a device with `hold_after: 1m` held
itself and was resumed once it was back:

```
== 20 results while the lab and the device are both down
   lab: 20 sent to the fallback, 20 files in out/held
   lab: fallback: on its fallback since 17:54 (last error: Connection refused (os error 111)), 20 sent there
   message 5514694 for the lab: sent True Connection refused (os error 111)
   ductus_fallback_sent_total{interface="results-fb",destination="lab"} 20
== the lab is back: 10 more
   lab: 10 sent to the lab itself; ok: ok, sent 0s ago
== the device has failed for a minute: it holds itself
   after 63s: device: stalled: held by the engine at 17:55: nothing delivered for 1 min (`hold_after`); last error: Connection refused (os error 111); resume it once the receiver is back, 30 waiting
   audit log: engine destination.pause results-fb/device
   its first message's attempts: 15, 6 s later 15 (nothing retried while held)
== the device is back; someone resumes it
   `results-fb` destination `device` resumed (paused since 2026-12-20 17:55): sending 30 waiting, in order
   device: final: received 30 | unique 30 | duplicates 0 | out of order 0 | patients 10
```

- **A message sent to the fallback counts as sent**: the receiver never gets it, and the
  message's page says where it went (its delivery reads "to its fallback", `fallback: true` in the
  API) ([nuance](../nuances/destinations.md#a-message-sent-to-the-fallback-never-reaches-the-receiver-level-2)).
  The destination's state is *fallback* while it lasts, an [alert condition](alerts.md) of its
  own.
- **Each engine judges its own sends**, in memory: in a cluster each member switches on its own,
  and a restart starts from "the receiver works"
  ([nuance](../nuances/destinations.md#each-engine-decides-by-itself-when-its-receiver-is-down-level-3)).
- **A hold is a pause**: the audit log records it as the engine's `destination.pause`, it holds on
  every member of a cluster, and `ductus resume` (or the console) ends it
  ([nuance](../nuances/destinations.md#hold_after-holds-until-a-person-resumes-it-level-2)).
  `hold_after` is at least `1m`, and longer than `fallback.after`.
- **When not**: a receiver whose outages are short and that should get every message (most):
  leave both out, and it catches up in order once back. A message that keeps failing at a receiver
  that is up isn't an outage: `retry.max_attempts` quarantines it.
- Not for `interface` destinations (they store in this database), and `fallback` not for `ductus`
  ones: a link names the receiving site's other engines in
  [`standby`](link.md#a-standby-receiver-standby) instead, and moves to the one that answers.
