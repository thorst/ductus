# `interface.yaml`

`interface.yaml`: one interface's settings. Where its messages come from (`source`), how they're read (`format`), where they go (`destination`, or `destinations` for several), and how they're delivered, kept, watched and documented. Its code is in the `script` beside it.

Each interface has a folder of its own under `interfaces/`, holding this file, its code, its tests and sample messages. Only `name`, `source` and a destination must be given; everything else has a default that's safe to start with.

Schema for editors: `docs/schema/interface.json` (written into a project by `ductus types`). Files: `interfaces/**/interface.yaml`.

### `name`

**Type:** text · **Required**

The interface's name, as the database, the web UI, logs, alerts and routes (`destinations: { <name>: { interface: <name> } }`) know it. Use the folder's name, as `ductus new interface` does, and keep it short and stable: lower-case words joined by `-`.

Messages are stored under the name, so a renamed interface is a new one: the old name's history stays under the old name, and messages still waiting there are sent by nobody. Rename only when nothing is waiting. Required. Example: `name: adt-epic-to-lab`.

### `source`

**Type:** settings, below, or text · **Required**

Where messages come from: exactly one of `mllp`, `http`, `file`, `sftp`, `schedule` or `internal`, each with its own settings. Required. Example: `source: { mllp: { port: 6661 } }`.

### `source.mllp`

**Type:** settings, below

HL7 v2 over MLLP: the engine listens on `port`, and senders (an EHR, a lab system) connect and send. Each message is stored before its ACK goes back, so a sender that has its ACK never has to send it again. Example: `source: { mllp: { port: 6661 } }`.

### `source.mllp.host`

**Type:** text

The address to listen on: `0.0.0.0` (every IPv4 address of the server), `::` (every address, IPv6 too), one of the server's addresses, or `127.0.0.1` (this machine only, for testing). Default: `0.0.0.0`. Example: `host: 10.20.0.15`.

### `source.mllp.port`

**Type:** number · **Required**

The port senders connect to. Each MLLP source needs a port of its own; `ductus new interface` picks a free one from `ports.mllp` in ductus.yaml, and `ductus validate` reports two interfaces on one port. Required. Example: `port: 6661`.

### `source.mllp.tls`

**Type:** settings, below

Accept only TLS on this port: the engine presents the `certificate` named here, and with `clients`, senders must present one too. Senders on plain MLLP can't connect then, so agree on a date with them. Default: plain MLLP. Example: `tls: { certificate: ductus-mllp }`.

### `source.mllp.tls.certificate`

**Type:** text · **Required**

The certificate this listener presents: a `certificates:` entry in resources.yaml with the certificate and its key, for the name senders connect to. A certificate the engine can't use (expired, its key doesn't match) stops the start with the reason; renewed files are picked up within a minute, without a restart. Required. Example: `certificate: ductus-mllp`.

### `source.mllp.tls.clients`

**Type:** settings, below

Ask senders for a certificate of their own, and refuse any connection without one that `ca` issued and, with `subjects`, that names an allowed system. A client certificate says which system is connecting, beside `allow:`'s where from. Default: no client certificates asked for. Example: `clients: { ca: hospital-ca, subjects: ["CN=*.lab.hospital.org"] }`.

### `source.mllp.tls.clients.ca`

**Type:** text · **Required**

The CA that issues senders' certificates: a `certificates:` entry holding the CA's certificate (`ca_pem` or `ca_file`). Only certificates it issued are taken. Required. Example: `ca: hospital-ca`.

### `source.mllp.tls.clients.subjects`

**Type:** list of text

Which of that CA's certificates are taken: a certificate matching any one pattern. A pattern is `ATTR=value` parts separated by commas, all of which must match, with `*` and `?` wildcards and case ignored: `CN`, `O`, `OU`, `C`, `L`, `ST`, `DC`, or `DNS` for the certificate's DNS names. Needed when the CA issues certificates to more than your senders (a hospital-wide CA). Default: any certificate the CA issued. Example: `subjects: ["CN=bridges*.hospital.org", "O=Quest, OU=Lab"]`.

### `source.mllp.allow`

**Type:** list of text

Who may connect: addresses (`10.1.30.15`), subnets (`10.1.20.0/24`) and host names (looked up at start and every 5 minutes). Anyone else is disconnected before a byte is read and logged once a minute per address. A second line of defence beside the firewall, and the way to say "only the lab's interface engine". Default: anyone who can reach the port. Example: `allow: [10.1.20.0/24, epic-bridge01.hospital.org]`.

### `source.mllp.max_message_mb`

**Type:** number

The largest message taken, in MB (MiB). A sender's message over it closes its connection unanswered, with an error in the log naming the sender; the sender keeps the message and tries again, so the feed waits until someone raises this or the sender splits the message. Without a limit, a sender (or anyone who can reach the port) could fill the engine's memory with one message that never ends. Raise it for a feed that carries documents (a PDF in an OBX segment); at most 63, so a Ductus link (64 MB frames) can carry anything taken. Default: `16`. Example: `max_message_mb: 48`.

### `source.http`

**Type:** settings, below

An HTTP endpoint: the engine listens on `port` for requests to `path`. In `queue` mode the body is stored as a message and answered `202 Accepted`; in `respond` mode the code answers the request itself (a REST API, a lookup). Several HTTP interfaces can share a port with different paths, if they have the same `tls` and `allow`. Example: `source: { http: { port: 8080, path: /orders } }`.

### `source.http.host`

**Type:** text

The address to listen on: `0.0.0.0` (every IPv4 address of the server), `::` (every address, IPv6 too), one of the server's addresses, or `127.0.0.1` (this machine only). Default: `0.0.0.0`. Example: `host: 10.20.0.15`.

### `source.http.port`

**Type:** number · **Required**

The port to listen on. HTTP interfaces may share one (each with its own path); `ductus new interface` picks a free one from `ports.http` in ductus.yaml. Required. Example: `port: 8080`.

### `source.http.tls`

**Type:** settings, below

HTTPS only, presenting the `certificate` named here; with `clients`, callers must present one too. Interfaces sharing a port must name the same. Default: plain HTTP. Example: `tls: { certificate: ductus-api }`.

