# Sources and formats

An interface's [`source`](../reference/config/interface.md#source) is where its messages come
from: exactly one of these.

| Source | Messages come from | Use it for |
|---|---|---|
| [`mllp`](../reference/config/interface.md#sourcemllp) | Senders connecting over MLLP | HL7 v2 feeds: ADT, orders, results from an EHR, a lab, a device gateway |
| [`http`](../reference/config/interface.md#sourcehttp) | Requests to a path | Systems that push JSON or XML; REST APIs other systems call and wait on |
| [`file`](../reference/config/interface.md#sourcefile) | Files dropped in a folder on this server or a share | Batch files, exports from systems that only write files |
| [`sftp`](../reference/config/interface.md#sourcesftp) | Files on an SFTP server | Partners who leave files on their server, or yours |
| [`schedule`](../reference/config/interface.md#sourceschedule) | The code, on a timer | Pulling: a nightly query, an API polled every few minutes |
| `internal` | Other interfaces' routes | The second half of a chain: messages one interface hands to another |
| [`link`](../reference/config/interface.md#sourcelink) | Another Ductus engine's `ductus:` destination | Feeds between two Ductus engines far apart ([the Ductus link](link.md)) |

Every source **stores a message before it says it has it**: an MLLP sender's ACK, an HTTP
`202`, a file's move or delete come only after the message is in the database. A sender that
has its acknowledgement never needs to send again; a crash before it loses nothing the sender
thinks was taken.

## MLLP

```yaml
# interfaces/adt-in/interface.yaml, in part
source:
  mllp:
    port: 6661
    host: 0.0.0.0            # the default: every IPv4 address of the server
    allow: [10.20.30.0/24]   # who may connect (below)
```

The engine listens on `port`; senders connect, send HL7, and get an ACK once each message is
stored (AA), or an AE when it can't be (the database is unreachable: they send it again). Each
MLLP source has a port of its own; `ductus new interface` picks a free one from `ports.mllp`
in ductus.yaml, and `ductus validate` reports two on one port. A sender may open several
connections ([limits](#how-much-a-listener-takes)). An MLLP source always carries HL7.

- **`host`**: which of the server's addresses to listen on: `0.0.0.0` (default, every IPv4
  address), `::` (IPv6 too), one address, or `127.0.0.1` (this machine only, for tests).
- **`tls`**: accept only TLS, presenting a certificate, and optionally take only senders with a
  client certificate from a CA you name: [TLS on listeners](tls.md#on-what-the-engine-listens-on).
  Senders on plain MLLP can't connect then, so agree on a date with them.

## HTTP

```yaml
# interfaces/orders-in/interface.yaml, in part
source:
  http:
    port: 8080
    path: /orders
    method: POST             # the default
    mode: queue              # the default
format: json
```

- **`mode: queue`** (the default): the request body is stored as a message, answered
  `202 Accepted` once stored, and delivered like any other. For systems that push data.
- **`mode: respond`**: the code runs on the request and its result is the response, at once.
  **Nothing is stored or queued**, there's no destination, and if something fails the caller
  gets an error status and decides whether to try again
  ([nuance](../nuances/ordering.md#respond-mode-http-requests-arent-stored-level-3)). For REST APIs and
  lookups that other systems call and wait on:

  ```yaml
  # interfaces/patient-lookup/interface.yaml
  name: patient-lookup
  source:
    http: { port: 8081, path: "/patients/{mrn}", method: GET, mode: respond }
  script: lookup.ts
  format: json
  ```

  `{mrn}` matches one path segment and is given to the code. In respond mode, calls the code
  makes one after another add up; `await` them together where you can
  ([nuance](../nuances/monitoring.md#in-respond-mode-calls-run-one-after-another-unless-you-await-them-together-level-2)).
- **Several HTTP interfaces can share a port**, each with its own path (two can't have the same
  method and path). They're one server then, so they must have the same `tls` and `allow`
  ([nuance](../nuances/tls-listening.md#http-interfaces-on-one-port-share-its-tls-level-2)).

### Who may call, how often, with what body

An HTTP source that partners call (rather than a system inside your network) can say who they
are, how much each may send, and what a body must look like. The engine checks each before
anything is stored or reaches the code:

```yaml
# interfaces/orders-api/interface.yaml, in part
source:
  http:
    port: 8443
    tls: { certificate: ductus-api }
    path: /orders
    auth:
      keys: { clinic-a: "${secret:CLINIC_A_KEY}", clinic-b: "${secret:CLINIC_B_KEY}" }
      jwt: { jwks: "https://login.example.org/.well-known/jwks.json", issuer: "https://login.example.org", audience: ductus-orders }
    limit: { per_minute: 600 }
    schema: order.schema.json
format: json
```

- **`auth.keys`**: each caller by name, with a key from a secret (at least 16 characters; `ductus
  secret init` prints a good one). Callers send it in `X-API-Key` (or `Authorization: ApiKey
  <key>`). To rotate a partner's key, give them a second name with the new key, then remove the
  old one once they've switched.
- **`auth.jwt`**: bearer tokens from your identity provider (Entra ID, Okta, Keycloak), checked
  against the keys it publishes (`jwks`), its `issuer`, this API's `audience`, and the token's
  expiry (60 s of leeway). The caller's name is the token's `sub` (or `caller_claim`).
  With both, either passes. A caller without a key or token gets `401` before its body is read;
  if the provider's keys can't be read, `503` with `Retry-After`
  ([nuance](../nuances/listeners.md#the-identity-providers-keys-are-read-when-a-request-needs-them-level-3)).
- **Who called** is `req.caller` in respond-mode code (`{ name: "clinic-a", how: "key" }`), and
  each caller's requests are counted by answer in `ductus_http_calls_total` (accepted,
  unauthorized, limited, invalid). In queue mode the stored message doesn't record its caller
  ([nuance](../nuances/listeners.md#a-stored-message-doesnt-record-which-caller-sent-it-level-2)).
- **`limit`**: requests a minute per caller (per address without `auth`), on each engine, with
  bursts of a second's worth (`burst` to change it). Over it, `429` with `Retry-After`, so a
  partner's runaway retry loop costs one answer per request, not a stored message
  ([nuance](../nuances/listeners.md#a-limit-is-per-engine-and-starts-full-again-after-a-restart-level-3)).
- **`schema`**: a JSON Schema file in the interface's folder (`format: json` only). A body it
  rejects gets `400` with the first five things wrong, and is never stored:

  ```text
  {"error":"the body doesn't match this endpoint's schema","errors":["\"test\" is a required property","/mrn: 1 is not of type \"string\""]}
  ```

  `ductus validate` loads it (DUC128) and checks the interface's JSON fixtures against it (DUC218).
  A `$ref` to another file or a URL isn't followed: keep the definitions in the file (`$defs`).

**The document partners need**: `ductus api doc` writes an OpenAPI 3.1 document of the project's
HTTP sources (`--port` for one port's, `--out` for a file): each path, method and parameter, the
body's media type and schema, how to authenticate, and the answers the engine gives (202, 400, 401,
413, 429, 503). The console's interface page has the same for one interface (**OpenAPI**, under
Source). It isn't served on the port itself, since that would list your endpoints to anyone who
can reach it.

```text
$ ductus api doc --port 8097 --out openapi.json
wrote openapi.json (5 paths)
```

## Files and SFTP

```yaml
# interfaces/census-in/interface.yaml, in part
source:
  file:
    dir: '/data/inbound/census'   # Windows: 'D:\inbound\census', single-quoted
    pattern: "CENSUS_*.csv"
    poll: 30s
    after: move                   # the default: into dir/archive
    split: records                # each row is a message
format: csv
```

```yaml
# interfaces/quest-results/interface.yaml, in part
source:
  sftp: { server: quest, dir: outbound, pattern: "*.csv", after: delete, split: records }
format: csv
```

An [`sftp`](../reference/config/interface.md#sourcesftp) source takes the same settings as a
[`file`](../reference/config/interface.md#sourcefile) one, plus `server`: an `sftp:` entry in
resources.yaml with the address and login ([SFTP servers](resources.md#sftp-servers)).

- **A file is read once it stops changing**: its size and time the same at two looks in a row,
  `poll` apart (default `10s`), so a file still being written is never read half done. Expect it
  one to two polls after its writer finishes
  ([nuance](../nuances/files.md#a-file-is-picked-up-one-poll-after-it-stops-changing-level-3)). A writer
  that says when it's done (a `.done` file beside it) can use `marker: .done` instead.
- **Regular files only**: a symbolic link (even to a file) and a subfolder are left alone
  ([nuance](../nuances/files.md#only-regular-files-are-read-a-symbolic-link-or-a-folder-is-left-alone-level-3)).
- **Files keep their order**, oldest first, one at a time: if one fails, later ones wait
  ([nuance](../nuances/files.md#one-file-at-a-time-oldest-first-a-failure-stops-the-rest-level-3)).
- **An empty file stores nothing**: one with no content (or only whitespace) is moved or deleted
  as `after` says, with a warning in the log, since it usually means its writer failed
  ([nuance](../nuances/files.md#an-empty-file-is-picked-up-nothing-is-stored-and-a-warning-says-so-level-2)).
- **`split: records`** makes each record a message (an HL7 batch at each MSH, CSV at each row
  with the header kept, fixed-length and text at each line), read as a stream, so a file of any
  size works; after a stop it carries on from the last record stored. Without it, a file is one
  message, up to 256 MB.
- **`after`**: `move` (the default, to `archive_dir`, by default `archive` inside `dir`) or
  `delete`, once everything in the file is stored. The engine never deletes what it moved: clean
  the archive yourself.
- **Encrypted or signed files** (OpenPGP, as payers and clearinghouses send them): `pgp: {
  decrypt: ours, verify: payer }` decrypts each file and checks who signed it before anything in
  it is stored; one that won't open is quarantined and the next file is read
  ([OpenPGP](pgp.md#picking-up-encrypted-files)).
- **The service must be allowed to move them**: on Linux, add the folders to the unit
  ([nuance](../nuances/files.md#on-linux-the-service-can-write-only-varlibductus-until-you-add-a-folder-level-2));
  on Windows, grant the service's account
  ([nuance](../nuances/windows.md#the-windows-service-can-only-touch-what-you-give-it-level-2)).
- A relative `dir` is relative to the interface's folder.

## Schedules

```yaml
# interfaces/nightly-census/interface.yaml
name: nightly-census
source: { schedule: { cron: "0 2 * * *" } }   # 02:00 every day, on the site's clock
format: csv
destinations: { quest: { sftp: { server: quest, dir: census }, script: census.ts } }
```

No input: the code runs on the timer and what it returns becomes the message. `every: 15m` runs
at start, then at that interval (for polling); `cron` runs at the times a five-field expression
gives (for a time of day): minute, hour, day of month, month, day of week. Day names (`MON`) go
only in the last field and month names (`JAN`) only in the fourth; anything else is refused by
`ductus validate`, not run on the wrong days
([nuance](../nuances/files.md#a-cron-with-a-name-in-the-wrong-field-is-refused-and-sun-sun-is-sundays-level-2)).
A run is skipped while the previous one's message is still waiting,
and runs missed while the engine was down are made up by one run, not one per missed time
([nuance](../nuances/files.md#missed-runs-collapse-to-one-a-run-waits-for-the-one-before-level-3)).

**Whose clock:** `cron` is read in ductus.yaml's
[`timezone`](ductus-yaml.md#the-sites-time-zone), by default the server's zone. Mind a server or
container on UTC ([nuance](../nuances/files.md#cron-and-monitor-times-are-on-the-sites-clock-the-servers-unless-you-set-timezone-level-2)).
A schedule for a partner on another clock names its own:

```yaml
# interfaces/payer-eligibility/interface.yaml, in part
source: { schedule: { cron: "0 6 * * 1-5", timezone: America/New_York } }   # 06:00 in New York, weekdays
```

The run's message says when it was due on that clock, with the offset:
`{"due": "2026-11-23T06:00:00-05:00", "previous": "2026-11-20T06:00:00-05:00"}`. Daylight saving
follows the zone's rules: a time skipped in spring runs at the first minute after the gap, a time
repeated in autumn runs once
([nuance](../nuances/files.md#daylight-saving-a-skipped-time-runs-at-the-next-minute-a-repeated-time-runs-once-level-3)).

## Internal: from another interface

```yaml
# interfaces/adt-to-billing/interface.yaml
name: adt-to-billing
source: internal
destinations: { billing: { http: { api: billing, path: /charges }, script: billing.ts } }
```

An interface with `source: internal` receives what other interfaces route to it with
`destinations: { adt-to-billing: { interface: adt-to-billing } }`: stored in the same transaction that marks it sent
there, so nothing is lost or sent twice between the two
([routes](destinations.md#to-another-interface)).

`ductus new interface adt-to-billing --source internal` writes one to start from (HL7 unless
`--format` says otherwise) and prints what the sender adds, with the `output:` the format needs:

```text
it gets what other interfaces route to it: in the sending interface's interface.yaml, add
  destinations:
    adt-to-billing: { interface: adt-to-billing }
```

Until something routes to it, `ductus validate` warns that it will get nothing.

## Who may connect: `allow`

```yaml
# interfaces/adt-in/interface.yaml, in part
source:
  mllp:
    port: 6661
    allow: [10.20.30.0/24, 10.20.31.15, epic-bridge01.hospital.org]
```

`allow` on an MLLP or HTTP source lists who may connect: addresses, subnets and host names.
Anyone else is disconnected before a byte is read, before any TLS handshake, and logged once a
minute per address. **Without it, anyone who can reach the port may connect.**

- **Why**: it names the sending system, which "allow one connection only" (a habit from other
  engines) never did; a sender may open several connections, and its reconnect after a blip
  isn't refused ([nuance](../nuances/allow.md#an-allow-list-says-who-which-one-connection-only-never-did-level-2)).
- **Keep the firewall rules too**: each catches the other's mistakes
  ([nuance](../nuances/allow.md#its-defence-in-depth-next-to-the-firewall-level-2)).
- **List** the sender's addresses or subnet, its failover and DR hosts, and anything that relays
  for it. Host names are looked up at start and every 5 minutes, never per connection
  ([nuance](../nuances/allow.md#host-names-are-looked-up-at-start-and-every-5-minutes-level-3)). Behind
  a proxy or load balancer, the address seen is the proxy's.
- `ductus validate` warns when `about.from.hosts` names a sender the list would refuse.
- **HTTP interfaces on one port share one list**: it's checked before the request is read, so
  before its path is known; `validate` refuses a port whose interfaces disagree
  ([nuance](../nuances/allow.md#http-interfaces-on-one-port-share-its-allow-level-2)).
- **A sender that vanished** (a pulled cable, a paused virtual machine) is noticed in about 30
  seconds: every accepted connection has TCP keepalive on, so its lane isn't held by a dead
  connection for the operating system's two hours ([nuance](../nuances/allow.md#dead-connections-are-noticed-in-about-30-seconds-level-3)).

## How much a listener takes

```yaml
# interfaces/results-in/interface.yaml, in part
source:
  mllp:
    port: 6670
    max_message_mb: 48   # results with PDFs in OBX
```

- **`max_message_mb`** on an MLLP or HTTP source is the largest message it takes, in MB: 16
  unless it says otherwise, at most 63. A larger MLLP message closes its sender's connection with
  no ACK (it keeps the message and tries again) and an error in the log; a larger HTTP body is
  answered `413`. Nothing is stored or cut short. Raise it for feeds that carry documents
  ([nuance](../nuances/listeners.md#a-message-over-max_message_mb-is-refused-not-cut-level-2)).
- **Connections:** each listening port holds up to 1,000 at once (`listeners.max_connections` in
  [ductus.yaml](ductus-yaml.md#listeners-connections-and-fetch)); past it, new ones are closed
  before anything is read, so a flood on one port can't take the file descriptors every other
  interface needs ([nuance](../nuances/listeners.md#a-listener-holds-at-most-1000-connections-level-3)).
- **HTTP callers** have 30 seconds to send a request's head, and an idle kept-alive connection
  closes after 30 ([nuance](../nuances/listeners.md#an-http-caller-has-30-seconds-to-send-a-requests-head-and-an-idle-connection-closes-after-30-level-3)).

## Formats

[`format`](../reference/config/interface.md#format) is what the messages are, so the code gets
them parsed and keys (an ordering key, dedupe keys) can be read from them: `hl7` (the default),
`json`, `xml`, `text`, [`csv`](../reference/config/interface.md#formatcsv) or
[`fixed`](../reference/config/interface.md#formatfixed) (fixed-length records).

| Format | The code gets | Keys are written |
|---|---|---|
| `hl7` | Segments and fields (`msg.get("PID-3.1")`), numbered from 1 as the standard does | `PID-3.1`, `MSH-10` |
| `json` | The document | `order.id` |
| `xml` | The document | `Order/@id` |
| `csv` | Each row an object by column name (with a header line) or a list (without) | A column's name, or its number from 1 |
| `fixed` | Each record an object by field name | A field's name |
| `text` | The payload as a string | |

```yaml
# interfaces/claims-in/interface.yaml, in part
format:
  fixed:
    fields:
      - { name: mrn, width: 10 }
      - { name: last_name, width: 20 }
      - { name: amount, width: 10, align: right, pad: "0" }
```

`format: csv` alone means commas and a header line; `{ csv: { delimiter: "|", header: false } }`
for others.

[`output`](../reference/config/interface.md#output) is the format the code's results are written
in when it isn't `format`: HL7 in, JSON out to an API. A destination can set its own `output`
([destinations](destinations.md)). Default: the same as `format`.