Its settings are those of [`source.mllp.tls`](#sourcemllptls).

### `source.http.allow`

**Type:** list of text

Who may connect: addresses, subnets and host names, as for MLLP. Checked before the request is read, so interfaces sharing a port must have the same list. Default: anyone who can reach the port. Example: `allow: [10.1.20.0/24]`.

### `source.http.path`

**Type:** text · **Required**

The path requests come to, starting with `/`. `{name}` parts match one path segment and are given to the code (`/patients/{mrn}` takes `/patients/12345`). Two interfaces on one port can't have the same method and path. Required. Example: `path: /patients/{mrn}`.

### `source.http.method`

**Type:** text

The HTTP method this interface answers: `GET`, `POST`, `PUT`, `PATCH` or `DELETE`. Default: `POST`. Example: `method: GET`.

### `source.http.mode`

**Type:** `queue`, `respond`

- `queue`: store the request body as a message, answer `202 Accepted` once it's stored, and deliver it like any other message. For senders that push data.
- `respond`: run the code on the request and send its result back as the response, at once. Nothing is stored or queued, and there's no destination; if something fails, the caller gets an error status and decides whether to try again. For REST APIs and lookups that other systems call and wait on.

Default: `queue`. Example: `mode: respond`.

### `source.http.max_message_mb`

**Type:** number

The largest request body taken, in MB (MiB). A larger one is answered `413 Payload Too Large` before it is stored or reaches the code, so the caller knows. Bodies are read whole into memory: the limit keeps one caller from filling it. Raise it for an API that takes documents (a FHIR bundle with attachments); at most 63, so a Ductus link (64 MB frames) can carry anything taken. Default: `16`. Example: `max_message_mb: 32`.

### `source.http.auth`

**Type:** settings, below

Who may call: named API keys, bearer tokens (JWT) from an identity provider, or both (either passes). A caller without one is answered `401` before the body is read. The code gets the caller's name in respond mode (`req.caller`). Default: anyone who can reach the port (with `allow` and `tls.clients` as the only checks). Example: `auth: { keys: { clinic-a: "${secret:CLINIC_A_KEY}" } }`.

### `source.http.auth.keys`

**Type:** names, each with text

Callers by name, each with its key (from a secret). A caller sends its key in `X-API-Key` (or `Authorization: ApiKey <key>`); the name is who it is to the code and the metrics. For a rotation, give the partner a second name with the new key, then remove the old one. Default: none. Example: `keys: { clinic-a: "${secret:CLINIC_A_KEY}", clinic-b: "${secret:CLINIC_B_KEY}" }`.

### `source.http.auth.jwt`

**Type:** settings, below

Bearer tokens (JWT) from an identity provider, checked against its published keys. Default: none. Example: `jwt: { jwks: "https://idp.example.org/.well-known/jwks.json", issuer: "https://idp.example.org", audience: ductus-orders }`.

### `source.http.auth.jwt.jwks`

**Type:** text · **Required**

Where the identity provider publishes its keys (a JWK Set). Read at the start, then hourly, and again (at most once a minute) when a token names a key it doesn't list. Required. Example: `jwks: "https://login.example.org/.well-known/jwks.json"`.

### `source.http.auth.jwt.issuer`

**Type:** text · **Required**

The `iss` every token must have: the provider's identifier. Required. Example: `issuer: "https://login.example.org"`.

### `source.http.auth.jwt.audience`

**Type:** text · **Required**

The `aud` every token must have (or list): this API's identifier at the provider. Required. Example: `audience: ductus-orders`.

### `source.http.auth.jwt.caller_claim`

**Type:** text

The claim that names the caller, for the code and the metrics. Default: `sub`. Example: `caller_claim: client_id`.

### `source.http.limit`

**Type:** settings, below

How many requests a minute each caller may make (each address, without `auth`), on this engine: over it, `429 Too Many Requests` with `Retry-After`. For a partner's runaway retry loop, or a quota you promised. Default: no limit. Example: `limit: { per_minute: 600 }`.

### `source.http.limit.per_minute`

**Type:** number · **Required**

Requests a minute each caller may make, at least 1. Required. Example: `per_minute: 600` (10 a second).

### `source.http.limit.burst`

**Type:** number

How many may come at once after a quiet spell. Default: a second's worth (`per_minute` / 60, at least 1). Example: `burst: 50`.

### `source.http.schema`

**Type:** text

A JSON Schema file (in the interface's folder) every request body must match, for `format: json`: a body it rejects is answered `400` with what's wrong, before it's stored or reaches the code, so the sender knows at once. Default: none. Example: `schema: order.schema.json`.

### `source.file`

**Type:** settings, below

Files dropped in a folder on this server (or a share it mounts): each file, or each record in it with `split: records`, becomes a message. A file is moved or deleted only after everything in it is stored. Example: `source: { file: { dir: in, pattern: "*.hl7" } }`.

### `source.file.server`

**Type:** text

The SFTP server to read from: an `sftp:` entry in resources.yaml, which holds its address and login. Only for `sftp` sources, and required there. Example: `server: lab_server`.

### `source.file.dir`

**Type:** text · **Required**

The folder to watch. A local folder is relative to the interface's folder unless written whole (`/data/inbound/lab`, or on Windows `D:\inbound\lab`, in single quotes); an SFTP folder is relative to the folder the login starts in. Only files directly in it are read, not subfolders. Required. Example: `dir: inbound`.

### `source.file.pattern`

**Type:** text

Which file names to pick up, with `*` (any characters) and `?` (one character). Names starting with `.` are never picked up, since writers often use them for files still being written. Default: `*` (every file). Example: `pattern: "ADT_*.hl7"`.

### `source.file.poll`

**Type:** duration

How often the folder is looked at, at least `100ms`. A file is picked up once its size and time are the same at two looks in a row, so a file still being written is never read half-done: a file appears one to two polls after its writer finishes. Lower it for quicker pickup; on SFTP each look is a listing on the server. Default: `10s`. Example: `poll: 30s`.

### `source.file.marker`

**Type:** text

Pick a file up only once a marker file next to it exists: with `marker: .done`, `a.csv` is read once `a.csv.done` appears. For writers that say when they're finished (many mainframe and batch jobs do); the file is then read at the next look, without waiting for it to stop changing. The marker goes with the file. Default: none (wait until the file stops changing). Example: `marker: .done`.

### `source.file.after`

**Type:** `move`, `delete`

What happens to a file once everything in it is stored: `move` it to `archive_dir`, or `delete` it. Moving keeps a copy to look at or drop in again; the engine never deletes what it moved, so clean the archive yourself. Default: `move`. Example: `after: delete`.

### `source.file.archive_dir`

**Type:** text

Where `after: move` puts files, relative to the interface's folder (or the SFTP login folder) unless written whole. Default: `archive` inside `dir`. Example: `archive_dir: /data/archive/lab`.

### `source.file.split`

**Type:** `none`, `records`

- `none`: each file is one message.
- `records`: each record in a file is a message, read as a stream, so a file of any size works: an HL7 batch file is split at each MSH, CSV at each row (the header line kept with every row), fixed-length, text and JSON Lines at each line. If the engine stops halfway, it carries on from the last record stored.

A file as one message is limited to 256 MB; split bigger ones. XML files are always one message each. Default: `none`. Example: `split: records`.

### `source.file.pgp`

**Type:** settings, below

OpenPGP: decrypt each file with our key (`decrypt:`), and take only files signed by the partner's key (`verify:`), both `pgp:` entries in resources.yaml. Nothing in a file is stored until its signature is checked. A file that isn't encrypted to our key, isn't signed by theirs, or was damaged is stored quarantined as received, with why, moved like any file, and the next file is read. `split: records` works on the decrypted text. Default: files are read as they are. Example: `pgp: { decrypt: ours, verify: payer }`.

### `source.file.pgp.decrypt`

**Type:** text

Decrypt each file with this key of ours (a `pgp:` entry with `private_key_file` or `private_key`). A file that isn't encrypted, or isn't encrypted to this key, is stored quarantined with why, and the next file is read. Armored and binary files both work. Default: files aren't decrypted. Example: `decrypt: ours`.

### `source.file.pgp.verify`

**Type:** text

Accept only files signed by this partner's key (a `pgp:` entry): a file with no signature, or a signature by any other key, or one that doesn't match the file, is stored quarantined with why. Default: signatures aren't checked. Example: `verify: payer`.

### `source.sftp`

**Type:** settings, below

Files on an SFTP server, named by `server` (an `sftp:` entry in resources.yaml); the same options as `file`. The engine logs in, picks up what's ready, and moves or deletes it on the server. Example: `source: { sftp: { server: lab_server, dir: outbound } }`.

Its settings are those of [`source.file`](#sourcefile).

### `source.schedule`

**Type:** settings, below

No input: the code runs on a timer (`every` or `cron`) and what it returns becomes the message, for jobs that pull (a nightly query, an API polled every few minutes). A run is skipped while the previous one is still waiting. Needs a `script`. Example: `source: { schedule: { cron: "0 2 * * *" } }`.

### `source.schedule.every`

**Type:** duration

Run at start, then at this interval: for polling (an API every `5m`). Give this or `cron`, not both. Example: `every: 15m`.

### `source.schedule.cron`

**Type:** text

Run at the times a five-field cron expression gives (minute, hour, day of month, month, day of week), on the clock of `timezone`: for jobs at a time of day. Runs missed while the engine was down are made up by one run at start, not one per missed time. Give this or `every`. Example: `cron: "0 2 * * *"` (02:00 every day).

### `source.schedule.timezone`

**Type:** time zone (America/Chicago)

The time zone `cron` is read in, as an IANA name: for a partner in another zone (a file a New York payer posts at 06:00 their time). Daylight saving follows the zone's rules: a time skipped in spring runs at the first minute after the gap, a time that repeats in autumn runs once. Only with `cron` (`every` counts elapsed time, which no zone changes). Default: ductus.yaml's `timezone`, else the server's zone. Example: `timezone: America/New_York`.

### `source.link`

**Type:** settings, below

Messages from another Ductus engine's `ductus:` destination, over the Ductus link (docs/link-protocol.md): many in flight on one connection, in order per ordering key, each stored once whatever breaks. They arrive on the engine's one link port (`link:` in ductus.yaml), not a port of the interface's own. Example: `source: { link: { from: ["CN=ductus-a.hospital.org"] } }`.

### `source.link.from`

**Type:** list of text · **Required**

The sending engines whose messages this interface takes, by their certificates (issued by `link.tls.clients.ca` in ductus.yaml): patterns as a TLS listener's `clients.subjects` (`CN=...`, `O=..., OU=...`, `DNS=...`, with `*` and `?`). Any other engine is refused at its `hello`, with the reason on its destination. Required. Example: `from: ["CN=ductus-a.hospital.org"]`.

### `source.link.contract`

**Type:** settings, below

What this interface takes, said to each sending engine when it connects: the sender compares it with what it sends and names what differs (format and ordering key always; `types` and `version` when both sides declare them). Default: format and key only, and a difference warns. Example: `contract: { types: [ADT], version: "2.5.1", on_mismatch: refuse }`.

### `source.link.contract.types`

**Type:** list of text

The message types sent (on a destination) or taken (on a link source), as MSH-9 reads: `ADT^A01`, or `ADT` for every ADT event. Default: not declared (not compared). Example: `types: [ADT^A01, ADT^A08]`.

### `source.link.contract.version`

**Type:** text

The HL7 version sent or expected (MSH-12). Default: not declared (not compared). Example: `version: "2.5.1"`.

### `source.link.contract.on_mismatch`

**Type:** `warn`, `refuse`

On a link source only: what a difference does.

- `warn`: the stream is taken; both engines log what differs once per connection, and the sender's destination page lists it.
- `refuse`: the stream is refused with what differs: the sender's messages wait, its destination stalls with the reason, and its alert fires.

Default: `warn`. Example: `on_mismatch: refuse`.

### `source.link.signed`

**Type:** settings, below

Check what each engine on a message's way signed (`sign: true` on their `ductus` destinations): that it comes from the engine it says, through the engines it says, and that nobody changed it without signing for that.

Without it, signatures that come are kept and passed on, and not checked. Use it where a message comes through another engine (A to B to C): TLS already proves who the neighbour is, this proves who was before it. Default: not checked. Example: `signed: { ca: sites-ca, origins: ["CN=ductus-a.hospital.org"], on_failure: refuse }`.

### `source.link.signed.ca`

**Type:** text · **Required**

The CA (a `certificates:` entry in resources.yaml) that issued the certificates of every engine on the way, not only the sending one's. Required. Example: `ca: sites-ca`.

### `source.link.signed.origins`

**Type:** list of text

The engines a message may come from first, by their certificates: patterns as in `from`. Default: any engine whose certificate `ca` issued. Example: `origins: ["CN=ductus-a.hospital.org"]`.

### `source.link.signed.on_failure`

**Type:** `warn`, `refuse`

What a message gets that isn't signed, or whose signatures don't check out.

- `warn`: it's taken; its page says what's wrong, the log says so once a minute, and `ductus_link_unproven_total` counts it. Start here: it shows what would be refused.
- `refuse`: it isn't taken. The sending engine quarantines it with the reason, and the messages after it go on.

Default: `warn`. Example: `on_failure: refuse`.

### `script`

**Type:** text

The TypeScript file with the interface's code, relative to its folder, for the destinations that have no `script:` of their own: it exports `transform(msg, meta)`, plus any function a destination names with `transform:`.

Most interfaces give each destination a file of its own instead (`script:` on the destination), sharing helpers by importing them; this one is then left out, or kept for what several destinations run. An HTTP source in `respond` mode needs it: its function makes the answer. `ductus validate` type-checks it and the engine loads it at start. A destination with no code anywhere gets messages as they came. Example: `script: transform.ts`.

### `format`

**Type:** hl7, json, xml, text, csv, or { csv | xml | fixed: options }

What the messages are, so the code gets them parsed and keys can be read: `hl7`, `json`, `xml`, `text`, `csv` or `fixed` (fixed-length records, with their fields' widths).

`hl7` gives the code segments and fields (`msg.get("PID-3.1")`); `json` and `xml` a document; `csv` rows (objects by column name with a header line); `fixed` an object per record; `text` the payload as a string. An MLLP source always carries HL7. What the code returns is written in this format too, unless `output` says otherwise. Default: `hl7`. Example: `format: { csv: { delimiter: "|" } }`.

### `format.xml`

**Type:** settings, below

XML with its options (`names`). `format: xml` alone matches names by their local name, whatever the prefix. Example: `format: { xml: { names: qualified } }`.

### `format.xml.names`

**Type:** `local`, `qualified`

How element and attribute names in paths (keys, and `get`, `find`, `set` in code) match the document's:

- `local`: by the name without its namespace prefix, on both sides: `Patient` matches `<Patient>`, `<hl7:Patient>` and `<v3:Patient>`, so a sender changing its prefixes changes nothing. A prefix written in a path is ignored when matching (and kept on elements `set` creates).
- `qualified`: exactly as written, prefix included: `hl7:Patient` matches only `<hl7:Patient>`. For documents where the same local name means different things under two prefixes (a filter on the namespace's attribute often does it too).

Default: `local`. Example: `format: { xml: { names: qualified } }`.

### `format.csv`

**Type:** settings, below

Delimited text with its options (`delimiter`, `header`). `format: csv` alone means commas and a header line. Example: `format: { csv: { delimiter: "|", header: false } }`.

### `format.csv.delimiter`

**Type:** text

The one character between fields: `,`, `|`, `;` or a tab (`"\t"`). Quote it in YAML. Default: `","`. Example: `delimiter: "|"`.

### `format.csv.header`

**Type:** `true` or `false`

Whether the first line holds the column names. With it, each record is an object by column name (`row.mrn`) and keys name columns; without it, each record is a list of fields and keys are column numbers from 1. Default: `true`. Example: `header: false`.

### `format.fixed`

**Type:** settings, below

Fixed-length records: each field at a set column and width, listed in `fields`. Each line of a file is a record. Example: `format: { fixed: { fields: [{ name: mrn, width: 10 }, { name: name, width: 30 }] } }`.

### `format.fixed.fields`

**Type:** list of settings, below · **Required**

The record's fields, in order, each with its `name` and `width`: what the code sees as the record's properties, and what's written back in the same columns. At least one. Example: `fields: [{ name: mrn, width: 10 }, { name: last_name, width: 20 }]`.

### `format.fixed.fields.name`

**Type:** text · **Required**

The field's name, as the code reads it (`record.mrn`) and as keys name it. Required. Example: `name: mrn`.

### `format.fixed.fields.width`

**Type:** number · **Required**

How many characters the field takes, at least 1. Required. Example: `width: 10`.

### `format.fixed.fields.start`

**Type:** number

The column the field starts at, counting from 1, for layouts with gaps or fields out of order. Default: right after the previous field (1 for the first). Example: `start: 41`.

### `format.fixed.fields.align`

**Type:** `left`, `right`

When writing: `left` pads after the value (names), `right` before it (amounts, numbers). Default: `left`. Example: `align: right`.

### `format.fixed.fields.pad`

**Type:** text

When writing: the character that fills the field's unused width. Default: a space. Example: `pad: "0"` (amounts as `0000012.50`).

### `format.fixed.trim`

**Type:** `true` or `false`

Remove the padding around each field's value when reading (`"SMITH     "` reads as `"SMITH"`). Turn it off where spaces are part of the value. Default: `true`. Example: `trim: false`.

### `output`

**Type:** hl7, json, xml, text, csv, or { csv | xml | fixed: options }

The format the code's results are written in, when it isn't `format`: an HL7 feed turned into JSON for an API, a CSV file turned into HL7. Same values as `format`. A destination can set its own `output`. Default: the same as `format`. Example: `output: json`.

Its settings are those of [`format`](#format).

### `ordering`

**Type:** settings, below

Which messages must be delivered in the order they arrived: those with the same `key` (one patient's), in lanes spread over the workers. Without it, the whole interface is one lane, delivered strictly in arrival order. Default: no key (one lane). Example: `ordering: { key: PID-3.1 }`.

### `ordering.key`

**Type:** path, { regex }, { script }, or a list of them

The field whose value decides which messages stay in order with each other, as a key path in the interface's `format`: usually the patient (`PID-3.1`, the MRN), or an order or account. Messages with the same value are delivered in arrival order; different values can overtake each other, so one patient's failing message doesn't hold up everyone.

Paths read real feeds' values without code:

- HL7: a repetition `PID-3[2].1`; the repetition whose component says what it is `PID-3[.5=MR].1`, with alternatives tried in order `PID-3[.5=MR|.4=HOSP].1`; a subcomponent `PID-3.4.1`.
- JSON: an array's item by a field `identifier[system=urn:oid:1.2.3].value`.
- XML: an element by an attribute or a child's text `id[@root=2.16.840.1]/@extension`; names match by their local name, whatever the prefix (the format's `names`).
- Any format: `{ regex: 'MRN=(\d+)' }` over the message's text (the first group).
- What no path says: a function of the interface's own, `{ script: key.ts }` (the function `key` it exports; `{ script: key.ts, function: mrn }` for another). It gets the decoded message and returns the key, synchronously: it runs while the sender waits for its ACK. One that throws, or runs past 50 ms, gets its message stored quarantined with why.

Several values together are a list: `key: [MSH-4, PID-3.1]` (one patient of one facility); it reads empty when any of them does. The code reads the same paths (`msg.get`, `getPath`).

Choose the narrowest value correctness allows: by patient for ADT, by order for results. A message whose key is empty goes to the lane of the empty value. Without a key, the whole interface is delivered in one strict order, one message at a time per destination. Changing it (or adding or removing it) with messages waiting is safe: they're sent first, before any new message. Default: none. Example: `key: PID-3[.5=MR].1`.

### `ordering.partitions`

**Type:** number

How many lanes messages are spread over by their `key`. Messages with the same key value always go to the same lane, and each lane is delivered strictly in arrival order, so more lanes let more patients' messages move at once while each patient's stay in order. Without a `key` this is ignored: the whole interface is one lane.

The lanes are divided among the workers (one per destination in the shared pool; `workers` with `isolation: dedicated`), and a worker with no lane has nothing to do. The default suits up to 64 workers; to give N workers 64 lanes each, use `64 * N`.

Change it whenever you need to, up or down, with messages waiting or not, by a restart or a handover: new messages go to the new lanes at once, the messages waiting in the old lanes are sent first, and a key's new messages wait behind its older ones, so nothing is held at the sender, sent twice or reordered. Changing `key` works the same way. Default: `64`. Example: `ordering: { key: PID-3.1, partitions: 128 }`.

### `isolation`

**Type:** `shared`, `dedicated`, `process`

Where the interface's code runs.

- `shared`: on the engine's shared pool, one thread per CPU core, each running many interfaces. Cheap: most interfaces belong here.
- `dedicated`: on threads of its own (`workers` of them, each with its own copy of the JavaScript engine), so its load and its runaways touch no other interface, and it can have database connections of its own (`dedicated_pools`).
- `process` (1.1.8): in a process of its own, a child of the engine's, so even code that brings the JavaScript engine itself down (a native module's crash, an out-of-memory V8 can't stop) ends only that process: the engine starts it again and retries the message, and quarantines one that ended it three times in a row.

Use `dedicated` for a busy interface that needs more than one worker (with an ordering `key`, so there are lanes to share out), or for heavy code. Use `process` only for code you don't trust to stay inside its isolate's limits: each of its `workers` (default 1) is a process (about 60 MB) with database connections of its own, and every message costs a pipe's round trip; not with respond mode. It adds no speed over `dedicated` with the same `workers` (each JavaScript engine already runs on its own thread, in parallel). Each dedicated worker costs a thread and up to `isolates.heap_mb` of memory. Default: `shared`. Example: `isolation: dedicated`.

### `workers`

**Type:** number

How many workers a dedicated or process interface has, each a thread with its own JavaScript engine (with `isolation: process`, each in a process of its own), taking a share of the lanes (`ordering.partitions`). Not with `isolation: shared`.

More workers help only with an ordering `key` (without one there's a single lane, and one worker does everything), and only up to the number of lanes (64 by default). How many help depends on what limits a message: when it's your code's CPU time, up to about the number of cores (past that they wait for each other); when it's the receiver's answer, each worker waits on its own connection, so N workers deliver about N times one worker's rate, past the number of cores too (measured with a receiver taking 40 ms: 23 messages a second with 1 worker, 188 with 8, 1,466 with 64 on 8 cores), at about 6 MB of memory each (about 60 MB each with `isolation: process`). Default: `4` when dedicated, `1` in a process. Example: `workers: 8`.

### `dedicated_pools`

**Type:** names, each with number

Database connections of the interface's own, by resources.yaml database name: `{ patient_db: 4 }` gives it 4 connections to `patient_db` that no other interface uses. Only with `isolation: dedicated`.

Its `db("patient_db")` calls use these first, so a busy interface can't take every connection of the shared pool (`max_connections`) from the others, nor theirs from it. Add them when a dedicated interface's lookups queue for connections, or when it must keep working while other interfaces are busy. Default: none. Example: `dedicated_pools: { patient_db: 4 }`.

### `durability`

**Type:** `strict`, `relaxed`

When a sender gets its acknowledgement (ACK, or HTTP 202): after the message is safely on the database's disk, or as soon as the database has it.

- `strict`: the ACK waits until the database has flushed the message to disk. Once a sender has its ACK, the message survives a crash or power loss of any machine.
- `relaxed`: the ACK goes out without waiting for the flush. One sender connection can go much faster: with `strict` it can't send faster than one message per disk flush (about 400 a second at 2.4 ms a flush; `ductus doctor` measures yours). The cost: if the *database server* crashes or loses power, the last fraction of a second of acknowledged messages is lost, and the sender won't resend them because it has its ACK. An engine crash alone loses nothing in either mode.

Use `relaxed` only where one connection's peak is more than the disk allows and a lost message can be recovered another way (a resend from the source system, a nightly reconciliation). Before that, try a faster disk or more sender connections, which share flushes. Default: `strict`. Example: `durability: relaxed`.

### `pool`

**Type:** text

Which members of a cluster run this interface (1.2.5, the official build's clustering): those started with `--pool` naming it. A member runs only its pools' interfaces: it listens for them, stores what they receive and reads their lanes; members of other pools never touch them.

Use it to keep a busy or critical feed on machines of its own (an Epic ADT feed that must never wait behind a nightly batch), or a feed that needs a host's network (a VPN to one vendor) on the hosts that have it. A pool is a name, nothing to declare first: 1 to 63 lower-case letters, digits, `-` or `_`. Interfaces without it are in the pool `default`, which members started without `--pool` run. A route (`destinations: { b: { interface: b } }`) stores into its target on the member that sends it, so both ends must be in one pool. An engine outside a cluster runs every interface, whatever its pool. Default: none (the pool `default`). Example: `pool: epic`.

### `destinations`

**Type:** names, each with a connector (mllp, file, sftp, http, interface) and options

Where messages go, each by a name you choose (lower-case letters, digits, `-` and `_`): the name the web UI, alerts, `ductus pause adt-in lab` and the history show. Each gets every message and is delivered independently: its own queue, order, retries and pause, so one that's down holds up only itself. Each prepares the original message with its own code (`script:` on the destination, or the interface's `script` and its `transform:` function).

A message is finished once every destination is done with it. Adding a destination later gives it only the messages still in flight, not older ones; removing one, or renaming it, filters what was waiting for it. Choose names that say where it goes (`lab`, `billing`), not `default` or `out`. An HTTP source in `respond` mode has none: its answer is the result. Required otherwise. Example: `destinations: { lab: { mllp: { host: lab.hospital.org, port: 7001 } }, archive: { file: { dir: archive } } }`.

### `destinations.<name>.script`

**Type:** text

This destination's code: a TypeScript file relative to the interface's folder, exporting `transform(msg, meta)` (or the function `transform:` names). The standard shape: one file per destination, so each destination's code reads on its own however many there are; helpers they share go in another file both import (module-level values in a destination's own file are its own). Each destination runs its code on the message as it was received, never on another destination's result.

Without it, the destination runs the interface's `script`, or gets messages as they came when there's none. Default: none. Example: `script: lab.ts`.

### `destinations.<name>.transform`

**Type:** text

The exported function that prepares messages for this destination, in its `script` (or the interface's): for several destinations sharing one file, or a name that says more. Default: `transform`. Example: `transform: toBilling`.

### `destinations.<name>.when`

**Type:** paths to values

Which messages this destination gets, said without code: paths in the interface's `format` (the same paths as `ordering.key`), each with the value it must read, a list of values (any one), or `{ not: … }` (none of them). Every condition must hold. A message that fails one is filtered for this destination with the reason (`when: MSH-9.2 is "A08", not A01 or A03`), as `kill()` does, so the message's page says why the receiver didn't get it; other destinations are unaffected.

It's checked before the destination's code runs, on the message as it was received: a message it filters costs no call into the code, and with `script` too, the code sees only what `when` let through. Use it for routing a reader should see at a glance (event types, facilities, a patient class); use code for anything more (conditions joined by "or", comparisons, lookups). Paths read empty when the field is missing, so `{ not: "" }` means "has a value". `ductus validate` warns when the interface's fixtures show no message it lets through. Default: none, every message. Example: `when: { MSH-9.2: [A01, A03] }`.

### `destinations.<name>.when.<name>.not`

**Type:** list of text or number or `true` or `false`, or text or number or `true` or `false`

Any value but this one (or none of these): `{ not: "" }` means the path has a value.

### `destinations.<name>.output`

**Type:** hl7, json, xml, text, csv, or { csv | xml | fixed: options }

### `destinations.<name>.output.xml`

**Type:** settings, below

XML with its options (`names`). `format: xml` alone matches names by their local name, whatever the prefix. Example: `format: { xml: { names: qualified } }`.

Its settings are those of [`format.xml`](#formatxml).

### `destinations.<name>.output.csv`

**Type:** settings, below

Delimited text with its options (`delimiter`, `header`). `format: csv` alone means commas and a header line. Example: `format: { csv: { delimiter: "|", header: false } }`.

Its settings are those of [`format.csv`](#formatcsv).

### `destinations.<name>.output.fixed`

**Type:** settings, below

Fixed-length records: each field at a set column and width, listed in `fields`. Each line of a file is a record. Example: `format: { fixed: { fields: [{ name: mrn, width: 10 }, { name: name, width: 30 }] } }`.

Its settings are those of [`format.fixed`](#formatfixed).

### `destinations.<name>.retry`

**Type:** settings, below

### `destinations.<name>.retry.max_attempts`

**Type:** number

Give up after this many failed delivery attempts and quarantine the message ("gave up after N attempts: …"). While a message is being retried it holds up its lane, so set this where a person looking at it beats waiting for the receiver (a receiver that refuses some messages for good with errors that look temporary). Leave it unset where every message must get there once the receiver is back. The code's own temporary errors (a database down) are always retried. Default: no limit. Example: `max_attempts: 10`.

### `destinations.<name>.retry.initial_backoff`

**Type:** duration

The first wait after a failure; each later one doubles, up to `max_backoff`. Default: `1s`. Example: `initial_backoff: 5s`.

### `destinations.<name>.retry.max_backoff`

**Type:** duration

The longest wait between tries: how soon after a receiver comes back the waiting messages start moving, at worst. Default: `1m`. Example: `max_backoff: 5m`.

### `destinations.<name>.rate_limit`

**Type:** settings, below

### `destinations.<name>.rate_limit.per_minute`

**Type:** number · **Required**

How many messages a minute the destination may be sent, at least 1: what the receiver (or its vendor's quota) allows. Required. Example: `per_minute: 600` (10 a second).

### `destinations.<name>.rate_limit.mode`

**Type:** `average`, `hard`

- `average`: messages go at `per_minute` on average, and up to `burst` may go at once after a quiet spell (a token bucket).
- `hard`: never more than `per_minute` in any one calendar minute, for quotas counted that way.

Default: `average`. Example: `mode: hard`.

### `destinations.<name>.rate_limit.burst`

**Type:** number

With `mode: average`: how many may go at once after a quiet spell. Lower it for a receiver that can't take a burst at all. Default: `per_minute`. Example: `burst: 20`.

### `destinations.<name>.rate_limit.over_limit`

**Type:** `wait`, `drop`

What happens to messages over the limit: `wait` (they're held, in order, until they're allowed) or `drop` (they're filtered, with the reason, and never sent). Drop only what is worthless late, such as frequent status updates where the next one replaces the last. Default: `wait`. Example: `over_limit: drop`.

### `destinations.<name>.save_output`

**Type:** `true` or `false`

### `destinations.<name>.application`

**Type:** text

The receiving application, when this destination's differs from `about.to` (an interface that sends to several systems). `ductus impact` and the web UI use it. Default: `about.to.application`. Example: `application: Sunquest Lab`.

### `destinations.<name>.vendor`

**Type:** text

The receiving application's vendor, when this destination's differs from `about.to`. Default: `about.to.vendor`. Example: `vendor: Sunquest`.

### `destinations.<name>.owner`

**Type:** text

Who to ask about this destination, when it isn't the interface's `about.owner` (its code or its receiver is another team's): best written as an email address. Alert rules that send to `owner` reach them for this destination's alerts. Default: `about.owner`. Example: `owner: billing-it@hospital.org`.

### `destinations.<name>.monitor`

**Type:** settings, below

A destination's own expectations (`monitor:` on the destination).

### `destinations.<name>.monitor.behind`

**Type:** messages, age, or { messages, age }

When this destination's queue counts as behind, in place of the interface's `monitor.behind`: `500`, `10m`, or `{ messages: 500, age: 10m }`. Default: the interface's. Example: `behind: 2h`.

### `destinations.<name>.monitor.behind.messages`

**Type:** number

Behind once this many messages wait for the destination, at least 1. Default: no count limit. Example: `messages: 500`.

### `destinations.<name>.monitor.behind.age`

**Type:** text

Behind once the oldest waiting message has waited this long, at least `1s`. Default: no age limit. Example: `age: 10m`.

### `destinations.<name>.custom`

**Type:** names and values of your own

Your company's documentation fields for this destination (those whose `applies_to` in `docs-schema.yaml` includes `destination`). Default: none. Example: `custom: { analyst: ana@hospital.org }`.

### `destinations.<name>.fallback`

**Type:** `after` and a connector (mllp, file, sftp, http)

### `destinations.<name>.fallback.after`

**Type:** text

How long the destination's sends must have failed before its messages go to the fallback. A receiver's restart usually takes less; what goes to the fallback the receiver never gets. Default: `5m`. Example: `after: 2m`.

### `destinations.<name>.fallback.mllp`

**Type:** settings, below

Send each message over MLLP to a receiver (a lab system, another interface engine) and wait for its ACK: AA is delivered, AE is tried again, AR follows `on_reject`. One connection, kept open between messages. Example: `mllp: { host: lab.hospital.org, port: 7001 }`.

### `destinations.<name>.fallback.mllp.host`

**Type:** text · **Required**

The receiver's host name or address. With `tls`, its certificate must be for this name. Required. Example: `host: lab.hospital.org`.

### `destinations.<name>.fallback.mllp.port`

**Type:** number · **Required**

The receiver's port. Required. Example: `port: 7001`.

### `destinations.<name>.fallback.mllp.timeout`

**Type:** duration

How long one send may take: connecting if needed, sending, and waiting for the ACK. Past it the connection is dropped and the message tried again later (it may have arrived: receivers that dedupe on MSH-10 take care of the repeat). Raise it for a receiver that is slow to answer; on Windows keep it above `2s`. Default: `10s`. Example: `timeout: 30s`.

### `destinations.<name>.fallback.mllp.ack`

**Type:** `wait`, `none`

- `wait`: wait for the receiver's ACK before the next message; the message counts as delivered only on AA.
- `none`: send and carry on without reading an answer, for the rare receiver that never sends ACKs. Nothing then tells the engine a message was refused or lost.

Default: `wait`. Example: `ack: none`.

### `destinations.<name>.fallback.mllp.on_reject`

**Type:** `quarantine`, `retry`

What an AR (the receiver rejects the message) does: `quarantine` it for a person to look at, or `retry` it like an AE, for receivers that answer AR when they're busy or half-down. A message that keeps being refused holds up its lane while it's retried. AE is always tried again. Default: `quarantine`. Example: `on_reject: retry`.

### `destinations.<name>.fallback.mllp.tls`

**Type:** true, or { ca, certificate }

Send over TLS. `true` trusts the certificates this server trusts (the system's store); `{ ca, certificate }` also trusts the CA named by `ca`, and presents the client certificate named by `certificate`, both `certificates:` entries in resources.yaml. A receiver whose certificate isn't trusted or isn't for `host` is refused and tried again later, with the reason in the log and on the destination. Default: plain MLLP. Example: `tls: { ca: hie-ca, certificate: ductus-client }`.

### `destinations.<name>.fallback.mllp.tls.ca`

**Type:** text

A CA to trust for this receiver besides the ones this server trusts: a `certificates:` entry in resources.yaml holding the CA's certificate, for a receiver whose certificate comes from a private CA. Default: the system's trusted CAs only. Example: `ca: hie-ca`.

### `destinations.<name>.fallback.mllp.tls.certificate`

**Type:** text

The client certificate to present, for receivers that ask for one (mutual TLS): a `certificates:` entry with its key. Renewing its files takes effect without a restart. Default: none. Example: `certificate: ductus-client`.

### `destinations.<name>.fallback.file`

**Type:** settings, below

Write each message as a file in a folder of this server (or a share it mounts), named by the message's id and the output format (`1234.hl7`). Files are written under a hidden temporary name and renamed when complete, so a reader never sees half a file. Example: `file: { dir: outbound }`.

### `destinations.<name>.fallback.file.dir`

**Type:** text · **Required**

The folder to write to, made if missing (by the first message, and again by the next one if someone deletes it). Relative to the interface's folder unless written whole. Required. Example: `dir: /data/outbound/lab`.

### `destinations.<name>.fallback.file.pgp`

**Type:** settings, below

OpenPGP: sign each file with our key (`sign:`) and encrypt it to the partner's (`encrypt:`), both `pgp:` entries in resources.yaml; the name gains `.pgp` (`.asc` with `armor: true`). A key that can't be used (expired, say) leaves the message waiting and retried, with why. Default: written as it is. Example: `pgp: { encrypt: payer, sign: ours }`.

### `destinations.<name>.fallback.file.pgp.encrypt`

**Type:** text

Encrypt each file to this partner's key (a `pgp:` entry): only they can read it. The file's name gains `.pgp` (`.asc` with `armor: true`). Default: not encrypted. Example: `encrypt: payer`.

### `destinations.<name>.fallback.file.pgp.sign`

**Type:** text

Sign each file with this key of ours (a `pgp:` entry with `private_key_file` or `private_key`), so the partner can tell it came from us. Default: not signed. Example: `sign: ours`.

### `destinations.<name>.fallback.file.pgp.armor`

**Type:** `true` or `false`

Write the file as ASCII armor (`-----BEGIN PGP MESSAGE-----`, named `.asc`) rather than binary (`.pgp`), for partners whose tools ask for it. Default: `false`. Example: `armor: true`.

### `destinations.<name>.fallback.file.flush`

**Type:** `true` or `false`

Flush each file, and the folder that names it, to the disk before its message counts as delivered, so a power cut right after can't leave a delivered message without its file (or with an empty one). It costs a few milliseconds a file (3.7-7.2 ms measured, 0.05-0.1 ms without), so one lane writes at most about 140-270 files a second. Turn it off only for a folder whose files can be lost in a crash of this machine: a scratch copy, a test's, one the receiver also gets another way. Default: `true`. Example: `flush: false`.

### `destinations.<name>.fallback.sftp`

**Type:** settings, below

Write each message as a file on an SFTP server, named like the `file` destination's. Files are written under a temporary name and renamed when complete, so a reader on the server never sees half a file. Example: `sftp: { server: lab_server, dir: inbound }`.

### `destinations.<name>.fallback.sftp.server`

**Type:** text · **Required**

The SFTP server: an `sftp:` entry in resources.yaml, which holds its address and login. Required. Example: `server: lab_server`.

### `destinations.<name>.fallback.sftp.dir`

**Type:** text · **Required**

The folder on the server to write to, relative to the folder the login starts in unless written whole. Required. Example: `dir: inbound/adt`.

### `destinations.<name>.fallback.sftp.pgp`

**Type:** settings, below

OpenPGP, as on the `file` destination: `sign:` with our key, `encrypt:` to the partner's, `armor:` for text. Default: written as it is. Example: `pgp: { encrypt: payer, sign: ours }`.

Its settings are those of [`destinations.<name>.fallback.file.pgp`](#destinationsnamefallbackfilepgp).

### `destinations.<name>.fallback.sftp.flush`

**Type:** `true` or `false`

Ask the server to flush each file to its disk before its message counts as delivered, where it can (OpenSSH's `fsync@openssh.com`; a server without it is trusted with its own disk). One more round trip a file. Turn it off only where a file lost in a crash of the server can be sent again another way. Default: `true`. Example: `flush: false`.

### `destinations.<name>.fallback.http`

**Type:** settings, below

Send each message as an HTTP request (POST unless `method` says otherwise) to a `url`, or to a `path` under an API from resources.yaml (`api: billing`, which brings its URL, headers, timeout and TLS). A 2xx answer is delivered; 408, 429, 5xx and network errors are tried again; any other 4xx is quarantined (the receiver refused this message). Example: `http: { api: billing, path: /charges }`.

### `destinations.<name>.fallback.http.url`

**Type:** text

The address to send to, `https://` or `http://`. Give this or `api`, not both. A token in it, or in `headers`, belongs in a secret: `${secret:NAME}`. Example: `url: "https://lab.example.org/api/orders"`.

### `destinations.<name>.fallback.http.api`

**Type:** text

An `apis:` entry in resources.yaml to send through: it brings the base URL, headers (an `Authorization` token) and timeout, so the same API is set up once for every interface and each environment. Give this or `url`. Example: `api: billing`.

### `destinations.<name>.fallback.http.path`

**Type:** text

With `api`: the path under its URL (`/charges` under `https://billing/api/v2`). Default: the API's URL itself. Example: `path: /charges`.

### `destinations.<name>.fallback.http.method`

**Type:** text

The HTTP method: `POST`, `PUT`, `PATCH`, or any other the receiver expects. Default: `POST`. Example: `method: PUT`.

### `destinations.<name>.fallback.http.headers`

**Type:** names, each with text

Headers sent with every request, added to the API's (and replacing an API header of the same name). Put tokens in secrets. Default: none (the API's, with `api`). Example: `headers: { X-Facility: north }`.

### `destinations.<name>.fallback.http.timeout`

**Type:** duration

How long a request may take before it's given up and tried again later. Default: the API's `timeout`, else `10s`. Example: `timeout: 30s`.

### `destinations.<name>.fallback.http.ca`

**Type:** text

With an `https://` `url`: a CA to trust for this server besides the system's (a `certificates:` entry), when the receiver's certificate comes from a private CA. With `api`, the API's own `ca` applies instead. Example: `ca: lab-ca`.

### `destinations.<name>.fallback.http.certificate`

**Type:** text

With an `https://` `url`: the client certificate to present (a `certificates:` entry with its key), for receivers that ask for one (mutual TLS). With `api`, the API's own applies instead. Example: `certificate: ductus-client`.

### `destinations.<name>.hold_after`

**Type:** text

### `destinations.<name>.mllp`

**Type:** settings, below

Send each message over MLLP to a receiver (a lab system, another interface engine) and wait for its ACK: AA is delivered, AE is tried again, AR follows `on_reject`. One connection, kept open between messages. Example: `mllp: { host: lab.hospital.org, port: 7001 }`.

### `destinations.<name>.mllp.host`

**Type:** text · **Required**

The receiver's host name or address. With `tls`, its certificate must be for this name. Required. Example: `host: lab.hospital.org`.

### `destinations.<name>.mllp.port`

**Type:** number · **Required**

The receiver's port. Required. Example: `port: 7001`.

### `destinations.<name>.mllp.timeout`

**Type:** duration

How long one send may take: connecting if needed, sending, and waiting for the ACK. Past it the connection is dropped and the message tried again later (it may have arrived: receivers that dedupe on MSH-10 take care of the repeat). Raise it for a receiver that is slow to answer; on Windows keep it above `2s`. Default: `10s`. Example: `timeout: 30s`.

### `destinations.<name>.mllp.ack`

**Type:** `wait`, `none`

- `wait`: wait for the receiver's ACK before the next message; the message counts as delivered only on AA.
- `none`: send and carry on without reading an answer, for the rare receiver that never sends ACKs. Nothing then tells the engine a message was refused or lost.

Default: `wait`. Example: `ack: none`.

### `destinations.<name>.mllp.on_reject`

**Type:** `quarantine`, `retry`

What an AR (the receiver rejects the message) does: `quarantine` it for a person to look at, or `retry` it like an AE, for receivers that answer AR when they're busy or half-down. A message that keeps being refused holds up its lane while it's retried. AE is always tried again. Default: `quarantine`. Example: `on_reject: retry`.

### `destinations.<name>.mllp.tls`

**Type:** true, or { ca, certificate }

Send over TLS. `true` trusts the certificates this server trusts (the system's store); `{ ca, certificate }` also trusts the CA named by `ca`, and presents the client certificate named by `certificate`, both `certificates:` entries in resources.yaml. A receiver whose certificate isn't trusted or isn't for `host` is refused and tried again later, with the reason in the log and on the destination. Default: plain MLLP. Example: `tls: { ca: hie-ca, certificate: ductus-client }`.

### `destinations.<name>.mllp.tls.ca`

**Type:** text

A CA to trust for this receiver besides the ones this server trusts: a `certificates:` entry in resources.yaml holding the CA's certificate, for a receiver whose certificate comes from a private CA. Default: the system's trusted CAs only. Example: `ca: hie-ca`.

### `destinations.<name>.mllp.tls.certificate`

**Type:** text

The client certificate to present, for receivers that ask for one (mutual TLS): a `certificates:` entry with its key. Renewing its files takes effect without a restart. Default: none. Example: `certificate: ductus-client`.

### `destinations.<name>.file`

**Type:** settings, below

Write each message as a file in a folder of this server (or a share it mounts), named by the message's id and the output format (`1234.hl7`). Files are written under a hidden temporary name and renamed when complete, so a reader never sees half a file. Example: `file: { dir: outbound }`.

### `destinations.<name>.file.dir`

**Type:** text · **Required**

The folder to write to, made if missing (by the first message, and again by the next one if someone deletes it). Relative to the interface's folder unless written whole. Required. Example: `dir: /data/outbound/lab`.

### `destinations.<name>.file.pgp`

**Type:** settings, below

OpenPGP: sign each file with our key (`sign:`) and encrypt it to the partner's (`encrypt:`), both `pgp:` entries in resources.yaml; the name gains `.pgp` (`.asc` with `armor: true`). A key that can't be used (expired, say) leaves the message waiting and retried, with why. Default: written as it is. Example: `pgp: { encrypt: payer, sign: ours }`.

Its settings are those of [`destinations.<name>.fallback.file.pgp`](#destinationsnamefallbackfilepgp).

### `destinations.<name>.file.flush`

**Type:** `true` or `false`

Flush each file, and the folder that names it, to the disk before its message counts as delivered, so a power cut right after can't leave a delivered message without its file (or with an empty one). It costs a few milliseconds a file (3.7-7.2 ms measured, 0.05-0.1 ms without), so one lane writes at most about 140-270 files a second. Turn it off only for a folder whose files can be lost in a crash of this machine: a scratch copy, a test's, one the receiver also gets another way. Default: `true`. Example: `flush: false`.

### `destinations.<name>.sftp`

**Type:** settings, below

Write each message as a file on an SFTP server, named like the `file` destination's. Files are written under a temporary name and renamed when complete, so a reader on the server never sees half a file. Example: `sftp: { server: lab_server, dir: inbound }`.

### `destinations.<name>.sftp.server`

**Type:** text · **Required**

The SFTP server: an `sftp:` entry in resources.yaml, which holds its address and login. Required. Example: `server: lab_server`.

### `destinations.<name>.sftp.dir`

**Type:** text · **Required**

The folder on the server to write to, relative to the folder the login starts in unless written whole. Required. Example: `dir: inbound/adt`.

### `destinations.<name>.sftp.pgp`

**Type:** settings, below

OpenPGP, as on the `file` destination: `sign:` with our key, `encrypt:` to the partner's, `armor:` for text. Default: written as it is. Example: `pgp: { encrypt: payer, sign: ours }`.

Its settings are those of [`destinations.<name>.fallback.file.pgp`](#destinationsnamefallbackfilepgp).

### `destinations.<name>.sftp.flush`

**Type:** `true` or `false`

Ask the server to flush each file to its disk before its message counts as delivered, where it can (OpenSSH's `fsync@openssh.com`; a server without it is trusted with its own disk). One more round trip a file. Turn it off only where a file lost in a crash of the server can be sent again another way. Default: `true`. Example: `flush: false`.

### `destinations.<name>.http`

**Type:** settings, below

Send each message as an HTTP request (POST unless `method` says otherwise) to a `url`, or to a `path` under an API from resources.yaml (`api: billing`, which brings its URL, headers, timeout and TLS). A 2xx answer is delivered; 408, 429, 5xx and network errors are tried again; any other 4xx is quarantined (the receiver refused this message). Example: `http: { api: billing, path: /charges }`.

### `destinations.<name>.http.url`

**Type:** text

The address to send to, `https://` or `http://`. Give this or `api`, not both. A token in it, or in `headers`, belongs in a secret: `${secret:NAME}`. Example: `url: "https://lab.example.org/api/orders"`.

### `destinations.<name>.http.api`

**Type:** text

An `apis:` entry in resources.yaml to send through: it brings the base URL, headers (an `Authorization` token) and timeout, so the same API is set up once for every interface and each environment. Give this or `url`. Example: `api: billing`.

### `destinations.<name>.http.path`

**Type:** text

With `api`: the path under its URL (`/charges` under `https://billing/api/v2`). Default: the API's URL itself. Example: `path: /charges`.

### `destinations.<name>.http.method`

**Type:** text

The HTTP method: `POST`, `PUT`, `PATCH`, or any other the receiver expects. Default: `POST`. Example: `method: PUT`.

### `destinations.<name>.http.headers`

**Type:** names, each with text

Headers sent with every request, added to the API's (and replacing an API header of the same name). Put tokens in secrets. Default: none (the API's, with `api`). Example: `headers: { X-Facility: north }`.

### `destinations.<name>.http.timeout`

**Type:** duration

How long a request may take before it's given up and tried again later. Default: the API's `timeout`, else `10s`. Example: `timeout: 30s`.

### `destinations.<name>.http.ca`

**Type:** text

With an `https://` `url`: a CA to trust for this server besides the system's (a `certificates:` entry), when the receiver's certificate comes from a private CA. With `api`, the API's own `ca` applies instead. Example: `ca: lab-ca`.

### `destinations.<name>.http.certificate`

**Type:** text

With an `https://` `url`: the client certificate to present (a `certificates:` entry with its key), for receivers that ask for one (mutual TLS). With `api`, the API's own applies instead. Example: `certificate: ductus-client`.

### `destinations.<name>.interface`

**Type:** text

Put each message into another interface's queue: name an interface that has `source: internal`. It's stored there in the same transaction that marks it sent here: no network hop, nothing lost or sent twice between the two. The other interface's `format` must be what this destination outputs, and routes can't form a loop (`ductus validate` checks both). Example: `interface: adt-to-billing`.

### `destinations.<name>.ductus`

**Type:** settings, below

Send to an interface on another Ductus engine over the Ductus link (docs/link-protocol.md): up to the receiver's window of messages in flight on one connection, each acknowledged once it's stored there, in order per ordering key. Where MLLP waits a round trip per message, this is for sites far apart. The receiving interface has `source: { link }`. Example: `ductus: { host: ductus-b.hospital.org, port: 7701, interface: adt-in, tls: { certificate: engine-a } }`.

### `destinations.<name>.ductus.host`

**Type:** text · **Required**

The receiving engine's host name or address; its certificate must be for this name. Required. Example: `host: ductus-b.hospital.org`.

### `destinations.<name>.ductus.port`

**Type:** number · **Required**

The receiving engine's link port (`link.listen` in its ductus.yaml). Required. Example: `port: 7701`.

### `destinations.<name>.ductus.interface`

**Type:** text · **Required**

The interface on the receiving engine (one with `source: { link }`). Required. Example: `interface: adt-in`.

### `destinations.<name>.ductus.tls`

**Type:** settings, below · **Required**

The certificate this engine presents (`certificate`, a `certificates:` entry with its key: the receiver checks it against its `from:`), and the CA to trust for the receiver's (`ca`; default: the certificates this server trusts). A link is always TLS with a certificate on each side. Required, with `certificate`. Example: `tls: { ca: site-b-ca, certificate: engine-a }`.

### `destinations.<name>.ductus.tls.ca`

**Type:** text

A CA to trust for this receiver besides the ones this server trusts: a `certificates:` entry in resources.yaml holding the CA's certificate, for a receiver whose certificate comes from a private CA. Default: the system's trusted CAs only. Example: `ca: hie-ca`.

### `destinations.<name>.ductus.tls.certificate`

**Type:** text

The client certificate to present, for receivers that ask for one (mutual TLS): a `certificates:` entry with its key. Renewing its files takes effect without a restart. Default: none. Example: `certificate: ductus-client`.

### `destinations.<name>.ductus.timeout`

**Type:** duration

How long connecting (TCP and the TLS handshake) and the receiver's `welcome` may take before the connection is given up and tried again with the destination's back-off. Default: `10s`. Example: `timeout: 30s`.

### `destinations.<name>.ductus.contract`

**Type:** settings, below

What this destination sends, said to the receiving engine when it connects (with the destination's format and the interface's ordering key, always): the receiver compares it with what its interface takes. Default: format and key only. Example: `contract: { types: [ADT^A01, ADT^A08], version: "2.5.1" }`.

Its settings are those of [`source.link.contract`](#sourcelinkcontract).

### `destinations.<name>.ductus.standby`

**Type:** list of settings, below

Other receiving engines for these messages, tried in order when the one this destination sends to doesn't answer: the receiving site's standby (`ductus run --standby`), another member of its cluster, a disaster-recovery site. The link connects to `host` first, then to each standby until one takes the connection, and stays with that one until it fails: it doesn't go back to `host` while a standby answers.

A message is stored once when the receivers share a database (a standby pair, a cluster): the receiver knows the link's ids. Receivers with databases of their own each store what they get, so a message whose acknowledgement was lost as one went down can be stored at both. The link is always TLS: each standby's certificate is for its own host name, from the destination's `tls.ca`. Default: none, the link waits for `host`. Example: `standby: [{ host: ductus-b2.hospital.org }]`.

### `destinations.<name>.ductus.standby.host`

**Type:** text · **Required**

The standby engine's host name or address; its certificate must be for this name (the CA is the destination's `tls.ca`). Required. Example: `host: ductus-b2.hospital.org`.

### `destinations.<name>.ductus.standby.port`

**Type:** number

Its link port. Default: the destination's `port`. Example: `port: 7701`.

### `destinations.<name>.ductus.sign`

**Type:** `true` or `false`

Sign each message with `tls.certificate`'s key: what this engine received and what it sent, each as a SHA-256, and what the engines before it signed. The receiving engine can then prove where a message came from and who changed it, after any number of engines (`signed` on its `link` source checks it).

The receiver keeps the signatures with the message. An engine before 1.4 takes the messages as always and ignores them. Default: `false`. Example: `sign: true`.

### `retry`

**Type:** settings, below

How a delivery that fails for a reason that may pass (a receiver down, a timeout, a database unreachable from the code) is tried again: waits doubling from `initial_backoff` to `max_backoff`, and given up only after `max_attempts`, if set. A destination can set its own. Default: retry forever, 1 s doubling to 60 s.

### `retry.max_attempts`

**Type:** number

Give up after this many failed delivery attempts and quarantine the message ("gave up after N attempts: …"). While a message is being retried it holds up its lane, so set this where a person looking at it beats waiting for the receiver (a receiver that refuses some messages for good with errors that look temporary). Leave it unset where every message must get there once the receiver is back. The code's own temporary errors (a database down) are always retried. Default: no limit. Example: `max_attempts: 10`.

### `retry.initial_backoff`

**Type:** duration

The first wait after a failure; each later one doubles, up to `max_backoff`. Default: `1s`. Example: `initial_backoff: 5s`.

### `retry.max_backoff`

**Type:** duration

The longest wait between tries: how soon after a receiver comes back the waiting messages start moving, at worst. Default: `1m`. Example: `max_backoff: 5m`.

### `dedupe`

**Type:** settings, below

Recognize a message sent again within a window (a sender resending after a lost ACK, a file dropped twice) by the values of `keys`, and don't deliver it twice.

A repeat is stored with the status `duplicate` (so it can be found) but never queued. Use it when the receiver can't tolerate repeats and the sender is known to resend; most HL7 receivers already ignore a repeated control ID (MSH-10). Default: off. Example: `dedupe: { keys: [MSH-10], window: 24h }`.

### `dedupe.keys`

**Type:** list of path, { regex } or { script }

The fields whose values, together, make a message the same as one seen before, as key paths in the interface's `format` (the same paths as `ordering.key`, filters included): HL7 `MSH-10`, JSON `order.id`, XML `Order/@id`, a CSV column or a fixed-length field's name, or `{ regex: '…' }` over the message's text, or a function `{ script: keys.ts, function: trace }` (as for `ordering.key`). Choose fields a resend repeats and a new message never does: the sender's control ID, or an order number with its status. A message whose keys all read empty isn't checked. Default: `[MSH-10]` (HL7's message control ID). Example: `keys: [ORC-2, ORC-5]`.

### `dedupe.keys.regex`

**Type:** text

A regular expression over the message's text: the key is its first group (the whole match without one), empty when it doesn't match. Example: `{ regex: 'MRN=(\d+)' }`.

### `dedupe.keys.script`

**Type:** text

The file (beside interface.yaml) exporting a function that returns the message's key, synchronously. Example: `{ script: key.ts }`.

### `dedupe.keys.function`

**Type:** text

The function `script` exports. Default: `key`. Example: `{ script: keys.ts, function: trace }`.

### `dedupe.window`

**Type:** duration

How long a message's keys are remembered: a repeat within this long is a duplicate, after it a new message. Cover the longest a sender may take to resend (after a restart, a weekend). Default: `24h`. Example: `window: 7d`.

### `rate_limit`

**Type:** settings, below

The most messages a minute each destination is sent, for receivers that can't take bursts (a device, a vendor API with a quota). Messages over it wait, in order, or are dropped (`over_limit: drop`). A destination can set its own; either way each destination has its own allowance. Default: no limit. Example: `rate_limit: { per_minute: 600 }`.

### `rate_limit.per_minute`

**Type:** number · **Required**

How many messages a minute the destination may be sent, at least 1: what the receiver (or its vendor's quota) allows. Required. Example: `per_minute: 600` (10 a second).

### `rate_limit.mode`

**Type:** `average`, `hard`

- `average`: messages go at `per_minute` on average, and up to `burst` may go at once after a quiet spell (a token bucket).
- `hard`: never more than `per_minute` in any one calendar minute, for quotas counted that way.

Default: `average`. Example: `mode: hard`.

### `rate_limit.burst`

**Type:** number

With `mode: average`: how many may go at once after a quiet spell. Lower it for a receiver that can't take a burst at all. Default: `per_minute`. Example: `burst: 20`.

### `rate_limit.over_limit`

**Type:** `wait`, `drop`

What happens to messages over the limit: `wait` (they're held, in order, until they're allowed) or `drop` (they're filtered, with the reason, and never sent). Drop only what is worthless late, such as frequent status updates where the next one replaces the last. Default: `wait`. Example: `over_limit: drop`.

### `timeout`

**Type:** duration

The longest the interface's code may run for one message without pausing, from `10ms` to `10m`. Time spent waiting on `db()`, `fetch()` or `api()` doesn't count, only running code.

It's the guard against code that never ends, such as a loop over segments that an unusual message never lets finish. Past it, the code is stopped, its message is quarantined ("transform stopped: …") and the interface carries on; three in a row, or one that runs out of memory, stop the interface until the engine restarts. Interfaces in the shared pool wait while code on their thread runs, so a generous limit lets one runaway hold them all up that long.

Set it close to what the code needs: `500ms` is plenty for most HL7 transforms. Raise it only for code that computes for seconds on purpose, and give that interface `isolation: dedicated` so no one else waits for it. Default: `5s`. Example: `timeout: 500ms`.

### `about`

**Type:** settings, below

What the interface is for, who owns it, and the systems on each side. `ductus impact` reads it to answer "which interfaces does this vendor's outage, breach or VPN change touch?", and the web UI and alerts show it. Nothing here changes how messages flow. Default: empty (`require_about: true` in ductus.yaml makes `ductus validate` insist). Example: `about: { description: ADT from Epic to the lab, owner: lab-it@hospital.org }`.

### `about.description`

**Type:** text

What the interface does, in a sentence someone on call understands: shown in the web UI, `ductus impact` and alerts. Example: `description: ADT from Epic to the Sunquest lab`.

### `about.owner`

**Type:** text

Who to ask about the interface: a person or a team, best written as an email address (`lab-it@hospital.org`), which matches their account and survives a change of name. An owner that names an account shows as that person in the web UI (and their "Mine" list); alert rules with `to: owner` mail them. `ductus owners` lists who owns what. Default: none. Example: `owner: lab-it@hospital.org`.

### `about.from`

**Type:** settings, below

The system that sends (for an HTTP source in `respond` mode: the one that calls). Example: `from: { application: Epic, vendor: Epic Systems, hosts: [10.20.30.0/24] }`.

### `about.from.application`

**Type:** text

The sending application, as people name it. `ductus impact Epic` finds every interface that names it here or as a receiver. Example: `application: Epic`.

### `about.from.vendor`

**Type:** text

The sending application's vendor: `ductus impact` by vendor answers "what does this vendor's breach or VPN change touch?". Example: `vendor: Epic Systems`.

### `about.from.hosts`

**Type:** list of text

Where the sender's connections come from: addresses, subnets (`10.20.30.0/24`) or host names. The engine can't learn these from the configuration, so a network change (a new subnet, a firewall move) can only be traced to interfaces that say. `ductus validate` warns when an `allow:` list doesn't cover them. Default: none. Example: `hosts: [10.20.30.0/24, epic-bridge01.hospital.org]`.

### `about.to`

**Type:** settings, below

The system messages go to. A destination's own `application` and `vendor` take precedence for that destination. Example: `to: { application: Sunquest Lab, vendor: Sunquest }`.

### `about.to.application`

**Type:** text

The application, as people name it. `ductus impact` finds interfaces by it. Example: `application: Sunquest Lab`.

### `about.to.vendor`

**Type:** text

The application's vendor. `ductus impact` finds interfaces by it. Example: `vendor: Sunquest`.

### `retention`

**Type:** 1w, 3w or 7w

How long this interface's messages are kept: `1w`, `3w` or `7w` (or `7d`, `21d`, `49d`), when it should differ from `retention` in ductus.yaml.

A message is kept at least its window and is gone within a day (`1w`) or a week after. Waiting and quarantined messages are never deleted: past the window they move to the held area. A shorter value deletes messages, so it waits for `ductus retention confirm <interface>`; a longer one applies at once. Use `1w` for busy feeds nobody looks back on, `7w` where problems surface weeks later. Not for HTTP `respond` mode (it keeps nothing). Default: `retention` in ductus.yaml (`7w`). Example: `retention: 1w`.

### `quarantined`

**Type:** `keep`, `purge`

What happens to quarantined messages once the retention window has passed: `keep` them in the held area until someone resends, corrects or dismisses them, or `purge` them with the rest. A quarantined message is a question nobody has answered yet, so `keep` is the safe choice; `purge` suits a feed whose sender resends anyway. Not for HTTP `respond` mode. Default: `quarantined` in ductus.yaml (`keep`). Example: `quarantined: purge`.

### `archive`

**Type:** yes/no, or { payloads, index, rules }

Keep this interface's messages in the archive too (1.3), past `retention`: compressed (about a quarter of their size; lab results a seventh), with a small row each to find them by, in the same database. `true` keeps them as ductus.yaml's `archive` says (forever, unless it says otherwise); the windows instead turn it on with their own: how long the payloads stay (`payloads`), how long their index rows do (`index`, at least as long), and `rules` by message type and status.

A message is archived a few minutes after it's received, once it isn't waiting for a destination; then it's in both places until its retention ends (the archive adds about a fifth of its size meanwhile). Its partition isn't dropped until everything in it is archived, so an archive that falls behind keeps messages longer, never loses any. Turned on for an interface with history, it archives that too, oldest first. What passed its window goes once a day; a window that would delete sooner than the one applied waits for `ductus retention confirm <interface>`, a longer one applies at once. Use it where messages must be kept for years (records, audits, a partner's disputes); leave it off for feeds the source systems keep anyway. Not for HTTP `respond` mode (it keeps nothing). Default: `false`. Example: `archive: { payloads: 1y, index: 7y, rules: [{ status: filtered, payloads: 0 }] }`.

### `archive.payloads`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long messages' payloads (as received) stay in the archive. Default: `forever` (or ductus.yaml's `archive.payloads`). Example: `payloads: 1y`.

### `archive.index`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long their index rows stay (when, MRN, control id, status, type: about 160 bytes each), at least as long as the payloads. Default: `forever` (or ductus.yaml's `archive.index`). Example: `index: 7y`.

### `archive.rules`

**Type:** list of settings, below

Other windows by message type and status, the first match deciding. Given here, they replace ductus.yaml's `archive.rules`. Default: none. Example: `rules: [{ status: filtered, payloads: 0 }]`.

### `archive.rules.type`

**Type:** text

The message type it's for, as MSH-9 has it (message code and trigger event): `ADT^A08`, or with `*` for any part: `ADT^*`, `*^A08`. A message that isn't HL7 v2 has no type, so only a rule without `type` matches it. Example: `type: ORU^R01`.

### `archive.rules.status`

**Type:** `sent`, `filtered`, `quarantined`, `duplicate`

The status it's for: `sent`, `filtered`, `quarantined` or `duplicate`, as it was when the message was archived (a quarantined message resolved later keeps it). Example: `status: filtered`.

### `archive.rules.payloads`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long these messages' payloads are kept; `0` keeps none (only their index rows). Default: the interface's `payloads`. Example: `payloads: 90d`.

### `archive.rules.index`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long these messages' index rows are kept: at least as long as their payloads. Default: the interface's `index`. Example: `index: 1y`.

### `archive.cold`

**Type:** settings, below

Move segments older than `after` to an object store named in ductus.yaml's `cold_stores` (1.3.6, the official build; the community edition keeps them in Postgres and says so). The index stays in Postgres, so searches still find everything; reading a cold message fetches its segment's object. Given here, it replaces ductus.yaml's `archive.cold`. Default: none (everything stays in Postgres). Example: `cold: { after: 90d, store: offsite }`.

### `archive.cold.after`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0 · **Required**

How old a segment's newest message must be before the segment moves: a length in days, weeks, months or years, at least `1d`. Searches and reads of what's older fetch an object a segment from the store (milliseconds on a LAN, more over the internet), so pick a length past which people rarely look. Shorter than the interface's `payloads`, or nothing would ever move (payloads past that window are deleted instead). Required. Example: `after: 90d`.

### `archive.cold.store`

**Type:** text · **Required**

The store to move them to: a name in ductus.yaml's `cold_stores`. Required. Example: `store: offsite`.

### `archive.cold.lock`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

Lock each segment's object in the store (WORM, 1.3.8) until its newest message is this old: until then nobody can change or delete it, neither Ductus nor the account's administrator, and **the lock can't be undone or shortened**. Needs an S3 bucket with Object Lock on, or an Azure container with version-level immutability (a `folder` can't lock). Longer than `after`, and at most as long as the payloads are kept (a rule's too). Turned on or lengthened later, it locks what already moved to this store too. Default: none (objects aren't locked). Example: `lock: 7y`.

### `monitor`

**Type:** settings, below

What operations expects of this interface, in the terms its teams use: something received within a time (`active_within`) or by a deadline (`active_by`), and queues not too far behind (`behind`). Breaking one shows as a health state (silent, missed, behind) in the web UI, `ductus status` and Prometheus, and alerts when a rule names it.

Nothing is expected by default: the engine can't know that a quiet feed is a problem, so these are operations' decisions. The exception is `empty_keys` (keys that read empty make the interface *keyless*), a config mistake rather than a decision. Example: `monitor: { active_within: 30m, between: "06:00-22:00", behind: 10m }`.

### `monitor.active_within`

**Type:** duration

Something must be received at least this often (at least `1m`): longer than this with nothing, and the interface is *silent*. For feeds that never stop in normal operation, such as ADT from the EHR: set it a little above the longest normal gap, so a dead sender is noticed before the users call. Only receiving counts, not delivering. Default: none. Example: `active_within: 30m`.

### `monitor.between`

**Type:** hours (06:00-22:00)

The hours `active_within` applies, in ductus.yaml's `timezone` (by default the server's zone): `"06:00-22:00"`, or across midnight, `"22:00-06:00"`. The quiet time is counted from when the hours start, so a feed that sleeps at night isn't silent at 06:01. Only with `active_within`. Default: all day. Example: `between: "06:00-22:00"`.

### `monitor.active_by`

**Type:** time (09:00, Mon-Fri 09:00, or cron)

Something must be received by this time, or the interface has *missed* its deadline: for feeds that come once a day or week (a nightly file, a Monday batch). `"09:00"` every day, `"Mon 09:00"`, `"Mon-Fri 09:00"`, `"Mon,Thu 09:00"`, or a five-field cron expression, in ductus.yaml's `timezone` (by default the server's zone). Only receiving counts. Default: none. Example: `active_by: "Mon-Fri 07:00"`.

### `monitor.from`

**Type:** time (09:00, Mon-Fri 09:00, or cron)

With `active_by`: when the window for each deadline opens. Only what arrives after it counts, so yesterday's late file can't hide today's missing one. `"18:00"` opens it the evening before; `"Fri 18:00"` the Friday before. Default: midnight of the deadline's day. Example: `from: "18:00"`.

### `monitor.behind`

**Type:** messages, age, or { messages, age }

When a destination's queue counts as *behind*: `500` (that many messages waiting), `10m` (the oldest has waited that long), or `{ messages: 500, age: 10m }` (either one).

A count alone misses an overnight stall when little arrives; an age alone misses a daytime pile-up that still moves, so give both for busy feeds. Set it at what the receiving department would call late. A destination can set its own. Default: none (a destination that stops sending still shows as *stalled* after a minute). Example: `behind: { messages: 1000, age: 15m }`.

### `monitor.behind.messages`

**Type:** number

Behind once this many messages wait for the destination, at least 1. Default: no count limit. Example: `messages: 500`.

### `monitor.behind.age`

**Type:** text

Behind once the oldest waiting message has waited this long, at least `1s`. Default: no age limit. Example: `age: 10m`.

### `monitor.empty_keys`

**Type:** settings, below

When the interface says its keys read empty (state *keyless*): when at least `percent` of the `last` messages it received had an empty `ordering.key` (every keyless message waits in one lane, in one strict order) or empty `dedupe.keys` (those aren't checked for duplicates). Almost always a key path that doesn't match the sender's messages (`PID-3.1` where the MRN is in `PID-2`), so it's on by default; it says nothing until `last` messages have arrived since the start, then keeps looking at the latest `last`.

Lower `last` for a quiet feed (it's told sooner), or `percent` for a feed where some messages carry no key on purpose (a batch header, a master file update); `percent: 0` turns it off. Default: `{ last: 100, percent: 90 }`. Example: `empty_keys: { last: 20 }`.

### `monitor.empty_keys.last`

**Type:** number

How many of the latest messages are looked at, from 20 to 10,000: nothing is said before this many have arrived. A feed of a few messages a day wants a small number. Default: `100`. Example: `last: 20`.

### `monitor.empty_keys.percent`

**Type:** number

How many of them, in percent, must have read empty: 1 to 100, or `0` for never. Default: `90`. Example: `percent: 50`.

### `monitor.hotspot`

**Type:** settings, below

When the interface says one lane carries most of its traffic (state *hotspot*, 1.2.7): when one lane got at least `percent` of the `last` messages with an ordering key, and at least twice its even share (so with 2 lanes only all of them, with 3 two thirds). Each lane is sent by one worker per destination, one message at a time, so a hot lane's messages wait behind each other however many lanes the interface has: usually one key sending far more than the rest (a batch of results for one patient, a test patient, a key that reads the same for everyone, such as a facility code). Only for interfaces with an `ordering.key` and at least 2 lanes; it says nothing until `last` such messages have arrived since the start, then keeps looking at the latest `last`. Messages whose key read empty don't count (that's *keyless*). Hotspots' Traffic names the keys.

Raise `percent` for a feed where one source is expected to dominate; `percent: 0` turns it off. Default: `{ last: 1000, percent: 50 }`. Example: `hotspot: { percent: 80 }`.

### `monitor.hotspot.last`

**Type:** number

How many of the latest messages with an ordering key are looked at, from 100 to 100,000: nothing is said before this many have arrived. A quiet feed wants a smaller number, a bursty one a larger (a short burst for one patient isn't a hotspot). Default: `1000`. Example: `last: 5000`.

### `monitor.hotspot.percent`

**Type:** number

The share of them one lane must carry, in percent: 1 to 100, or `0` for never. It must also be at least twice an even share (100 / lanes x 2). Default: `50`. Example: `percent: 80`.

### `alert`

**Type:** settings, below

This interface's alerts: more recipients on top of the rules' (`to`), or none at all (`mute`). The rules in ductus.yaml decide which states alert. Default: the rules' recipients only. Example: `alert: { to: [lab-team] }`.

### `alert.to`

**Type:** list of text

More recipients for this interface's alerts, on top of the matching rule's: channel names from `alerts.channels` in ductus.yaml, or `owner` (whoever owns the interface or the destination). For a team that wants to hear about its own feeds only. Default: none. Example: `to: [lab-team]`.

### `alert.mute`

**Type:** `true` or `false`

Send no notifications about this interface: for a test or half-built interface. Its alerts still open and show in the web UI, so nothing is hidden from people who look. Default: `false`. Example: `mute: true`.

### `custom`

**Type:** names and values of your own

Your company's own documentation fields (a BAA reference, a ticket, a runbook link), declared in `docs-schema.yaml` and checked by `ductus validate`; the web UI shows them on the interface's page. The engine itself ignores them. Default: none. Example: `custom: { baa_signed: "yes", runbook: "https://wiki/adt" }`.

