//! `interface.yaml`: everything about an interface except its logic.

use crate::about::{About, System};
use crate::format::Format;
use crate::keys::{Key, KeyPart};
use crate::resources::Kind;
use crate::yaml::Problem;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `interface.yaml`: one interface's settings. Where its messages come from (`source`), how
/// they're read (`format`), where they go (`destination`, or `destinations` for several), and how
/// they're delivered, kept, watched and documented. Its code is in the `script` beside it.
///
/// Each interface has a folder of its own under `interfaces/`, holding this file, its code, its
/// tests and sample messages. Only `name`, `source` and a destination must be given; everything
/// else has a default that's safe to start with.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct InterfaceConfig {
    /// The interface's name, as the database, the web UI, logs, alerts and routes
    /// (`destinations: { <name>: { interface: <name> } }`) know it. Use the folder's name, as `ductus new
    /// interface` does, and keep it short and stable: lower-case words joined by `-`.
    ///
    /// Messages are stored under the name, so a renamed interface is a new one: the old name's
    /// history stays under the old name, and messages still waiting there are sent by nobody.
    /// Rename only when nothing is waiting. Required. Example: `name: adt-epic-to-lab`.
    pub name: String,
    /// Where messages come from: exactly one of `mllp`, `http`, `file`, `sftp`, `schedule` or
    /// `internal`, each with its own settings. Required. Example: `source: { mllp: { port: 6661
    /// } }`.
    #[serde(with = "serde_yaml_ng::with::singleton_map")]
    #[cfg_attr(test, schemars(with = "Source"))]
    pub source: Source,
    /// The TypeScript file with the interface's code, relative to its folder, for the
    /// destinations that have no `script:` of their own: it exports `transform(msg, meta)`, plus
    /// any function a destination names with `transform:`.
    ///
    /// Most interfaces give each destination a file of its own instead (`script:` on the
    /// destination), sharing helpers by importing them; this one is then left out, or kept for
    /// what several destinations run. An HTTP source in `respond` mode needs it: its function
    /// makes the answer. `ductus validate` type-checks it and the engine loads it at start. A
    /// destination with no code anywhere gets messages as they came. Example: `script:
    /// transform.ts`.
    #[serde(default)]
    pub script: Option<PathBuf>,
    /// What the messages are, so the code gets them parsed and keys can be read: `hl7`, `json`,
    /// `xml`, `text`, `csv` or `fixed` (fixed-length records, with their fields' widths).
    ///
    /// `hl7` gives the code segments and fields (`msg.get("PID-3.1")`); `json` and `xml` a
    /// document; `csv` rows (objects by column name with a header line); `fixed` an object per
    /// record; `text` the payload as a string. An MLLP source always carries HL7. What the code
    /// returns is written in this format too, unless `output` says otherwise. Default: `hl7`.
    /// Example: `format: { csv: { delimiter: "|" } }`.
    #[serde(default, deserialize_with = "crate::format::deserialize")]
    pub format: Format,
    /// The format the code's results are written in, when it isn't `format`: an HL7 feed turned
    /// into JSON for an API, a CSV file turned into HL7. Same values as `format`. A destination
    /// can set its own `output`. Default: the same as `format`. Example: `output: json`.
    #[serde(default, deserialize_with = "crate::format::deserialize_opt")]
    pub output: Option<Format>,
    /// Which messages must be delivered in the order they arrived: those with the same `key`
    /// (one patient's), in lanes spread over the workers. Without it, the whole interface is one
    /// lane, delivered strictly in arrival order. Default: no key (one lane). Example:
    /// `ordering: { key: PID-3.1 }`.
    #[serde(default)]
    pub ordering: Ordering,
    /// Where the interface's code runs.
    ///
    /// - `shared`: on the engine's shared pool, one thread per CPU core, each running many
    ///   interfaces. Cheap: most interfaces belong here.
    /// - `dedicated`: on threads of its own (`workers` of them, each with its own copy of the
    ///   JavaScript engine), so its load and its runaways touch no other interface, and it can
    ///   have database connections of its own (`dedicated_pools`).
    /// - `process` (1.1.8): in a process of its own, a child of the engine's, so even code that
    ///   brings the JavaScript engine itself down (a native module's crash, an out-of-memory V8
    ///   can't stop) ends only that process: the engine starts it again and retries the message,
    ///   and quarantines one that ended it three times in a row.
    ///
    /// Use `dedicated` for a busy interface that needs more than one worker (with an ordering
    /// `key`, so there are lanes to share out), or for heavy code. Use `process` only for code
    /// you don't trust to stay inside its isolate's limits: each of its `workers` (default 1) is a
    /// process (about 60 MB) with database connections of its own, and every message costs a
    /// pipe's round trip; not with respond mode. It adds no speed over `dedicated` with the same
    /// `workers` (each JavaScript engine already runs on its own thread, in parallel). Each
    /// dedicated worker costs a thread and up to
    /// `isolates.heap_mb` of memory. Default: `shared`. Example: `isolation: dedicated`.
    #[serde(default)]
    pub isolation: Isolation,
    /// How many workers a dedicated or process interface has, each a thread with its own
    /// JavaScript engine (with `isolation: process`, each in a process of its own), taking a share
    /// of the lanes (`ordering.partitions`). Not with `isolation: shared`.
    ///
    /// More workers help only with an ordering `key` (without one there's a single lane, and
    /// one worker does everything), and only up to the number of lanes (64 by default). How many
    /// help depends on what limits a message: when it's your code's CPU time, up to about the
    /// number of cores (past that they wait for each other); when it's the receiver's answer,
    /// each worker waits on its own connection, so N workers deliver about N times one worker's
    /// rate, past the number of cores too (measured with a receiver taking 40 ms: 23 messages a
    /// second with 1 worker, 188 with 8, 1,466 with 64 on 8 cores), at about 6 MB of memory
    /// each (about 60 MB each with `isolation: process`). Default: `4` when dedicated, `1` in a
    /// process. Example: `workers: 8`.
    #[serde(default)]
    pub workers: Option<u32>,
    /// Database connections of the interface's own, by resources.yaml database name: `{
    /// patient_db: 4 }` gives it 4 connections to `patient_db` that no other interface uses.
    /// Only with `isolation: dedicated`.
    ///
    /// Its `db("patient_db")` calls use these first, so a busy interface can't take every
    /// connection of the shared pool (`max_connections`) from the others, nor theirs from it.
    /// Add them when a dedicated interface's lookups queue for connections, or when it must keep
    /// working while other interfaces are busy. Default: none. Example: `dedicated_pools: {
    /// patient_db: 4 }`.
    #[serde(default)]
    pub dedicated_pools: BTreeMap<String, u32>,
    /// When a sender gets its acknowledgement (ACK, or HTTP 202): after the message is safely on
    /// the database's disk, or as soon as the database has it.
    ///
    /// - `strict`: the ACK waits until the database has flushed the message to disk. Once a
    ///   sender has its ACK, the message survives a crash or power loss of any machine.
    /// - `relaxed`: the ACK goes out without waiting for the flush. One sender connection can go
    ///   much faster: with `strict` it can't send faster than one message per disk flush (about
    ///   400 a second at 2.4 ms a flush; `ductus doctor` measures yours). The cost: if the
    ///   *database server* crashes or loses power, the last fraction of a second of acknowledged
    ///   messages is lost, and the sender won't resend them because it has its ACK. An engine
    ///   crash alone loses nothing in either mode.
    ///
    /// Use `relaxed` only where one connection's peak is more than the disk allows and a lost
    /// message can be recovered another way (a resend from the source system, a nightly
    /// reconciliation). Before that, try a faster disk or more sender connections, which share
    /// flushes. Default: `strict`. Example: `durability: relaxed`.
    #[serde(default)]
    pub durability: Durability,
    /// Which members of a cluster run this interface (1.2.5, the official build's clustering): those
    /// started with `--pool` naming it. A member runs only its pools' interfaces: it listens for
    /// them, stores what they receive and reads their lanes; members of other pools never touch
    /// them.
    ///
    /// Use it to keep a busy or critical feed on machines of its own (an Epic ADT feed that must
    /// never wait behind a nightly batch), or a feed that needs a host's network (a VPN to one
    /// vendor) on the hosts that have it. A pool is a name, nothing to declare first: 1 to 63
    /// lower-case letters, digits, `-` or `_`. Interfaces without it are in the pool `default`,
    /// which members started without `--pool` run. A route (`destinations: { b: { interface: b
    /// } }`) stores into its target on the member that sends it, so both ends must be in one
    /// pool. An engine outside a cluster runs every interface, whatever its pool. Default: none
    /// (the pool `default`). Example: `pool: epic`.
    #[serde(default)]
    pub pool: Option<String>,
    /// The `destination:` of versions before 0.7.4, read only to refuse it with what to write
    /// instead (`destinations:`, with a name). Not in the schema.
    #[serde(default, rename = "destination")]
    #[cfg_attr(test, schemars(skip))]
    pub removed_destination: Option<serde_yaml_ng::Value>,
    /// Where messages go, each by a name you choose (lower-case letters, digits, `-` and `_`):
    /// the name the web UI, alerts, `ductus pause adt-in lab` and the history show. Each gets
    /// every message and is delivered independently: its own queue, order, retries and pause, so
    /// one that's down holds up only itself. Each prepares the original message with its own code
    /// (`script:` on the destination, or the interface's `script` and its `transform:` function).
    ///
    /// A message is finished once every destination is done with it. Adding a destination later
    /// gives it only the messages still in flight, not older ones; removing one, or renaming it,
    /// filters what was waiting for it. Choose names that say where it goes (`lab`, `billing`),
    /// not `default` or `out`. An HTTP source in `respond` mode has none: its answer is the
    /// result. Required otherwise. Example: `destinations: { lab: { mllp: { host:
    /// lab.hospital.org, port: 7001 } }, archive: { file: { dir: archive } } }`.
    #[serde(default)]
    pub destinations: BTreeMap<String, DestinationConfig>,
    /// How a delivery that fails for a reason that may pass (a receiver down, a timeout, a
    /// database unreachable from the code) is tried again: waits doubling from
    /// `initial_backoff` to `max_backoff`, and given up only after `max_attempts`, if set.
    /// A destination can set its own. Default: retry forever, 1 s doubling to 60 s.
    #[serde(default)]
    pub retry: Retry,
    /// Recognize a message sent again within a window (a sender resending after a lost ACK, a
    /// file dropped twice) by the values of `keys`, and don't deliver it twice.
    ///
    /// A repeat is stored with the status `duplicate` (so it can be found) but never queued. Use
    /// it when the receiver can't tolerate repeats and the sender is known to resend; most HL7
    /// receivers already ignore a repeated control ID (MSH-10). Default: off. Example: `dedupe:
    /// { keys: [MSH-10], window: 24h }`.
    #[serde(default)]
    pub dedupe: Option<Dedupe>,
    /// The most messages a minute each destination is sent, for receivers that can't take
    /// bursts (a device, a vendor API with a quota). Messages over it wait, in order, or are
    /// dropped (`over_limit: drop`). A destination can set its own; either way each destination
    /// has its own allowance. Default: no limit. Example: `rate_limit: { per_minute: 600 }`.
    #[serde(default)]
    pub rate_limit: Option<RateLimit>,
    /// The longest the interface's code may run for one message without pausing, from `10ms` to
    /// `10m`. Time spent waiting on `db()`, `fetch()` or `api()` doesn't count, only running code.
    ///
    /// It's the guard against code that never ends, such as a loop over segments that an unusual
    /// message never lets finish. Past it, the code is stopped, its message is quarantined
    /// ("transform stopped: …") and the interface carries on; three in a row, or one that runs
    /// out of memory, stop the interface until the engine restarts. Interfaces in the shared
    /// pool wait while code on their thread runs, so a generous limit lets one runaway hold them
    /// all up that long.
    ///
    /// Set it close to what the code needs: `500ms` is plenty for most HL7 transforms. Raise it
    /// only for code that computes for seconds on purpose, and give that interface `isolation:
    /// dedicated` so no one else waits for it. Default: `5s`. Example: `timeout: 500ms`.
    #[serde(default = "defaults::timeout", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub timeout: Duration,
    /// What the interface is for, who owns it, and the systems on each side. `ductus impact`
    /// reads it to answer "which interfaces does this vendor's outage, breach or VPN change
    /// touch?", and the web UI and alerts show it. Nothing here changes how messages flow.
    /// Default: empty (`require_about: true` in ductus.yaml makes `ductus validate` insist).
    /// Example: `about: { description: ADT from Epic to the lab, owner: lab-it@hospital.org }`.
    #[serde(default)]
    pub about: About,
    /// How long this interface's messages are kept: `1w`, `3w` or `7w` (or `7d`, `21d`, `49d`),
    /// when it should differ from `retention` in ductus.yaml.
    ///
    /// A message is kept at least its window and is gone within a day (`1w`) or a week after.
    /// Waiting and quarantined messages are never deleted: past the window they move to the held
    /// area. A shorter value deletes messages, so it waits for `ductus retention confirm
    /// <interface>`; a longer one applies at once. Use `1w` for busy feeds nobody looks back on,
    /// `7w` where problems surface weeks later. Not for HTTP `respond` mode (it keeps nothing).
    /// Default: `retention` in ductus.yaml (`7w`). Example: `retention: 1w`.
    #[serde(default)]
    pub retention: Option<crate::Retention>,
    /// What happens to quarantined messages once the retention window has passed: `keep` them in
    /// the held area until someone resends, corrects or dismisses them, or `purge` them with
    /// the rest. A quarantined message is a question nobody has answered yet, so `keep` is the
    /// safe choice; `purge` suits a feed whose sender resends anyway. Not for HTTP `respond`
    /// mode. Default: `quarantined` in ductus.yaml (`keep`). Example: `quarantined: purge`.
    #[serde(default)]
    pub quarantined: Option<crate::Quarantined>,
    /// Keep this interface's messages in the archive too (1.3), past `retention`: compressed
    /// (about a quarter of their size; lab results a seventh), with a small row each to find
    /// them by, in the same database. `true` keeps them as ductus.yaml's `archive` says (forever,
    /// unless it says otherwise); the windows instead turn it on with their own: how long the
    /// payloads stay (`payloads`), how long their index rows do (`index`, at least as long), and
    /// `rules` by message type and status.
    ///
    /// A message is archived a few minutes after it's received, once it isn't waiting for a
    /// destination; then it's in both places until its retention ends (the archive adds about a
    /// fifth of its size meanwhile). Its partition isn't dropped until everything in it is
    /// archived, so an archive that falls behind keeps messages longer, never loses any. Turned
    /// on for an interface with history, it archives that too, oldest first. What passed its
    /// window goes once a day; a window that would delete sooner than the one applied waits for
    /// `ductus retention confirm <interface>`, a longer one applies at once. Use it where
    /// messages must be kept for years (records, audits, a partner's disputes); leave it off for
    /// feeds the source systems keep anyway. Not for HTTP `respond` mode (it keeps nothing).
    /// Default: `false`. Example: `archive: { payloads: 1y, index: 7y, rules: [{ status:
    /// filtered, payloads: 0 }] }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Archive"))]
    pub archive: crate::archive::Archive,
    /// What operations expects of this interface, in the terms its teams use: something
    /// received within a time (`active_within`) or by a deadline (`active_by`), and queues not
    /// too far behind (`behind`). Breaking one shows as a health state (silent, missed, behind)
    /// in the web UI, `ductus status` and Prometheus, and alerts when a rule names it.
    ///
    /// Nothing is expected by default: the engine can't know that a quiet feed is a problem, so
    /// these are operations' decisions. The exception is `empty_keys` (keys that read empty make
    /// the interface *keyless*), a config mistake rather than a decision. Example: `monitor: {
    /// active_within: 30m, between: "06:00-22:00", behind: 10m }`.
    #[serde(default)]
    pub monitor: crate::monitor::Monitor,
    /// This interface's alerts: more recipients on top of the rules' (`to`), or none at all
    /// (`mute`). The rules in ductus.yaml decide which states alert. Default: the rules' recipients
    /// only. Example: `alert: { to: [lab-team] }`.
    #[serde(default)]
    pub alert: crate::alerts::AlertOptions,
    /// Your company's own documentation fields (a BAA reference, a ticket, a runbook link),
    /// declared in `docs-schema.yaml` and checked by `ductus validate`; the web UI shows them on
    /// the interface's page. The engine itself ignores them. Default: none. Example: `custom: {
    /// baa_signed: "yes", runbook: "https://wiki/adt" }`.
    #[serde(default)]
    pub custom: crate::docs::Custom,

    /// Folder the config was loaded from.
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    /// HL7 v2 over MLLP: the engine listens on `port`, and senders (an EHR, a lab system) connect
    /// and send. Each message is stored before its ACK goes back, so a sender that has its ACK
    /// never has to send it again. Example: `source: { mllp: { port: 6661 } }`.
    Mllp {
        /// The address to listen on: `0.0.0.0` (every IPv4 address of the server), `::` (every
        /// address, IPv6 too), one of the server's addresses, or `127.0.0.1` (this machine only,
        /// for testing). Default: `0.0.0.0`. Example: `host: 10.20.0.15`.
        #[serde(default = "defaults::host")]
        host: String,
        /// The port senders connect to. Each MLLP source needs a port of its own; `ductus new
        /// interface` picks a free one from `ports.mllp` in ductus.yaml, and `ductus validate`
        /// reports two interfaces on one port. Required. Example: `port: 6661`.
        port: u16,
        /// Accept only TLS on this port: the engine presents the `certificate` named here, and
        /// with `clients`, senders must present one too. Senders on plain MLLP can't connect
        /// then, so agree on a date with them. Default: plain MLLP. Example: `tls: { certificate:
        /// ductus-mllp }`.
        #[serde(default)]
        tls: Option<crate::tls::ListenTls>,
        /// Who may connect: addresses (`10.1.30.15`), subnets (`10.1.20.0/24`) and host names
        /// (looked up at start and every 5 minutes). Anyone else is disconnected before a byte is
        /// read and logged once a minute per address. A second line of defence beside the
        /// firewall, and the way to say "only the lab's interface engine". Default: anyone who
        /// can reach the port. Example: `allow: [10.1.20.0/24, epic-bridge01.hospital.org]`.
        #[serde(default)]
        allow: Option<crate::allow::Allow>,
        /// The largest message taken, in MB (MiB). A sender's message over it closes its
        /// connection unanswered, with an error in the log naming the sender; the sender keeps
        /// the message and tries again, so the feed waits until someone raises this or the
        /// sender splits the message. Without a limit, a sender (or anyone who can reach the
        /// port) could fill the engine's memory with one message that never ends. Raise it for a
        /// feed that carries documents (a PDF in an OBX segment); at most 63, so a Ductus link
        /// (64 MB frames) can carry anything taken. Default: `16`. Example: `max_message_mb: 48`.
        #[serde(default = "defaults::max_message_mb")]
        max_message_mb: usize,
    },
    /// An HTTP endpoint: the engine listens on `port` for requests to `path`. In `queue` mode the
    /// body is stored as a message and answered `202 Accepted`; in `respond` mode the code
    /// answers the request itself (a REST API, a lookup). Several HTTP interfaces can share a
    /// port with different paths, if they have the same `tls` and `allow`. Example: `source: {
    /// http: { port: 8080, path: /orders } }`.
    Http {
        /// The address to listen on: `0.0.0.0` (every IPv4 address of the server), `::` (every
        /// address, IPv6 too), one of the server's addresses, or `127.0.0.1` (this machine only).
        /// Default: `0.0.0.0`. Example: `host: 10.20.0.15`.
        #[serde(default = "defaults::host")]
        host: String,
        /// The port to listen on. HTTP interfaces may share one (each with its own path);
        /// `ductus new interface` picks a free one from `ports.http` in ductus.yaml. Required.
        /// Example: `port: 8080`.
        port: u16,
        /// HTTPS only, presenting the `certificate` named here; with `clients`, callers must
        /// present one too. Interfaces sharing a port must name the same. Default: plain HTTP.
        /// Example: `tls: { certificate: ductus-api }`.
        #[serde(default)]
        tls: Option<crate::tls::ListenTls>,
        /// Who may connect: addresses, subnets and host names, as for MLLP. Checked before the
        /// request is read, so interfaces sharing a port must have the same list. Default:
        /// anyone who can reach the port. Example: `allow: [10.1.20.0/24]`.
        #[serde(default)]
        allow: Option<crate::allow::Allow>,
        /// The path requests come to, starting with `/`. `{name}` parts match one path segment
        /// and are given to the code (`/patients/{mrn}` takes `/patients/12345`). Two interfaces
        /// on one port can't have the same method and path. Required. Example: `path:
        /// /patients/{mrn}`.
        path: String,
        /// The HTTP method this interface answers: `GET`, `POST`, `PUT`, `PATCH` or `DELETE`.
        /// Default: `POST`. Example: `method: GET`.
        #[serde(default = "defaults::post")]
        method: String,
        /// - `queue`: store the request body as a message, answer `202 Accepted` once it's
        ///   stored, and deliver it like any other message. For senders that push data.
        /// - `respond`: run the code on the request and send its result back as the response,
        ///   at once. Nothing is stored or queued, and there's no destination; if something
        ///   fails, the caller gets an error status and decides whether to try again. For REST
        ///   APIs and lookups that other systems call and wait on.
        ///
        /// Default: `queue`. Example: `mode: respond`.
        #[serde(default)]
        mode: HttpMode,
        /// The largest request body taken, in MB (MiB). A larger one is answered `413 Payload
        /// Too Large` before it is stored or reaches the code, so the caller knows. Bodies are
        /// read whole into memory: the limit keeps one caller from filling it. Raise it for an
        /// API that takes documents (a FHIR bundle with attachments); at most 63, so a Ductus link
        /// (64 MB frames) can carry anything taken. Default: `16`. Example: `max_message_mb: 32`.
        #[serde(default = "defaults::max_message_mb")]
        max_message_mb: usize,
        /// Who may call: named API keys, bearer tokens (JWT) from an identity provider, or both
        /// (either passes). A caller without one is answered `401` before the body is read. The
        /// code gets the caller's name in respond mode (`req.caller`). Default: anyone who can
        /// reach the port (with `allow` and `tls.clients` as the only checks). Example: `auth: {
        /// keys: { clinic-a: "${secret:CLINIC_A_KEY}" } }`.
        #[serde(default)]
        auth: Option<HttpAuth>,
        /// How many requests a minute each caller may make (each address, without `auth`), on
        /// this engine: over it, `429 Too Many Requests` with `Retry-After`. For a partner's
        /// runaway retry loop, or a quota you promised. Default: no limit. Example: `limit: {
        /// per_minute: 600 }`.
        #[serde(default)]
        limit: Option<CallerLimit>,
        /// A JSON Schema file (in the interface's folder) every request body must match, for
        /// `format: json`: a body it rejects is answered `400` with what's wrong, before it's
        /// stored or reaches the code, so the sender knows at once. Default: none. Example:
        /// `schema: order.schema.json`.
        #[serde(default)]
        schema: Option<String>,
    },
    /// Files dropped in a folder on this server (or a share it mounts): each file, or each record
    /// in it with `split: records`, becomes a message. A file is moved or deleted only after
    /// everything in it is stored. Example: `source: { file: { dir: in, pattern: "*.hl7" } }`.
    File(FileSource),
    /// Files on an SFTP server, named by `server` (an `sftp:` entry in resources.yaml); the same
    /// options as `file`. The engine logs in, picks up what's ready, and moves or deletes it on
    /// the server. Example: `source: { sftp: { server: lab_server, dir: outbound } }`.
    Sftp(FileSource),
    /// No input: the code runs on a timer (`every` or `cron`) and what it returns becomes the
    /// message, for jobs that pull (a nightly query, an API polled every few minutes). A run is
    /// skipped while the previous one is still waiting. Needs a `script`. Example: `source: {
    /// schedule: { cron: "0 2 * * *" } }`.
    Schedule(Schedule),
    /// Messages routed from other interfaces (`destinations: { <this one>: { interface: <this one> } }`), with no
    /// listener of its own. Each is stored in the same transaction that marks it sent at the
    /// other interface, so nothing is lost or doubled between them. Use it to split a busy feed
    /// or to share one feed's preparation among several. Example: `source: internal`.
    Internal,
    /// Messages from another Ductus engine's `ductus:` destination, over the Ductus link
    /// (docs/link-protocol.md): many in flight on one connection, in order per ordering key,
    /// each stored once whatever breaks. They arrive on the engine's one link port (`link:` in
    /// ductus.yaml), not a port of the interface's own. Example: `source: { link: { from:
    /// ["CN=ductus-a.hospital.org"] } }`.
    Link(LinkSource),
}

/// `source: { link: ... }`: which sending engines may send to this interface.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkSource {
    /// The sending engines whose messages this interface takes, by their certificates (issued by
    /// `link.tls.clients.ca` in ductus.yaml): patterns as a TLS listener's `clients.subjects`
    /// (`CN=...`, `O=..., OU=...`, `DNS=...`, with `*` and `?`). Any other engine is refused at
    /// its `hello`, with the reason on its destination. Required. Example: `from:
    /// ["CN=ductus-a.hospital.org"]`.
    pub from: Vec<String>,
    /// What this interface takes, said to each sending engine when it connects: the sender
    /// compares it with what it sends and names what differs (format and ordering key always;
    /// `types` and `version` when both sides declare them). Default: format and key only, and a
    /// difference warns. Example: `contract: { types: [ADT], version: "2.5.1", on_mismatch:
    /// refuse }`.
    #[serde(default)]
    pub contract: LinkContract,
    /// Check what each engine on a message's way signed (`sign: true` on their `ductus`
    /// destinations): that it comes from the engine it says, through the engines it says, and that
    /// nobody changed it without signing for that.
    ///
    /// Without it, signatures that come are kept and passed on, and not checked. Use it where a
    /// message comes through another engine (A to B to C): TLS already proves who the neighbour
    /// is, this proves who was before it. Default: not checked. Example: `signed: { ca: sites-ca,
    /// origins: ["CN=ductus-a.hospital.org"], on_failure: refuse }`.
    #[serde(default)]
    pub signed: Option<LinkSigned>,
}

/// `signed:` on a `link` source: whose signatures count, and what a message without them gets.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkSigned {
    /// The CA (a `certificates:` entry in resources.yaml) that issued the certificates of every
    /// engine on the way, not only the sending one's. Required. Example: `ca: sites-ca`.
    pub ca: String,
    /// The engines a message may come from first, by their certificates: patterns as in `from`.
    /// Default: any engine whose certificate `ca` issued. Example: `origins:
    /// ["CN=ductus-a.hospital.org"]`.
    #[serde(default)]
    pub origins: Vec<String>,
    /// What a message gets that isn't signed, or whose signatures don't check out.
    ///
    /// - `warn`: it's taken; its page says what's wrong, the log says so once a minute, and
    ///   `ductus_link_unproven_total` counts it. Start here: it shows what would be refused.
    /// - `refuse`: it isn't taken. The sending engine quarantines it with the reason, and the
    ///   messages after it go on.
    ///
    /// Default: `warn`. Example: `on_failure: refuse`.
    #[serde(default)]
    pub on_failure: OnMismatch,
}

/// What one side of a link declares about its messages (`contract:` on a `ductus` destination
/// and on a `link` source).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkContract {
    /// The message types sent (on a destination) or taken (on a link source), as MSH-9 reads:
    /// `ADT^A01`, or `ADT` for every ADT event. Default: not declared (not compared). Example:
    /// `types: [ADT^A01, ADT^A08]`.
    #[serde(default)]
    pub types: Vec<String>,
    /// The HL7 version sent or expected (MSH-12). Default: not declared (not compared).
    /// Example: `version: "2.5.1"`.
    #[serde(default)]
    pub version: Option<String>,
    /// On a link source only: what a difference does.
    ///
    /// - `warn`: the stream is taken; both engines log what differs once per connection, and the
    ///   sender's destination page lists it.
    /// - `refuse`: the stream is refused with what differs: the sender's messages wait, its
    ///   destination stalls with the reason, and its alert fires.
    ///
    /// Default: `warn`. Example: `on_mismatch: refuse`.
    #[serde(default)]
    pub on_mismatch: OnMismatch,
}

impl LinkContract {
    /// What's wrong with it, if anything: an empty type, or a type that isn't a message code
    /// with an optional event (`ADT`, `ADT^A01`).
    pub fn problem(&self) -> Option<String> {
        for t in &self.types {
            let mut parts = t.split('^');
            let code = parts.next().unwrap_or("").trim();
            let event = parts.next().map(str::trim);
            let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            if !word(code) || event.is_some_and(|e| !word(e)) {
                return Some(format!("`{t}` isn't a message type (like ADT^A01, or ADT for every ADT event)"));
            }
        }
        if self.version.as_deref().is_some_and(|v| v.trim().is_empty()) {
            return Some("`version` is empty".into());
        }
        None
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OnMismatch {
    /// Take the stream; log and show what differs.
    #[default]
    Warn,
    /// Refuse the stream, saying what differs.
    Refuse,
}

impl Source {
    /// What kind of source it is, as written in interface.yaml.
    pub fn kind(&self) -> &'static str {
        match self {
            Source::Mllp { .. } => "mllp",
            Source::Http { .. } => "http",
            Source::File(_) => "file",
            Source::Sftp(_) => "sftp",
            Source::Schedule(_) => "schedule",
            Source::Internal => "internal",
            Source::Link(_) => "link",
        }
    }

    /// Who may connect, for a listening source with an `allow:` list.
    pub fn allow(&self) -> Option<&crate::allow::Allow> {
        match self {
            Source::Mllp { allow, .. } | Source::Http { allow, .. } => allow.as_ref(),
            _ => None,
        }
    }

    /// The largest message a listening source takes, in bytes (`max_message_mb`).
    pub fn max_message(&self) -> Option<usize> {
        match self {
            Source::Mllp { max_message_mb, .. } | Source::Http { max_message_mb, .. } => {
                Some(max_message_mb.saturating_mul(1 << 20))
            }
            _ => None,
        }
    }
}

/// `max_message_mb`'s default: the MLLP framing's own (16 MiB, as `fetch()`'s answers).
pub const DEFAULT_MAX_MESSAGE_MB: usize = 16;
/// `max_message_mb`'s ceiling: under the Ductus link's largest frame (64 MiB with its header), so
/// any message taken can be passed on to another engine.
pub const MAX_MESSAGE_MB: usize = 63;

/// Watch a folder for files. Each file (or each record in it, with `split: records`) becomes a
/// message. A file is moved or deleted only after everything in it is stored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FileSource {
    /// The SFTP server to read from: an `sftp:` entry in resources.yaml, which holds its address
    /// and login. Only for `sftp` sources, and required there. Example: `server: lab_server`.
    #[serde(default)]
    pub server: Option<String>,
    /// The folder to watch. A local folder is relative to the interface's folder unless written
    /// whole (`/data/inbound/lab`, or on Windows `D:\inbound\lab`, in single quotes); an SFTP
    /// folder is relative to the folder the login starts in. Only files directly in it are read,
    /// not subfolders. Required. Example: `dir: inbound`.
    pub dir: String,
    /// Which file names to pick up, with `*` (any characters) and `?` (one character). Names
    /// starting with `.` are never picked up, since writers often use them for files still being
    /// written. Default: `*` (every file). Example: `pattern: "ADT_*.hl7"`.
    #[serde(default = "defaults::pattern")]
    pub pattern: String,
    /// How often the folder is looked at, at least `100ms`. A file is picked up once its size
    /// and time are the same at two looks in a row, so a file still being written is never read
    /// half-done: a file appears one to two polls after its writer finishes. Lower it for quicker
    /// pickup; on SFTP each look is a listing on the server. Default: `10s`. Example: `poll:
    /// 30s`.
    #[serde(default = "defaults::poll", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub poll: Duration,
    /// Pick a file up only once a marker file next to it exists: with `marker: .done`, `a.csv`
    /// is read once `a.csv.done` appears. For writers that say when they're finished (many
    /// mainframe and batch jobs do); the file is then read at the next look, without waiting for
    /// it to stop changing. The marker goes with the file. Default: none (wait until the file
    /// stops changing). Example: `marker: .done`.
    #[serde(default)]
    pub marker: Option<String>,
    /// What happens to a file once everything in it is stored: `move` it to `archive_dir`, or
    /// `delete` it. Moving keeps a copy to look at or drop in again; the engine never deletes
    /// what it moved, so clean the archive yourself. Default: `move`. Example: `after: delete`.
    #[serde(default)]
    pub after: After,
    /// Where `after: move` puts files, relative to the interface's folder (or the SFTP login
    /// folder) unless written whole. Default: `archive` inside `dir`. Example: `archive_dir:
    /// /data/archive/lab`.
    #[serde(default)]
    pub archive_dir: Option<String>,
    /// - `none`: each file is one message.
    /// - `records`: each record in a file is a message, read as a stream, so a file of any size
    ///   works: an HL7 batch file is split at each MSH, CSV at each row (the header line kept
    ///   with every row), fixed-length, text and JSON Lines at each line. If the engine stops
    ///   halfway, it carries on from the last record stored.
    ///
    /// A file as one message is limited to 256 MB; split bigger ones. XML files are always one
    /// message each. Default: `none`. Example: `split: records`.
    #[serde(default)]
    pub split: Split,
    /// OpenPGP: decrypt each file with our key (`decrypt:`), and take only files signed by the
    /// partner's key (`verify:`), both `pgp:` entries in resources.yaml. Nothing in a file is
    /// stored until its signature is checked. A file that isn't encrypted to our key, isn't
    /// signed by theirs, or was damaged is stored quarantined as received, with why, moved like
    /// any file, and the next file is read. `split: records` works on the decrypted text.
    /// Default: files are read as they are. Example: `pgp: { decrypt: ours, verify: payer }`.
    #[serde(default)]
    pub pgp: Option<crate::pgp::Receive>,
}

impl FileSource {
    /// Where processed files go (`after: move`).
    pub fn archive(&self) -> String {
        self.archive_dir.clone().unwrap_or_else(|| format!("{}/archive", self.dir.trim_end_matches('/')))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum After {
    #[default]
    Move,
    Delete,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Split {
    #[default]
    None,
    Records,
}

/// When a schedule source runs: `every: 15m`, or `cron: "0 2 * * *"` (in `timezone`, or the
/// engine's).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// Run at start, then at this interval: for polling (an API every `5m`). Give this or
    /// `cron`, not both. Example: `every: 15m`.
    #[serde(default, deserialize_with = "duration_opt")]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::Duration>"))]
    pub every: Option<Duration>,
    /// Run at the times a five-field cron expression gives (minute, hour, day of month, month,
    /// day of week), on the clock of `timezone`: for jobs at a time of day. Runs missed while
    /// the engine was down are made up by one run at start, not one per missed time. Give this
    /// or `every`. Example: `cron: "0 2 * * *"` (02:00 every day).
    #[serde(default)]
    pub cron: Option<String>,
    /// The time zone `cron` is read in, as an IANA name: for a partner in another zone (a file
    /// a New York payer posts at 06:00 their time). Daylight saving follows the zone's rules: a
    /// time skipped in spring runs at the first minute after the gap, a time that repeats in
    /// autumn runs once. Only with `cron` (`every` counts elapsed time, which no zone changes).
    /// Default: ductus.yaml's `timezone`, else the server's zone. Example: `timezone:
    /// America/New_York`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::TimeZone>"))]
    pub timezone: Option<crate::zone::Zone>,
}

/// Problems with how a set of interfaces share network ports: two MLLP listeners on one port,
/// MLLP and HTTP on one port, two interfaces handling the same HTTP method and path, or HTTP
/// interfaces on one port with different `tls`. (Several HTTP interfaces may share a port with
/// different routes: they share one server.)
pub fn check_endpoints<'a>(configs: impl IntoIterator<Item = &'a InterfaceConfig>) -> Vec<Problem> {
    use std::collections::HashMap;
    let mut problems = Vec::new();
    let mut mllp: HashMap<u16, &str> = HashMap::new();
    let mut http_ports: HashMap<u16, &str> = HashMap::new();
    let mut http_tls: HashMap<u16, (&str, &Option<crate::tls::ListenTls>)> = HashMap::new();
    let mut http_allow: HashMap<u16, (&str, &Option<crate::allow::Allow>)> = HashMap::new();
    let mut routes: HashMap<(u16, String, String), &str> = HashMap::new();
    // Each is about the interface found second, at its source's port.
    for c in configs {
        match &c.source {
            Source::Mllp { port, .. } => {
                let first = *mllp.entry(*port).or_insert(&c.name);
                if first != c.name {
                    let text = format!("port {port}: MLLP listeners for both `{first}` and `{}`", c.name);
                    problems.push(Problem::new(text, &c.name, &["source", "mllp", "port"]));
                }
            }
            Source::Http { port, method, path, tls, allow, .. } => {
                http_ports.entry(*port).or_insert(&c.name);
                let (first, first_tls) = *http_tls.entry(*port).or_insert((&c.name, tls));
                if first_tls != tls {
                    let text = format!(
                        "port {port}: `{first}` and `{}` share it with different `tls` (one server per port: give them the same)",
                        c.name
                    );
                    problems.push(Problem::new(text, &c.name, &["source", "http", "tls"]));
                }
                // Checked before anything is read, so before the path is known: one list per port.
                let (first, first_allow) = *http_allow.entry(*port).or_insert((&c.name, allow));
                if first_allow != allow {
                    let text = format!(
                        "port {port}: `{first}` and `{}` share it with different `allow` (it's checked before the request is read: give them the same)",
                        c.name
                    );
                    problems.push(Problem::new(text, &c.name, &["source", "http", "allow"]));
                }
                let key = (*port, method.to_ascii_uppercase(), path.clone());
                if let Some(other) = routes.insert(key, &c.name) {
                    let text = format!(
                        "port {port}: `{other}` and `{}` both handle {} {path}",
                        c.name,
                        method.to_ascii_uppercase()
                    );
                    problems.push(Problem::new(text, &c.name, &["source", "http", "path"]));
                }
            }
            // The link's port is the engine's (`link.listen`), not the interface's.
            Source::File(_) | Source::Sftp(_) | Source::Schedule(_) | Source::Internal | Source::Link(_) => {}
        }
    }
    for (port, m) in &mllp {
        if let Some(h) = http_ports.get(port) {
            let text = format!("port {port}: MLLP (`{m}`) and HTTP (`{h}`) can't share a port");
            problems.push(Problem::new(text, h, &["source", "http", "port"]));
        }
    }
    problems.sort_by(|a, b| a.text.cmp(&b.text));
    problems
}

/// The pool of interfaces without `pool:`, and of cluster members started without `--pool`
/// (1.2.5).
pub const DEFAULT_POOL: &str = "default";

/// What a pool's name may be (`pool:` on an interface, `--pool` on a cluster member).
pub const POOL_NAME: &str = "a pool's name is 1 to 63 lower-case letters, digits, `-` or `_` (e.g. `epic`)";

/// Whether `name` may name a pool (`POOL_NAME`).
pub fn is_pool_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Problems with routes between interfaces (`destinations: { b: { interface: b } }`): a target that
/// doesn't exist or doesn't have `source: internal`, a format the target doesn't read, and
/// loops (a message would go round forever).
pub fn check_routes<'a>(configs: impl IntoIterator<Item = &'a InterfaceConfig>) -> Vec<Problem> {
    use std::collections::{BTreeMap, BTreeSet};
    let configs: BTreeMap<&str, &InterfaceConfig> = configs.into_iter().map(|c| (c.name.as_str(), c)).collect();
    let mut problems = Vec::new();
    let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for c in configs.values() {
        for (name, d) in c.destinations() {
            let Some(target) = d.route() else { continue };
            let from = c.label_destination(name);
            let route = [c.destination_key(name), vec!["interface"]].concat();
            let Some(t) = configs.get(target) else {
                problems.push(Problem::new(format!("{from}: no interface named `{target}`"), &c.name, &route));
                continue;
            };
            if !matches!(t.source, Source::Internal) {
                let text = format!(
                    "{from} routes to `{target}`, which has a `{}` source: give `{target}` `source: internal`",
                    t.source.kind()
                );
                problems.push(Problem::new(text, &c.name, &route));
                continue;
            }
            if c.pool() != t.pool() {
                let text = format!(
                    "{from} routes to `{target}`, which is in the pool `{}`, not `{}`: a route stores into its target on \
                     the cluster member that sends it, so give both the same `pool:`",
                    t.pool(),
                    c.pool()
                );
                problems.push(Problem::new(text, &c.name, &route));
                continue;
            }
            let output = c.output_for(d);
            if *output != t.format {
                let text = format!(
                    "{from} sends {} but `{target}` reads {}: set `output:` on the destination or `format:` on `{target}`",
                    output.name(),
                    t.format.name()
                );
                problems.push(Problem::new(text, &c.name, &route));
            }
            edges.entry(c.name.as_str()).or_default().insert(target);
        }
    }
    // Loops: depth-first from each interface, in name order, so each loop is reported once
    // (from its first name).
    let mut reported: BTreeSet<BTreeSet<&str>> = BTreeSet::new();
    for &start in edges.keys() {
        let mut stack = vec![(start, vec![start])];
        while let Some((at, path)) = stack.pop() {
            for &next in edges.get(at).into_iter().flatten() {
                if next == start {
                    let members: BTreeSet<&str> = path.iter().copied().collect();
                    if reported.insert(members) {
                        // About the first interface's route into the loop.
                        let into = path.get(1).copied().unwrap_or(start);
                        let c = configs[start];
                        let key = c
                            .destinations()
                            .find(|(_, d)| d.route() == Some(into))
                            .map(|(name, _)| [c.destination_key(name), vec!["interface"]].concat())
                            .unwrap_or_default();
                        let text = format!("routes loop: {} → {start}", path.join(" → "));
                        problems.push(Problem::new(text, start, &key));
                    }
                } else if next > start && !path.contains(&next) {
                    let mut longer = path.clone();
                    longer.push(next);
                    stack.push((next, longer));
                }
            }
        }
    }
    problems.sort_by(|a, b| a.text.cmp(&b.text));
    problems
}

/// Interfaces with `source: internal` that no interface routes to: they'd never get anything.
pub fn unrouted<'a>(configs: impl IntoIterator<Item = &'a InterfaceConfig> + Clone) -> Vec<&'a str> {
    let targets: std::collections::BTreeSet<&str> =
        configs.clone().into_iter().flat_map(|c| c.destinations().filter_map(|(_, d)| d.route())).collect();
    configs
        .into_iter()
        .filter(|c| matches!(c.source, Source::Internal) && !targets.contains(c.name.as_str()))
        .map(|c| c.name.as_str())
        .collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum HttpMode {
    #[default]
    Queue,
    Respond,
}

/// One function the engine calls: where it is and the formats it's called with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// The file that exports it (the interface's `script`, or the destination's).
    pub module: PathBuf,
    /// Its exported name.
    pub name: String,
    /// `InterfaceConfig::format_spec` for it.
    pub formats: String,
}

/// What to write instead of a `destination:` (removed in 0.7.4): its settings under
/// `destinations:` with a name. Names only keys, never values: they may hold secrets.
fn removed_destination(config: &InterfaceConfig, old: &serde_yaml_ng::Value) -> String {
    let keys: Vec<String> = match old {
        serde_yaml_ng::Value::Mapping(m) => m.keys().filter_map(|k| k.as_str().map(|k| format!("`{k}`"))).collect(),
        _ => Vec::new(),
    };
    let name = suggested_name(config, old);
    let held = if keys.is_empty() { String::new() } else { format!(" ({})", keys.join(", ")) };
    // The two lines' comments in one column.
    let (first, second) = (format!("    {name}:"), "      ...".to_string());
    let width = first.len().max(second.len()) + 3;
    format!(
        "`destination:` is no longer read: every destination has a name (shown in the web UI, alerts, `ductus pause` and the history). Write `destinations:` with a name, and what `destination:` held{held} one level under it:\n\n  destinations:\n{first:width$}# a name of your choosing: where it goes\n{second:width$}# the settings `destination:` had, unchanged\n\nMessages still waiting for the old name (`default`) in a database are filtered at the next start, as for any removed destination."
    )
}

/// A name for a destination being moved from `destination:`: where it routes, the receiving
/// application, or its host's first label; else `receiver`.
fn suggested_name(config: &InterfaceConfig, old: &serde_yaml_ng::Value) -> String {
    let slug = |s: &str| {
        let s: String = s
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' })
            .collect();
        let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
        (!s.is_empty() && s.len() <= 64).then_some(s)
    };
    let get = |path: &[&str]| -> Option<String> {
        let mut v = old;
        for p in path {
            v = v.get(p)?;
        }
        v.as_str().map(str::to_string)
    };
    let host = |h: String| {
        let first = h.split('.').next().unwrap_or_default().to_string();
        (h.parse::<std::net::IpAddr>().is_err() && first != "localhost").then_some(first)
    };
    get(&["interface"])
        .or_else(|| config.about.to.application.clone().filter(|a| !a.trim().is_empty()))
        .or_else(|| get(&["mllp", "host"]).and_then(host))
        .or_else(|| get(&["sftp", "server"]))
        .or_else(|| get(&["http", "api"]))
        .and_then(|s| slug(&s))
        .unwrap_or_else(|| "receiver".into())
}

/// One destination: where to (`connector`) and how messages are prepared for it. What each
/// setting means is on `RawDestination`, the destination as written.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawDestination")]
pub struct DestinationConfig {
    pub connector: Destination,
    /// Its own code file, relative to the interface's folder.
    pub script: Option<PathBuf>,
    pub transform: Option<String>,
    /// Which messages it gets, said without code (`crate::when`).
    pub when: Option<crate::when::When>,
    pub output: Option<Format>,
    pub retry: Option<Retry>,
    pub rate_limit: Option<RateLimit>,
    pub save_output: bool,
    pub application: Option<String>,
    pub vendor: Option<String>,
    pub owner: Option<String>,
    pub monitor: crate::monitor::DestinationMonitor,
    pub custom: crate::docs::Custom,
    /// Where its messages go while its receiver is down (1.2.8): another connector, with the
    /// destination's own code, format and retries.
    pub fallback: Option<Box<Fallback>>,
    /// Pause the destination once it has delivered nothing for this long while failing (1.2.8).
    pub hold_after: Option<Duration>,
}

/// One connection a destination makes (`InterfaceConfig::connections`): its own, or its
/// fallback's.
#[derive(Debug, Clone)]
pub struct Connection<'a> {
    /// The destination's name.
    pub destination_name: &'a str,
    pub destination: &'a DestinationConfig,
    /// Its `fallback:`'s connector, not its own.
    pub fallback: bool,
}

impl<'a> Connection<'a> {
    /// How it's named in messages and lists: `lab`, or `lab (fallback)`.
    pub fn name(&self) -> String {
        match self.fallback {
            false => self.destination_name.to_string(),
            true => format!("{} (fallback)", self.destination_name),
        }
    }

    /// Where it's written in interface.yaml: `destinations.lab`, or `destinations.lab.fallback`.
    pub fn at(&self) -> Vec<&'a str> {
        let mut at = vec!["destinations", self.destination_name];
        if self.fallback {
            at.push("fallback");
        }
        at
    }

    pub fn connector(&self) -> &'a Destination {
        &self.destination.connector
    }
}

/// A destination's `fallback:` (1.2.8): after its sends have failed for `after`, its messages go
/// to `destination` instead, the same destination with the fallback's connector (so its code,
/// format, retries and owner are the destination's own).
#[derive(Debug, Clone)]
pub struct Fallback {
    pub after: Duration,
    pub destination: DestinationConfig,
}

/// A destination in a schema: one connector key (`mllp`, `file`, ...) beside the options, as
/// `RawDestination` reads it (exactly one, nothing else). The options are defined once
/// (`DestinationOptions`) and each connector's branch points at them.
#[cfg(test)]
impl schemars::JsonSchema for DestinationConfig {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Destination".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let defined = serde_json::to_value(generator.subschema_for::<RawDestination>()).expect("JSON");
        let at = defined["$ref"].as_str().expect("options are a definition").to_string();
        let options = serde_json::to_value(RawDestination::json_schema(generator)).expect("JSON");
        let connectors = serde_json::to_value(Destination::json_schema(generator)).expect("JSON");
        let variants = connectors["oneOf"].as_array().expect("one schema per connector");
        let one_of: Vec<serde_json::Value> = variants
            .iter()
            .map(|variant| {
                let keys = options["properties"].as_object().into_iter().flat_map(|p| p.keys());
                let mut properties: serde_json::Map<String, serde_json::Value> =
                    keys.map(|k| (k.clone(), serde_json::json!({ "$ref": format!("{at}/properties/{k}") }))).collect();
                let (key, connector) = variant["properties"].as_object().and_then(|p| p.iter().next()).expect("a key");
                let mut connector = connector.clone();
                if let (Some(d), None) = (variant.get("description"), connector.get("description")) {
                    connector["description"] = d.clone();
                }
                properties.insert(key.clone(), connector);
                serde_json::json!({
                    "type": "object",
                    "properties": properties,
                    "required": [key],
                    "additionalProperties": false
                })
            })
            .collect();
        schemars::json_schema!({ "oneOf": one_of, "x-type": "a connector (mllp, file, sftp, http, interface) and options" })
    }
}

impl DestinationConfig {
    /// The exported function that prepares this destination's messages.
    pub fn function(&self) -> &str {
        self.transform.as_deref().unwrap_or("transform")
    }

    /// The receiving system as configured on the destination itself (may be unknown).
    pub fn system(&self) -> System {
        System::new(&self.application, &self.vendor)
    }

    /// The interface it routes to (`interface: <name>`), if that's where it sends.
    pub fn route(&self) -> Option<&str> {
        match &self.connector {
            Destination::Interface(target) => Some(target),
            _ => None,
        }
    }

    /// The resources.yaml entry it sends through, if any: an SFTP server or an API.
    pub fn resource(&self) -> Option<(Kind, &str)> {
        match &self.connector {
            Destination::Sftp { server, .. } => Some((Kind::Sftp, server)),
            Destination::Http { api: Some(api), .. } => Some((Kind::Api, api)),
            _ => None,
        }
    }
}

/// A destination as written: exactly one connector key (`mllp`, `file`, `sftp`, `http`) next to
/// the options. Read through this so unknown keys are still errors.
#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "DestinationOptions"))]
#[serde(deny_unknown_fields)]
struct RawDestination {
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    mllp: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    file: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    sftp: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    http: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    interface: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    #[cfg_attr(test, schemars(skip))]
    ductus: Option<serde_yaml_ng::Value>,
    /// This destination's code: a TypeScript file relative to the interface's folder, exporting
    /// `transform(msg, meta)` (or the function `transform:` names). The standard shape: one file
    /// per destination, so each destination's code reads on its own however many there are;
    /// helpers they share go in another file both import (module-level values in a destination's
    /// own file are its own). Each destination runs its code on the message as it was received,
    /// never on another destination's result.
    ///
    /// Without it, the destination runs the interface's `script`, or gets messages as they came
    /// when there's none. Default: none. Example: `script: lab.ts`.
    #[serde(default)]
    script: Option<PathBuf>,
    /// The exported function that prepares messages for this destination, in its `script` (or
    /// the interface's): for several destinations sharing one file, or a name that says more.
    /// Default: `transform`. Example: `transform: toBilling`.
    #[serde(default)]
    transform: Option<String>,
    /// Which messages this destination gets, said without code: paths in the interface's
    /// `format` (the same paths as `ordering.key`), each with the value it must read, a list of
    /// values (any one), or `{ not: … }` (none of them). Every condition must hold. A message
    /// that fails one is filtered for this destination with the reason (`when: MSH-9.2 is "A08",
    /// not A01 or A03`), as `kill()` does, so the message's page says why the receiver didn't get
    /// it; other destinations are unaffected.
    ///
    /// It's checked before the destination's code runs, on the message as it was received: a
    /// message it filters costs no call into the code, and with `script` too, the code sees only
    /// what `when` let through. Use it for routing a reader should see at a glance (event types,
    /// facilities, a patient class); use code for anything more (conditions joined by "or",
    /// comparisons, lookups). Paths read empty when the field is missing, so `{ not: "" }` means
    /// "has a value". `ductus validate` warns when the interface's fixtures show no message it
    /// lets through. Default: none, every message. Example: `when: { MSH-9.2: [A01, A03] }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::when::When>"))]
    when: Option<crate::when::When>,
    /// The format this destination's results are written in, when it differs from the
    /// interface's `output` (one receiver wants HL7, another JSON). Same values as `format`.
    /// Default: the interface's `output`, else its `format`. Example: `output: json`.
    #[serde(default, deserialize_with = "crate::format::deserialize_opt")]
    output: Option<Format>,
    /// This destination's own retry settings, in place of the interface's `retry` (all of them:
    /// what isn't given here takes its default, not the interface's value). Example: `retry: {
    /// max_attempts: 10 }`.
    #[serde(default)]
    retry: Option<Retry>,
    /// This destination's own rate limit, in place of the interface's `rate_limit`. Example:
    /// `rate_limit: { per_minute: 60 }`.
    #[serde(default)]
    rate_limit: Option<RateLimit>,
    /// Keep a copy of exactly what was sent to this destination, beside the original.
    ///
    /// Off by default because what was sent can be made again from the original by the code,
    /// and copies cost space: about 1.15 GB per million deliveries of a typical HL7 message.
    /// Turn it on where you must be able to show what a receiver got (a billing or regulatory
    /// feed), or to compare a code change against what was really sent (`ductus replay
    /// --against stored`). Copies are kept as long as their messages. Default: `false`.
    /// Example: `save_output: true`.
    #[serde(default)]
    save_output: bool,
    /// The receiving application, when this destination's differs from `about.to` (an interface
    /// that sends to several systems). `ductus impact` and the web UI use it. Default:
    /// `about.to.application`. Example: `application: Sunquest Lab`.
    #[serde(default)]
    application: Option<String>,
    /// The receiving application's vendor, when this destination's differs from `about.to`.
    /// Default: `about.to.vendor`. Example: `vendor: Sunquest`.
    #[serde(default)]
    vendor: Option<String>,
    /// Who to ask about this destination, when it isn't the interface's `about.owner` (its code
    /// or its receiver is another team's): best written as an email address. Alert rules that
    /// send to `owner` reach them for this destination's alerts. Default: `about.owner`.
    /// Example: `owner: billing-it@hospital.org`.
    #[serde(default)]
    owner: Option<String>,
    /// This destination's own `behind` limit, in place of the interface's `monitor.behind` (an
    /// archive may lag an hour; the lab may not). Default: the interface's. Example: `monitor: {
    /// behind: 2h }`.
    #[serde(default)]
    monitor: crate::monitor::DestinationMonitor,
    /// Your company's documentation fields for this destination (those whose `applies_to` in
    /// `docs-schema.yaml` includes `destination`). Default: none. Example: `custom: { analyst:
    /// ana@hospital.org }`.
    #[serde(default)]
    custom: crate::docs::Custom,
    /// Another receiver for this destination's messages while its own is down: after its sends
    /// have failed for `after`, each message goes to the fallback instead, until a send to the
    /// receiver works again. One connector key (`mllp`, `file`, `sftp` or `http`) beside `after`;
    /// the message is the one this destination's code made, and its retries, rate limit and
    /// owner are the destination's own.
    ///
    /// For a receiver with a standby (a second lab server, a disaster-recovery site), or a
    /// folder someone loads by hand when the receiver is back. While the receiver is down, the
    /// engine tries it again with a real message at most every `retry.max_backoff` (one worker at
    /// a time), and sends the rest to the fallback; the first send there that works ends it. A
    /// message sent to the fallback counts as sent: the receiver never gets it, and its page says
    /// where it went. Each engine judges its own sends (in a cluster, each member). Not for
    /// `interface` or `ductus` destinations. Default: none, the destination's messages wait and
    /// are retried. Example: `fallback: { after: 5m, mllp: { host: lab-dr.hospital.org, port:
    /// 7001 } }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<Fallback>"))]
    fallback: Option<RawFallback>,
    /// Pause the destination by itself once it has delivered nothing for this long while its
    /// sends fail (to the receiver, and to its `fallback` if it has one): the messages wait,
    /// nothing is retried, and the destination shows as stalled ("held by the engine") until a
    /// person resumes it (`ductus resume`, the console). For a receiver that must not get a
    /// backlog unannounced when it comes back (its team checks it first), or one whose failures
    /// cost something per try. The pause is recorded in the audit log as the engine's, and
    /// reaches every member of a cluster. At least `1m`, and longer than `fallback.after`.
    /// Default: none, retried until it works. Example: `hold_after: 30m`.
    #[serde(default, deserialize_with = "duration_opt")]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::Duration>"))]
    hold_after: Option<Duration>,
}

/// A destination's `fallback:` as written: `after` beside exactly one connector key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFallback {
    #[serde(default = "defaults::fallback_after", deserialize_with = "duration")]
    after: Duration,
    #[serde(default)]
    mllp: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    file: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    sftp: Option<serde_yaml_ng::Value>,
    #[serde(default)]
    http: Option<serde_yaml_ng::Value>,
}

/// `fallback:` in a schema: `after` beside one of the connectors it can use.
#[cfg(test)]
impl schemars::JsonSchema for Fallback {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Fallback".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let connectors = serde_json::to_value(Destination::json_schema(generator)).expect("JSON");
        let duration =
            serde_json::to_value(generator.subschema_for::<crate::schema::shapes::Duration>()).expect("JSON");
        let after = serde_json::json!({
            "allOf": [duration],
            "description": "How long the destination's sends must have failed before its messages go to the fallback. \
        A receiver's restart usually takes less; what goes to the fallback the receiver never gets. Default: `5m`. Example: `after: 2m`."
        });
        let one_of: Vec<serde_json::Value> = connectors["oneOf"]
            .as_array()
            .expect("one schema per connector")
            .iter()
            .filter_map(|variant| {
                let (key, connector) = variant["properties"].as_object().and_then(|p| p.iter().next())?;
                FALLBACK_CONNECTORS.contains(&key.as_str()).then(|| {
                    let mut connector = connector.clone();
                    if let (Some(d), None) = (variant.get("description"), connector.get("description")) {
                        connector["description"] = d.clone();
                    }
                    serde_json::json!({
                        "type": "object",
                        "properties": { "after": after, key.as_str(): connector },
                        "required": [key],
                        "additionalProperties": false
                    })
                })
            })
            .collect();
        schemars::json_schema!({ "oneOf": one_of, "x-type": "`after` and a connector (mllp, file, sftp, http)" })
    }
}

/// The connectors a `fallback:` can use: those that send to a receiver (a route stores, and a
/// link has its own answers).
#[cfg(test)]
const FALLBACK_CONNECTORS: [&str; 4] = ["mllp", "file", "sftp", "http"];

/// One connector key's value as a connector: `(kind, value)` → `Destination`.
fn read_connector(kind: &str, value: serde_yaml_ng::Value) -> std::result::Result<Destination, String> {
    let map = serde_yaml_ng::Mapping::from_iter([(kind.into(), value)]);
    serde_yaml_ng::with::singleton_map_recursive::deserialize(serde_yaml_ng::Value::Mapping(map))
        .map_err(|e| e.to_string())
}

impl TryFrom<RawDestination> for DestinationConfig {
    type Error = String;
    fn try_from(raw: RawDestination) -> std::result::Result<Self, String> {
        let connectors = [
            ("mllp", raw.mllp),
            ("file", raw.file),
            ("sftp", raw.sftp),
            ("http", raw.http),
            ("interface", raw.interface),
            ("ductus", raw.ductus),
        ];
        let mut connectors = connectors.into_iter().filter_map(|(kind, value)| value.map(|v| (kind, v)));
        let (Some((kind, value)), None) = (connectors.next(), connectors.next()) else {
            return Err(
                "a destination needs exactly one of `mllp`, `file`, `sftp`, `http`, `interface` or `ductus`".into()
            );
        };
        let connector = read_connector(kind, value)?;
        let fallback = match raw.fallback {
            None => None,
            Some(f) => {
                let connectors = [("mllp", f.mllp), ("file", f.file), ("sftp", f.sftp), ("http", f.http)];
                let mut connectors = connectors.into_iter().filter_map(|(kind, value)| value.map(|v| (kind, v)));
                let (Some((kind, value)), None) = (connectors.next(), connectors.next()) else {
                    return Err("`fallback` needs `after` and exactly one of `mllp`, `file`, `sftp` or `http`".into());
                };
                Some((f.after, read_connector(kind, value).map_err(|e| format!("fallback: {e}"))?))
            }
        };
        let mut destination = Self {
            connector,
            script: raw.script,
            transform: raw.transform,
            when: raw.when,
            output: raw.output,
            retry: raw.retry,
            rate_limit: raw.rate_limit,
            save_output: raw.save_output,
            application: raw.application,
            vendor: raw.vendor,
            owner: raw.owner,
            monitor: raw.monitor,
            custom: raw.custom,
            fallback: None,
            hold_after: raw.hold_after,
        };
        if let Some((after, connector)) = fallback {
            let alone = Self { connector, hold_after: None, ..destination.clone() };
            destination.fallback = Some(Box::new(Fallback { after, destination: alone }));
        }
        Ok(destination)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Destination {
    /// Send each message over MLLP to a receiver (a lab system, another interface engine) and
    /// wait for its ACK: AA is delivered, AE is tried again, AR follows `on_reject`. One
    /// connection, kept open between messages. Example: `mllp: { host: lab.hospital.org, port:
    /// 7001 }`.
    Mllp {
        /// The receiver's host name or address. With `tls`, its certificate must be for this
        /// name. Required. Example: `host: lab.hospital.org`.
        host: String,
        /// The receiver's port. Required. Example: `port: 7001`.
        port: u16,
        /// How long one send may take: connecting if needed, sending, and waiting for the ACK.
        /// Past it the connection is dropped and the message tried again later (it may have
        /// arrived: receivers that dedupe on MSH-10 take care of the repeat). Raise it for a
        /// receiver that is slow to answer; on Windows keep it above `2s`. Default: `10s`.
        /// Example: `timeout: 30s`.
        #[serde(default = "defaults::send_timeout", deserialize_with = "duration")]
        #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
        timeout: Duration,
        /// - `wait`: wait for the receiver's ACK before the next message; the message counts as
        ///   delivered only on AA.
        /// - `none`: send and carry on without reading an answer, for the rare receiver that
        ///   never sends ACKs. Nothing then tells the engine a message was refused or lost.
        ///
        /// Default: `wait`. Example: `ack: none`.
        #[serde(default)]
        ack: AckMode,
        /// What an AR (the receiver rejects the message) does: `quarantine` it for a person to
        /// look at, or `retry` it like an AE, for receivers that answer AR when they're busy or
        /// half-down. A message that keeps being refused holds up its lane while it's retried.
        /// AE is always tried again. Default: `quarantine`. Example: `on_reject: retry`.
        #[serde(default)]
        on_reject: OnReject,
        /// Send over TLS. `true` trusts the certificates this server trusts (the system's store);
        /// `{ ca, certificate }` also trusts the CA named by `ca`, and presents the client
        /// certificate named by `certificate`, both `certificates:` entries in resources.yaml.
        /// A receiver whose certificate isn't trusted or isn't for `host` is refused and tried
        /// again later, with the reason in the log and on the destination. Default: plain MLLP.
        /// Example: `tls: { ca: hie-ca, certificate: ductus-client }`.
        #[serde(default, deserialize_with = "crate::tls::connect_tls_opt")]
        #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::TlsSetting>"))]
        tls: Option<crate::tls::ConnectTls>,
    },
    /// Write each message as a file in a folder of this server (or a share it mounts), named by
    /// the message's id and the output format (`1234.hl7`). Files are written under a hidden
    /// temporary name and renamed when complete, so a reader never sees half a file. Example:
    /// `file: { dir: outbound }`.
    File {
        /// The folder to write to, made if missing (by the first message, and again by the next
        /// one if someone deletes it). Relative to the interface's folder unless
        /// written whole. Required. Example: `dir: /data/outbound/lab`.
        dir: PathBuf,
        /// OpenPGP: sign each file with our key (`sign:`) and encrypt it to the partner's
        /// (`encrypt:`), both `pgp:` entries in resources.yaml; the name gains `.pgp` (`.asc`
        /// with `armor: true`). A key that can't be used (expired, say) leaves the message
        /// waiting and retried, with why. Default: written as it is. Example: `pgp: { encrypt:
        /// payer, sign: ours }`.
        #[serde(default)]
        pgp: Option<crate::pgp::Send>,
        /// Flush each file, and the folder that names it, to the disk before its message counts
        /// as delivered, so a power cut right after can't leave a delivered message without its
        /// file (or with an empty one). It costs a few milliseconds a file (3.7-7.2 ms measured,
        /// 0.05-0.1 ms without), so one lane writes at most about 140-270 files a second. Turn it
        /// off only for a folder whose files can be lost in a crash of this machine: a scratch
        /// copy, a test's, one the receiver also gets another way. Default: `true`. Example:
        /// `flush: false`.
        #[serde(default = "defaults::yes")]
        flush: bool,
    },
    /// Write each message as a file on an SFTP server, named like the `file` destination's.
    /// Files are written under a temporary name and renamed when complete, so a reader on the
    /// server never sees half a file. Example: `sftp: { server: lab_server, dir: inbound }`.
    Sftp {
        /// The SFTP server: an `sftp:` entry in resources.yaml, which holds its address and
        /// login. Required. Example: `server: lab_server`.
        server: String,
        /// The folder on the server to write to, relative to the folder the login starts in
        /// unless written whole. Required. Example: `dir: inbound/adt`.
        dir: String,
        /// OpenPGP, as on the `file` destination: `sign:` with our key, `encrypt:` to the
        /// partner's, `armor:` for text. Default: written as it is. Example: `pgp: { encrypt:
        /// payer, sign: ours }`.
        #[serde(default)]
        pgp: Option<crate::pgp::Send>,
        /// Ask the server to flush each file to its disk before its message counts as delivered,
        /// where it can (OpenSSH's `fsync@openssh.com`; a server without it is trusted with its
        /// own disk). One more round trip a file. Turn it off only where a file lost in a crash
        /// of the server can be sent again another way. Default: `true`. Example: `flush: false`.
        #[serde(default = "defaults::yes")]
        flush: bool,
    },
    /// Send each message as an HTTP request (POST unless `method` says otherwise) to a `url`, or
    /// to a `path` under an API from resources.yaml (`api: billing`, which brings its URL,
    /// headers, timeout and TLS). A 2xx answer is delivered; 408, 429, 5xx and network errors are
    /// tried again; any other 4xx is quarantined (the receiver refused this message). Example:
    /// `http: { api: billing, path: /charges }`.
    Http {
        /// The address to send to, `https://` or `http://`. Give this or `api`, not both. A token
        /// in it, or in `headers`, belongs in a secret: `${secret:NAME}`. Example: `url:
        /// "https://lab.example.org/api/orders"`.
        #[serde(default)]
        url: Option<String>,
        /// An `apis:` entry in resources.yaml to send through: it brings the base URL, headers
        /// (an `Authorization` token) and timeout, so the same API is set up once for every
        /// interface and each environment. Give this or `url`. Example: `api: billing`.
        #[serde(default)]
        api: Option<String>,
        /// With `api`: the path under its URL (`/charges` under `https://billing/api/v2`).
        /// Default: the API's URL itself. Example: `path: /charges`.
        #[serde(default)]
        path: Option<String>,
        /// The HTTP method: `POST`, `PUT`, `PATCH`, or any other the receiver expects. Default:
        /// `POST`. Example: `method: PUT`.
        #[serde(default = "defaults::post")]
        method: String,
        /// Headers sent with every request, added to the API's (and replacing an API header of
        /// the same name). Put tokens in secrets. Default: none (the API's, with `api`).
        /// Example: `headers: { X-Facility: north }`.
        #[serde(default)]
        headers: std::collections::BTreeMap<String, String>,
        /// How long a request may take before it's given up and tried again later. Default: the
        /// API's `timeout`, else `10s`. Example: `timeout: 30s`.
        #[serde(default, deserialize_with = "duration_opt")]
        #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::Duration>"))]
        timeout: Option<Duration>,
        /// With an `https://` `url`: a CA to trust for this server besides the system's (a
        /// `certificates:` entry), when the receiver's certificate comes from a private CA.
        /// With `api`, the API's own `ca` applies instead. Example: `ca: lab-ca`.
        #[serde(default)]
        ca: Option<String>,
        /// With an `https://` `url`: the client certificate to present (a `certificates:` entry
        /// with its key), for receivers that ask for one (mutual TLS). With `api`, the API's own
        /// applies instead. Example: `certificate: ductus-client`.
        #[serde(default)]
        certificate: Option<String>,
    },
    /// Put each message into another interface's queue: name an interface that has `source:
    /// internal`. It's stored there in the same transaction that marks it sent here: no network
    /// hop, nothing lost or sent twice between the two. The other interface's `format` must be
    /// what this destination outputs, and routes can't form a loop (`ductus validate` checks
    /// both). Example: `interface: adt-to-billing`.
    Interface(String),
    /// Send to an interface on another Ductus engine over the Ductus link (docs/link-protocol.md):
    /// up to the receiver's window of messages in flight on one connection, each acknowledged
    /// once it's stored there, in order per ordering key. Where MLLP waits a round trip per
    /// message, this is for sites far apart. The receiving interface has `source: { link }`.
    /// Example: `ductus: { host: ductus-b.hospital.org, port: 7701, interface: adt-in, tls: {
    /// certificate: engine-a } }`.
    Ductus(DuctusDestination),
}

/// `ductus:`: another Ductus engine, over the link.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DuctusDestination {
    /// The receiving engine's host name or address; its certificate must be for this name.
    /// Required. Example: `host: ductus-b.hospital.org`.
    pub host: String,
    /// The receiving engine's link port (`link.listen` in its ductus.yaml). Required. Example:
    /// `port: 7701`.
    pub port: u16,
    /// The interface on the receiving engine (one with `source: { link }`). Required. Example:
    /// `interface: adt-in`.
    pub interface: String,
    /// The certificate this engine presents (`certificate`, a `certificates:` entry with its
    /// key: the receiver checks it against its `from:`), and the CA to trust for the receiver's
    /// (`ca`; default: the certificates this server trusts). A link is always TLS with a
    /// certificate on each side. Required, with `certificate`. Example: `tls: { ca: site-b-ca,
    /// certificate: engine-a }`.
    pub tls: crate::tls::ConnectTls,
    /// How long connecting (TCP and the TLS handshake) and the receiver's `welcome` may take
    /// before the connection is given up and tried again with the destination's back-off.
    /// Default: `10s`. Example: `timeout: 30s`.
    #[serde(default = "defaults::send_timeout", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub timeout: Duration,
    /// What this destination sends, said to the receiving engine when it connects (with the
    /// destination's format and the interface's ordering key, always): the receiver compares it
    /// with what its interface takes. Default: format and key only. Example: `contract: { types:
    /// [ADT^A01, ADT^A08], version: "2.5.1" }`.
    #[serde(default)]
    pub contract: LinkContract,
    /// Other receiving engines for these messages, tried in order when the one this
    /// destination sends to doesn't answer: the receiving site's standby (`ductus run
    /// --standby`), another member of its cluster, a disaster-recovery site. The link connects
    /// to `host` first, then to each standby until one takes the connection, and stays with that
    /// one until it fails: it doesn't go back to `host` while a standby answers.
    ///
    /// A message is stored once when the receivers share a database (a standby pair, a
    /// cluster): the receiver knows the link's ids. Receivers with databases of their own each
    /// store what they get, so a message whose acknowledgement was lost as one went down can be
    /// stored at both. The link is always TLS: each standby's certificate is for its own host
    /// name, from the destination's `tls.ca`. Default: none, the link waits for `host`. Example:
    /// `standby: [{ host: ductus-b2.hospital.org }]`.
    #[serde(default)]
    pub standby: Vec<LinkStandby>,
    /// Sign each message with `tls.certificate`'s key: what this engine received and what it
    /// sent, each as a SHA-256, and what the engines before it signed. The receiving engine can
    /// then prove where a message came from and who changed it, after any number of engines
    /// (`signed` on its `link` source checks it).
    ///
    /// The receiver keeps the signatures with the message. An engine before 1.4 takes the
    /// messages as always and ignores them. Default: `false`. Example: `sign: true`.
    #[serde(default)]
    pub sign: bool,
}

impl DuctusDestination {
    /// Where this destination connects, in the order it tries them: `host:port`, then each
    /// `standby`.
    pub fn receivers(&self) -> Vec<(&str, u16)> {
        std::iter::once((self.host.as_str(), self.port))
            .chain(self.standby.iter().map(|s| (s.host.as_str(), s.port.unwrap_or(self.port))))
            .collect()
    }
}

/// One of a link's `standby` receivers.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkStandby {
    /// The standby engine's host name or address; its certificate must be for this name (the CA
    /// is the destination's `tls.ca`). Required. Example: `host: ductus-b2.hospital.org`.
    pub host: String,
    /// Its link port. Default: the destination's `port`. Example: `port: 7701`.
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Durability {
    #[default]
    Strict,
    Relaxed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    #[default]
    Shared,
    Dedicated,
    Process,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AckMode {
    #[default]
    Wait,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OnReject {
    #[default]
    Quarantine,
    Retry,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Dedupe {
    /// The fields whose values, together, make a message the same as one seen before, as key
    /// paths in the interface's `format` (the same paths as `ordering.key`, filters included): HL7
    /// `MSH-10`, JSON `order.id`, XML `Order/@id`, a CSV column or a fixed-length field's name, or
    /// `{ regex: '…' }` over the message's text, or a function `{ script: keys.ts, function: trace }`
    /// (as for `ordering.key`). Choose fields a resend repeats and a new message
    /// never does: the sender's control ID, or an order number with its status. A message whose
    /// keys all read empty isn't checked. Default: `[MSH-10]` (HL7's message control ID). Example:
    /// `keys: [ORC-2, ORC-5]`.
    #[serde(default = "defaults::dedupe_keys")]
    pub keys: Vec<KeyPart>,
    /// How long a message's keys are remembered: a repeat within this long is a duplicate,
    /// after it a new message. Cover the longest a sender may take to resend (after a
    /// restart, a weekend). Default: `24h`. Example: `window: 7d`.
    #[serde(default = "defaults::dedupe_window", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub window: Duration,
}

/// Who may call an HTTP source (`source.http.auth`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct HttpAuth {
    /// Callers by name, each with its key (from a secret). A caller sends its key in `X-API-Key`
    /// (or `Authorization: ApiKey <key>`); the name is who it is to the code and the metrics. For
    /// a rotation, give the partner a second name with the new key, then remove the old one.
    /// Default: none. Example: `keys: { clinic-a: "${secret:CLINIC_A_KEY}", clinic-b:
    /// "${secret:CLINIC_B_KEY}" }`.
    #[serde(default)]
    pub keys: std::collections::BTreeMap<String, String>,
    /// Bearer tokens (JWT) from an identity provider, checked against its published keys.
    /// Default: none. Example: `jwt: { jwks: "https://idp.example.org/.well-known/jwks.json",
    /// issuer: "https://idp.example.org", audience: ductus-orders }`.
    #[serde(default)]
    pub jwt: Option<JwtAuth>,
}

/// Bearer tokens an HTTP source takes (`source.http.auth.jwt`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct JwtAuth {
    /// Where the identity provider publishes its keys (a JWK Set). Read at the start, then
    /// hourly, and again (at most once a minute) when a token names a key it doesn't list.
    /// Required. Example: `jwks: "https://login.example.org/.well-known/jwks.json"`.
    pub jwks: String,
    /// The `iss` every token must have: the provider's identifier. Required. Example: `issuer:
    /// "https://login.example.org"`.
    pub issuer: String,
    /// The `aud` every token must have (or list): this API's identifier at the provider.
    /// Required. Example: `audience: ductus-orders`.
    pub audience: String,
    /// The claim that names the caller, for the code and the metrics. Default: `sub`. Example:
    /// `caller_claim: client_id`.
    #[serde(default = "defaults::sub")]
    pub caller_claim: String,
}

/// A per-caller request limit (`source.http.limit`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CallerLimit {
    /// Requests a minute each caller may make, at least 1. Required. Example: `per_minute: 600`
    /// (10 a second).
    pub per_minute: u32,
    /// How many may come at once after a quiet spell. Default: a second's worth (`per_minute` /
    /// 60, at least 1). Example: `burst: 50`.
    #[serde(default)]
    pub burst: Option<u32>,
}

impl CallerLimit {
    /// Its burst: as written, or a second's worth.
    pub fn burst(&self) -> u32 {
        self.burst.unwrap_or(self.per_minute.div_ceil(60)).max(1)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    /// How many messages a minute the destination may be sent, at least 1: what the receiver
    /// (or its vendor's quota) allows. Required. Example: `per_minute: 600` (10 a second).
    pub per_minute: u32,
    /// - `average`: messages go at `per_minute` on average, and up to `burst` may go at once
    ///   after a quiet spell (a token bucket).
    /// - `hard`: never more than `per_minute` in any one calendar minute, for quotas counted
    ///   that way.
    ///
    /// Default: `average`. Example: `mode: hard`.
    #[serde(default)]
    pub mode: RateMode,
    /// With `mode: average`: how many may go at once after a quiet spell. Lower it for a
    /// receiver that can't take a burst at all. Default: `per_minute`. Example: `burst: 20`.
    pub burst: Option<u32>,
    /// What happens to messages over the limit: `wait` (they're held, in order, until they're
    /// allowed) or `drop` (they're filtered, with the reason, and never sent). Drop only what is
    /// worthless late, such as frequent status updates where the next one replaces the last.
    /// Default: `wait`. Example: `over_limit: drop`.
    #[serde(default)]
    pub over_limit: OverLimit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum RateMode {
    #[default]
    Average,
    Hard,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum OverLimit {
    #[default]
    Wait,
    Drop,
}

fn check_rate_limit(r: &RateLimit) -> Result<()> {
    if r.per_minute == 0 {
        bail!("rate_limit.per_minute must be at least 1");
    }
    if r.burst == Some(0) {
        bail!("rate_limit.burst must be at least 1");
    }
    Ok(())
}

/// Parse durations like "500ms", "90s", "15m", "24h", "7d". (`audit.keep` also takes years.)
pub fn parse_duration(text: &str) -> Result<Duration> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let n: u64 = number.parse().with_context(|| format!("invalid duration `{text}`"))?;
    let seconds = match unit.trim() {
        "ms" => return Ok(Duration::from_millis(n)),
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86_400,
        _ => bail!("invalid duration `{text}` (use e.g. 90s, 15m, 24h, 7d)"),
    };
    Ok(Duration::from_secs(seconds))
}

pub(crate) fn duration<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Duration, D::Error> {
    let text = String::deserialize(d)?;
    parse_duration(&text).map_err(serde::de::Error::custom)
}

pub(crate) fn duration_opt<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Duration>, D::Error> {
    duration(d).map(Some)
}

/// Messages with the same key value are delivered in the order received.
/// With no key, the whole interface is one ordered lane.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Ordering {
    /// The field whose value decides which messages stay in order with each other, as a key path
    /// in the interface's `format`: usually the patient (`PID-3.1`, the MRN), or an order or
    /// account. Messages with the same value are delivered in arrival order; different values
    /// can overtake each other, so one patient's failing message doesn't hold up everyone.
    ///
    /// Paths read real feeds' values without code:
    ///
    /// - HL7: a repetition `PID-3[2].1`; the repetition whose component says what it is
    ///   `PID-3[.5=MR].1`, with alternatives tried in order `PID-3[.5=MR|.4=HOSP].1`; a
    ///   subcomponent `PID-3.4.1`.
    /// - JSON: an array's item by a field `identifier[system=urn:oid:1.2.3].value`.
    /// - XML: an element by an attribute or a child's text `id[@root=2.16.840.1]/@extension`;
    ///   names match by their local name, whatever the prefix (the format's `names`).
    /// - Any format: `{ regex: 'MRN=(\d+)' }` over the message's text (the first group).
    /// - What no path says: a function of the interface's own, `{ script: key.ts }` (the function
    ///   `key` it exports; `{ script: key.ts, function: mrn }` for another). It gets the decoded
    ///   message and returns the key, synchronously: it runs while the sender waits for its ACK. One
    ///   that throws, or runs past 50 ms, gets its message stored quarantined with why.
    ///
    /// Several values together are a list: `key: [MSH-4, PID-3.1]` (one patient of one facility);
    /// it reads empty when any of them does. The code reads the same paths (`msg.get`, `getPath`).
    ///
    /// Choose the narrowest value correctness allows: by patient for ADT, by order for results.
    /// A message whose key is empty goes to the lane of the empty value. Without a key, the
    /// whole interface is delivered in one strict order, one message at a time per destination.
    /// Changing it (or adding or removing it) with messages waiting is safe: they're sent first,
    /// before any new message. Default: none. Example: `key: PID-3[.5=MR].1`.
    #[cfg_attr(test, schemars(with = "Option<Key>"))]
    pub key: Option<Key>,
    /// How many lanes messages are spread over by their `key`. Messages with the same key value
    /// always go to the same lane, and each lane is delivered strictly in arrival order, so more
    /// lanes let more patients' messages move at once while each patient's stay in order.
    /// Without a `key` this is ignored: the whole interface is one lane.
    ///
    /// The lanes are divided among the workers (one per destination in the shared pool;
    /// `workers` with `isolation: dedicated`), and a worker with no lane has nothing to do. The
    /// default suits up to 64 workers; to give N workers 64 lanes each, use `64 * N`.
    ///
    /// Change it whenever you need to, up or down, with messages waiting or not, by a restart or a
    /// handover: new messages go to the new lanes at once, the messages waiting in the old lanes
    /// are sent first, and a key's new messages wait behind its older ones, so nothing is held at
    /// the sender, sent twice or reordered. Changing `key` works the same way. Default: `64`.
    /// Example: `ordering: { key: PID-3.1, partitions: 128 }`.
    #[serde(default = "defaults::partitions")]
    pub partitions: u32,
}

impl Default for Ordering {
    fn default() -> Self {
        Self { key: None, partitions: defaults::partitions() }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Retry {
    /// Give up after this many failed delivery attempts and quarantine the message ("gave up
    /// after N attempts: …"). While a message is being retried it holds up its lane, so set this
    /// where a person looking at it beats waiting for the receiver (a receiver that refuses
    /// some messages for good with errors that look temporary). Leave it unset where every
    /// message must get there once the receiver is back. The code's own temporary errors (a
    /// database down) are always retried. Default: no limit. Example: `max_attempts: 10`.
    pub max_attempts: Option<u32>,
    /// The first wait after a failure; each later one doubles, up to `max_backoff`. Default:
    /// `1s`. Example: `initial_backoff: 5s`.
    #[serde(default = "defaults::initial_backoff", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub initial_backoff: Duration,
    /// The longest wait between tries: how soon after a receiver comes back the waiting
    /// messages start moving, at worst. Default: `1m`. Example: `max_backoff: 5m`.
    #[serde(default = "defaults::max_backoff", deserialize_with = "duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub max_backoff: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self { max_attempts: None, initial_backoff: defaults::initial_backoff(), max_backoff: defaults::max_backoff() }
    }
}

mod defaults {
    pub fn yes() -> bool {
        true
    }
    pub fn workers() -> u32 {
        4
    }
    pub fn post() -> String {
        "POST".into()
    }
    pub fn sub() -> String {
        "sub".into()
    }
    pub fn host() -> String {
        "0.0.0.0".into()
    }
    pub fn max_message_mb() -> usize {
        super::DEFAULT_MAX_MESSAGE_MB
    }
    pub fn send_timeout() -> std::time::Duration {
        std::time::Duration::from_secs(10)
    }
    pub fn partitions() -> u32 {
        64
    }
    pub fn initial_backoff() -> std::time::Duration {
        std::time::Duration::from_secs(1)
    }
    pub fn max_backoff() -> std::time::Duration {
        std::time::Duration::from_secs(60)
    }
    pub fn fallback_after() -> std::time::Duration {
        std::time::Duration::from_secs(300)
    }
    pub fn dedupe_keys() -> Vec<super::KeyPart> {
        vec!["MSH-10".into()]
    }
    pub fn dedupe_window() -> std::time::Duration {
        std::time::Duration::from_secs(24 * 3600)
    }
    pub fn pattern() -> String {
        "*".into()
    }
    pub fn poll() -> std::time::Duration {
        std::time::Duration::from_secs(10)
    }
    pub fn timeout() -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }
}

impl InterfaceConfig {
    /// Load `<dir>/interface.yaml` with no environment (any `${...}` reference is an error).
    pub fn load(dir: &Path) -> Result<Self> {
        Self::load_in(dir, &crate::Environment::default())
    }

    /// Load `<dir>/interface.yaml` with the environment's variables and secrets substituted.
    pub fn load_in(dir: &Path, env: &crate::Environment) -> Result<Self> {
        let file = dir.join("interface.yaml");
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let mut value = crate::yaml::parse(&text).with_context(|| format!("parsing {}", file.display()))?;
        crate::yaml::substitute(env, &mut value).with_context(|| format!("in {}", file.display()))?;
        let mut config: Self = crate::yaml::from_value(value).with_context(|| format!("in {}", file.display()))?;
        config.dir = dir.to_path_buf();
        config.validate().with_context(|| format!("validating {}", file.display()))?;
        Ok(config)
    }

    /// The rules settings must keep together. Each refusal names its key (`yaml::Located`), so
    /// `validate --json` can point at it.
    fn validate(&self) -> Result<()> {
        use crate::yaml::at;
        // `bail!` about the setting at a key.
        macro_rules! refuse {
            ($key:expr, $($arg:tt)*) => {
                return Err(crate::yaml::Located::rule(&$key, format!($($arg)*)).into())
            };
        }
        match (self.isolation, self.workers) {
            (Isolation::Shared, Some(_)) => {
                refuse!(
                    ["workers"],
                    "workers only applies with `isolation: dedicated` or `process` (shared interfaces use the engine's pool)"
                )
            }
            (_, Some(0)) => refuse!(["workers"], "workers must be at least 1"),
            _ => {}
        }
        if let Some(pool) = &self.pool
            && !is_pool_name(pool)
        {
            refuse!(["pool"], "`pool: {pool}`: {POOL_NAME}");
        }
        if self.isolation == Isolation::Process && self.responds() {
            refuse!(
                ["isolation"],
                "`isolation: process` isn't for respond mode: its answer waits on the code, so a process that ended \
                 would fail every caller in flight. Use `dedicated`"
            );
        }
        if !self.dedicated_pools.is_empty() && self.isolation != Isolation::Dedicated {
            refuse!(
                ["dedicated_pools"],
                "dedicated_pools needs `isolation: dedicated` (interfaces in the shared pool use the shared \
                 connection pools; set max_connections in resources.yaml)"
            );
        }
        if let Some((name, _)) = self.dedicated_pools.iter().find(|(_, n)| **n == 0) {
            refuse!(["dedicated_pools", name], "dedicated_pools.{name} must be at least 1 connection");
        }
        if self.ordering.partitions == 0 {
            refuse!(["ordering", "partitions"], "ordering.partitions must be at least 1");
        }
        if !(Duration::from_millis(10)..=Duration::from_secs(600)).contains(&self.timeout) {
            refuse!(
                ["timeout"],
                "timeout must be between 10ms and 10m (other interfaces on the thread wait while code runs)"
            );
        }
        if let Some(script) = self.script_path()
            && !script.is_file()
        {
            refuse!(["script"], "script not found: {}", script.display());
        }
        if let Some(d) = &self.dedupe
            && d.keys.is_empty()
        {
            refuse!(["dedupe", "keys"], "dedupe.keys must list at least one key path");
        }
        // Each part at its own place: `ordering.key` (or its n-th part), `dedupe.keys`' n-th.
        let ordering = self.ordering.key.iter().flat_map(|k| {
            let several = k.0.len() > 1;
            k.0.iter().enumerate().map(move |(i, p)| (["ordering", "key"], several.then_some(i), p))
        });
        let dedupe =
            self.dedupe.iter().flat_map(|d| d.keys.iter().enumerate().map(|(i, p)| (["dedupe", "keys"], Some(i), p)));
        for (setting, index, part) in ordering.chain(dedupe) {
            let index = index.map(|i| i.to_string());
            let place: Vec<&str> = setting.into_iter().chain(index.as_deref()).collect();
            let checked = crate::keys::compile(&self.format, part).map(drop);
            at(&place, checked.with_context(|| format!("key `{part}` (format {})", self.format.name())))?;
            if let KeyPart::Script(k) = part {
                let path = self.dir.join(&k.script);
                if !path.is_file() {
                    let place: Vec<&str> = place.iter().copied().chain(["script"]).collect();
                    refuse!(place, "key `{part}`: script not found: {}", path.display());
                }
            }
        }
        if matches!(self.source, Source::Mllp { .. }) && self.format != Format::Hl7 {
            refuse!(
                ["format"],
                "an MLLP source carries HL7: `format: {}` needs another source type",
                self.format.name()
            );
        }
        if let Some(bytes) = self.source.max_message()
            && !(1..=MAX_MESSAGE_MB).contains(&(bytes >> 20))
        {
            refuse!(
                ["source", self.source.kind(), "max_message_mb"],
                "`max_message_mb` is {}: it must be 1 to {MAX_MESSAGE_MB} (MB), so a Ductus link can carry any message taken",
                bytes >> 20
            );
        }
        if let Some(old) = &self.removed_destination {
            refuse!(["destination"], "{}", removed_destination(self, old));
        }
        let has_destination = !self.destinations.is_empty();
        match (self.responds(), has_destination) {
            (true, true) => {
                refuse!(
                    ["destinations"],
                    "an HTTP source in `respond` mode answers with the transform's result; remove `destinations`"
                )
            }
            (true, false) if self.script.is_none() => {
                refuse!(["source"], "an HTTP source in `respond` mode needs a `script`")
            }
            (true, false) if self.retention.is_some() => {
                refuse!(["retention"], "an HTTP source in `respond` mode stores no messages; remove `retention`")
            }
            (true, false) if self.quarantined.is_some() => {
                refuse!(["quarantined"], "an HTTP source in `respond` mode stores no messages; remove `quarantined`")
            }
            (true, false) if self.archive.enabled() => {
                refuse!(
                    ["archive"],
                    "an HTTP source in `respond` mode stores no messages, so there's nothing to archive; remove `archive`"
                )
            }
            (false, false) => refuse!(
                [],
                "`destinations` is required: where messages go, each by a name (`destinations: {{ lab: {{ mllp: {{ host: lab.example.org, port: 7001 }} }} }}`)"
            ),
            _ => {}
        }
        if let Some(policy) = self.archive.policy() {
            // Its own windows, what it doesn't say counted as forever (with ductus.yaml's filled in,
            // an index shorter than its payloads is raised to them, and said, at the start).
            let own = crate::archive::Windows::resolve(Some(policy), &crate::archive::ArchivePolicy::default());
            if let Some(problem) = own.problems().into_iter().next() {
                refuse!(["archive"], "{problem}");
            }
            if let Some(cold) = &policy.cold
                && let Some(problem) = cold.problems(&own).into_iter().next()
            {
                refuse!(["archive", "cold"], "{problem}");
            }
        }
        for (name, d) in self.destinations() {
            let what = || format!("destination `{name}`");
            let here = self.destination_key(name);
            let key = |more: &[&'static str]| [here.as_slice(), more].concat();
            let valid_name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';
            if name.is_empty() || name.len() > 64 || !name.chars().all(valid_name) {
                refuse!(key(&[]), "{}: names use lower-case letters, digits, `_` and `-` (at most 64)", what());
            }
            if let Some(function) = &d.transform {
                let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
                if function.is_empty() || function.starts_with(|c: char| c.is_ascii_digit()) {
                    refuse!(key(&["transform"]), "{}: `transform` must name an exported function", what());
                }
                if !function.chars().all(identifier) {
                    refuse!(key(&["transform"]), "{}: `transform: {function}` isn't a function name", what());
                }
                if self.script.is_none() && d.script.is_none() {
                    refuse!(
                        key(&["transform"]),
                        "{}: `transform: {function}` needs a `script` that exports it (on the destination, or the interface's)",
                        what()
                    );
                }
            }
            if let Some(script) = &d.script {
                let path = self.dir.join(script);
                if script.as_os_str().is_empty() || !path.is_file() {
                    refuse!(key(&["script"]), "{}: script not found: {}", what(), path.display());
                }
            }
            if let Destination::Ductus(link) = &d.connector {
                if link.tls.certificate.is_none() {
                    refuse!(
                        key(&["ductus", "tls", "certificate"]),
                        "{}: a link presents this engine's certificate: `tls: {{ certificate: <a certificates: entry with its key> }}`",
                        what()
                    );
                }
                let mut seen = std::collections::HashSet::new();
                for (host, port) in link.receivers().into_iter().skip(1) {
                    if host.trim().is_empty() {
                        refuse!(key(&["ductus", "standby"]), "{}: a standby needs a `host`", what());
                    }
                    if !seen.insert((host.to_ascii_lowercase(), port))
                        || (host.eq_ignore_ascii_case(&link.host) && port == link.port)
                    {
                        refuse!(
                            key(&["ductus", "standby"]),
                            "{}: `{host}:{port}` is named twice: each standby is another receiving engine",
                            what()
                        );
                    }
                }
                if link.interface.trim().is_empty() || link.host.trim().is_empty() {
                    refuse!(
                        key(&["ductus"]),
                        "{}: a link needs `host` and `interface` (on the receiving engine)",
                        what()
                    );
                }
                if link.contract.on_mismatch != OnMismatch::Warn {
                    refuse!(
                        key(&["ductus", "contract", "on_mismatch"]),
                        "{}: `on_mismatch` is the receiving interface's to decide: set it on its `source: {{ link }}`",
                        what()
                    );
                }
                if let Some(problem) = link.contract.problem() {
                    refuse!(key(&["ductus", "contract"]), "{}: contract: {problem}", what());
                }
            }
            // The checks of a connector's own settings, for its fallback's too.
            let fallback = d.fallback.as_ref().map(|f| (&f.destination.connector, true));
            for (connector, of_fallback) in std::iter::once((&d.connector, false)).chain(fallback) {
                let what = || match of_fallback {
                    false => format!("destination `{name}`"),
                    true => format!("destination `{name}`: fallback"),
                };
                let under: &[&'static str] = if of_fallback { &["fallback"] } else { &[] };
                let key = |more: &[&'static str]| [here.as_slice(), under, more].concat();
                if let Destination::Sftp { server, .. } = connector
                    && server.trim().is_empty()
                {
                    refuse!(key(&["sftp"]), "{}: SFTP needs `server` (a name under `sftp:` in resources.yaml)", what());
                }
                if let Destination::Http { url, api, path, ca, certificate, .. } = connector {
                    let tls = ca.is_some() || certificate.is_some();
                    if tls && api.is_some() {
                        refuse!(
                            key(&["http"]),
                            "{}: `ca` and `certificate` go on the API in resources.yaml (it brings them)",
                            what()
                        );
                    }
                    if tls && url.as_deref().is_some_and(|u| !u.trim().to_ascii_lowercase().starts_with("https://")) {
                        refuse!(key(&["http", "url"]), "{}: `ca` and `certificate` are for an https:// `url`", what());
                    }
                    match (url, api) {
                        (Some(_), Some(_)) | (None, None) => {
                            refuse!(
                                key(&["http"]),
                                "{}: HTTP needs either `url` or `api` (a name under `apis:` in resources.yaml)",
                                what()
                            )
                        }
                        (Some(_), None) if path.is_some() => {
                            refuse!(
                                key(&["http", "path"]),
                                "{}: `path` goes with `api`; put it in the `url` instead",
                                what()
                            )
                        }
                        (Some(u), None) if crate::resources::Endpoint::from_url(u).is_none() => {
                            refuse!(key(&["http", "url"]), "{}: `url` must be an http(s) URL, not `{u}`", what())
                        }
                        _ => {}
                    }
                }
            }
            if let Some(target) = d.route() {
                if target.trim().is_empty() {
                    refuse!(key(&["interface"]), "{}: `interface` needs the name of the interface to route to", what());
                }
                if target == self.name {
                    refuse!(
                        key(&["interface"]),
                        "{}: an interface can't route to itself (messages would go round forever)",
                        what()
                    );
                }
            }
            if let Some(r) = &d.rate_limit {
                at(&key(&["rate_limit"]), check_rate_limit(r).with_context(what))?;
            }
            let sends = !matches!(d.connector, Destination::Interface(_));
            if d.fallback.is_some() && (!sends || matches!(d.connector, Destination::Ductus(_))) {
                refuse!(
                    key(&["fallback"]),
                    "{}: `fallback` is for destinations that send to a receiver (mllp, file, sftp, http): a route stores in this database, and a link names other receiving engines in `ductus: {{ standby: [...] }}`",
                    what()
                );
            }
            if let Some(hold) = d.hold_after {
                if !sends {
                    refuse!(
                        key(&["hold_after"]),
                        "{}: `hold_after` is for destinations that send to a receiver: a route stores in this database",
                        what()
                    );
                }
                if hold < Duration::from_secs(60) {
                    refuse!(
                        key(&["hold_after"]),
                        "{}: `hold_after` is at least `1m` (a shorter one holds the destination over a receiver's restart)",
                        what()
                    );
                }
                if let Some(f) = d.fallback.as_ref().filter(|f| hold <= f.after) {
                    refuse!(
                        key(&["hold_after"]),
                        "{}: `hold_after` ({}) must be longer than `fallback.after` ({}), or the destination is held before its fallback is tried",
                        what(),
                        crate::monitor::human(hold),
                        crate::monitor::human(f.after)
                    );
                }
            }
            if let Some(when) = &d.when {
                // The paths read the message as it was received: the interface's own format.
                at(&key(&["when"]), when.compile(&self.format).map(drop).with_context(|| format!("{}: when", what())))?;
            }
        }
        for host in &self.about.from.hosts {
            at(&["about", "from", "hosts"], crate::about::Network::parse(host).context("about.from.hosts"))?;
        }
        if let Some(allow) = self.source.allow() {
            at(&["source"], allow.rules().context("source: allow"))?;
        }
        if let Source::Http { path, method, auth, limit, schema, .. } = &self.source {
            if !path.starts_with('/') {
                refuse!(["source", "http", "path"], "HTTP path must start with /");
            }
            if let Some(a) = auth {
                if a.keys.is_empty() && a.jwt.is_none() {
                    refuse!(["source", "http", "auth"], "`auth` needs `keys`, `jwt` or both");
                }
                if let Some((name, _)) = a.keys.iter().find(|(_, k)| k.trim().len() < 16) {
                    refuse!(
                        ["source", "http", "auth", "keys", name],
                        "the key of caller `{name}` is shorter than 16 characters: make a long random one (`ductus secret init` prints one)"
                    );
                }
                if let Some(j) = &a.jwt
                    && !matches!(url::Url::parse(&j.jwks), Ok(u) if u.scheme() == "https" || u.host_str().is_some_and(|h| h == "localhost" || h == "127.0.0.1"))
                {
                    refuse!(
                        ["source", "http", "auth", "jwt", "jwks"],
                        "`jwks` must be an https:// URL (http:// only on this machine)"
                    );
                }
            }
            if limit.as_ref().is_some_and(|l| l.per_minute == 0) {
                refuse!(["source", "http", "limit", "per_minute"], "`limit.per_minute` must be at least 1");
            }
            if schema.is_some() && !matches!(self.format, Format::Json) {
                refuse!(["source", "http", "schema"], "`schema` checks JSON bodies: it needs `format: json`");
            }
            if !matches!(method.to_ascii_uppercase().as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
                refuse!(["source", "http", "method"], "HTTP method must be GET, POST, PUT, PATCH or DELETE");
            }
        }
        if self.responds() && (self.ordering.key.is_some() || self.dedupe.is_some() || self.rate_limit.is_some()) {
            refuse!(["source"], "ordering, dedupe and rate_limit apply to queued messages, not `respond` mode");
        }
        if self.responds() && !self.monitor.is_empty() {
            refuse!(["monitor"], "`monitor` watches queued messages; an HTTP source in `respond` mode has none");
        }
        at(&["monitor"], self.monitor.validate())?;
        match &self.source {
            Source::File(f) | Source::Sftp(f) => {
                let sftp = matches!(self.source, Source::Sftp(_));
                let kind = if sftp { "sftp" } else { "file" };
                match (&f.server, sftp) {
                    (None, true) => refuse!(
                        ["source", kind],
                        "an SFTP source needs `server` (a name under `sftp:` in resources.yaml)"
                    ),
                    (Some(_), false) => {
                        refuse!(
                            ["source", kind, "server"],
                            "`server` is for SFTP sources; use `source: {{ sftp: ... }}`"
                        )
                    }
                    _ => {}
                }
                if f.pattern.trim().is_empty() {
                    refuse!(["source", kind, "pattern"], "pattern can't be empty (use * for every file)");
                }
                if f.poll < Duration::from_millis(100) {
                    refuse!(["source", kind, "poll"], "poll must be at least 100ms");
                }
                if f.marker.as_deref().is_some_and(|m| m.trim().is_empty()) {
                    refuse!(["source", kind, "marker"], "marker can't be empty (e.g. `.done`)");
                }
                if f.split == Split::Records && matches!(self.format, Format::Xml(_)) {
                    refuse!(
                        ["source", kind, "split"],
                        "`split: records` doesn't apply to XML; each XML file is one message"
                    );
                }
            }
            Source::Schedule(s) => {
                at(&["source", "schedule"], crate::schedule::Timing::new(s, crate::zone::Zone::Server))?;
                if let Some((name, _)) =
                    self.destinations.iter().find(|(_, d)| self.script.is_none() && d.script.is_none())
                {
                    refuse!(
                        ["destinations", name],
                        "a schedule source's code produces the messages: destination `{name}` needs a `script` (its own, or the interface's)"
                    );
                }
                if self.ordering.key.is_some() || self.dedupe.is_some() {
                    refuse!(
                        ["source"],
                        "ordering and dedupe don't apply to a schedule source (runs are one at a time)"
                    );
                }
            }
            Source::Link(l) => {
                if l.from.is_empty() {
                    refuse!(
                        ["source", "link", "from"],
                        "a link source needs `from`: the sending engines' certificates it takes messages from (`[\"CN=ductus-a.hospital.org\"]`)"
                    );
                }
                for pattern in &l.from {
                    at(&["source", "link", "from"], crate::tls::SubjectPattern::parse(pattern).map(|_| ()))?;
                }
                if let Some(problem) = l.contract.problem() {
                    refuse!(["source", "link", "contract"], "contract: {problem}");
                }
                for pattern in l.signed.iter().flat_map(|s| &s.origins) {
                    at(
                        &["source", "link", "signed", "origins"],
                        crate::tls::SubjectPattern::parse(pattern).map(|_| ()),
                    )?;
                }
            }
            Source::Mllp { .. } | Source::Http { .. } | Source::Internal => {}
        }
        if let Some(r) = &self.rate_limit {
            at(&["rate_limit"], check_rate_limit(r))?;
        }
        Ok(())
    }

    /// Where a destination is written in interface.yaml: `destinations.<name>`.
    pub fn destination_key<'a>(&self, name: &'a str) -> Vec<&'a str> {
        vec!["destinations", name]
    }

    /// Every destination with its name, by name.
    pub fn destinations(&self) -> impl Iterator<Item = (&str, &DestinationConfig)> {
        self.destinations.iter().map(|(name, d)| (name.as_str(), d))
    }

    /// Every connection its destinations make, by name: each destination, then its `fallback`
    /// (named "lab (fallback)", at `destinations.lab.fallback`). For what's checked or listed
    /// per connection: certificates, keys, ports, resources, connection checks.
    pub fn connections(&self) -> impl Iterator<Item = Connection<'_>> {
        self.destinations().flat_map(|(name, d)| {
            let fallback = d.fallback.as_ref().map(|f| Connection {
                destination_name: name,
                destination: &f.destination,
                fallback: true,
            });
            std::iter::once(Connection { destination_name: name, destination: d, fallback: false }).chain(fallback)
        })
    }

    /// "`adt` destination `lab`", for messages.
    pub fn label_destination(&self, name: &str) -> String {
        format!("`{}` destination `{name}`", self.name)
    }

    /// Each destination's `when:`, compiled for the interface's format, in `destinations()`'s
    /// order (None: no `when`); empty in respond mode, which has no destinations. `validate`
    /// compiled them already, so none fails here.
    pub fn whens(&self) -> Vec<Option<crate::when::Compiled>> {
        if self.responds() {
            return Vec::new();
        }
        self.destinations().map(|(_, d)| d.when.as_ref().and_then(|w| w.compile(&self.format).ok())).collect()
    }

    /// The functions the engine calls, each in its module and with its formats (see
    /// `format_spec`): one per destination (None for one without code: it gets messages as they
    /// came), or `transform` for respond mode. Same order as `destinations()`.
    pub fn functions(&self) -> Vec<Option<Function>> {
        if self.responds() {
            let module = self.script_path();
            return vec![module.map(|module| Function {
                module,
                name: "transform".into(),
                formats: self.format_spec(),
            })];
        }
        self.destinations()
            .map(|(_, d)| {
                let module = d.script.as_ref().map(|s| self.dir.join(s)).or_else(|| self.script_path())?;
                Some(Function {
                    module,
                    name: d.function().to_string(),
                    formats: self.format_spec_with(Some(self.output_for(d))),
                })
            })
            .collect()
    }

    /// The key functions its `ordering.key` and `dedupe.keys` name (`{ script: key.ts }`), each
    /// once, in the order written (ordering's first), with the interface's input format: what
    /// the engine's key thread loads. Empty for most interfaces.
    pub fn key_functions(&self) -> Vec<Function> {
        let formats = self.format_spec();
        self.key_scripts()
            .into_iter()
            .map(|k| Function { module: self.dir.join(&k.script), name: k.function.clone(), formats: formats.clone() })
            .collect()
    }

    /// `key_functions` as written in interface.yaml, in the same order.
    pub fn key_scripts(&self) -> Vec<&crate::keys::KeyFunction> {
        let ordering = self.ordering.key.iter().flat_map(|k| &k.0);
        let dedupe = self.dedupe.iter().flat_map(|d| &d.keys);
        let mut out: Vec<&crate::keys::KeyFunction> = Vec::new();
        for part in ordering.chain(dedupe) {
            if let KeyPart::Script(k) = part
                && !out.contains(&k)
            {
                out.push(k);
            }
        }
        out
    }

    /// Every file of its own the interface's code starts from (its `script` first, then each
    /// destination's, by name, then its key functions'), once each; empty when it has no code.
    pub fn modules(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for f in self.functions().into_iter().flatten().chain(self.key_functions()) {
            if !out.contains(&f.module) {
                out.push(f.module);
            }
        }
        // The interface's script first even when no destination runs it (validate still loads it).
        if let Some(s) = self.script_path() {
            out.retain(|m| *m != s);
            out.insert(0, s);
        }
        out
    }

    /// Whether any of its destinations (or its answer) runs code.
    pub fn has_code(&self) -> bool {
        !self.modules().is_empty()
    }

    /// A destination's retry settings: its own, or the interface's.
    pub fn retry_for<'a>(&'a self, destination: &'a DestinationConfig) -> &'a Retry {
        destination.retry.as_ref().unwrap_or(&self.retry)
    }

    /// A destination's rate limit: its own, or the interface's (each destination has its own
    /// allowance either way).
    pub fn rate_limit_for<'a>(&'a self, destination: &'a DestinationConfig) -> Option<&'a RateLimit> {
        destination.rate_limit.as_ref().or(self.rate_limit.as_ref())
    }

    /// When a destination's queue counts as behind: its own limit, or the interface's.
    pub fn behind_for(&self, destination: &DestinationConfig) -> Option<crate::monitor::Behind> {
        destination.monitor.behind.or(self.monitor.behind)
    }

    /// The format a destination's results are serialized in.
    pub fn output_for<'a>(&'a self, destination: &'a DestinationConfig) -> &'a Format {
        destination.output.as_ref().or(self.output.as_ref()).unwrap_or(&self.format)
    }

    /// Input and output formats as JSON, for the SDK: `{"input": {...}, "output": {...}}`,
    /// plus `"http": true` when `transform` receives HTTP requests.
    ///
    /// Two sources change what `transform` receives: a schedule passes its run details (JSON;
    /// `format` is then what the transform produces), and a CSV or fixed-length file split into
    /// records passes one record (`"record": true`) rather than a list of one.
    pub fn format_spec(&self) -> String {
        self.format_spec_with(self.output.as_ref())
    }

    /// `format_spec` with another output format (a destination's own).
    fn format_spec_with(&self, output: Option<&Format>) -> String {
        let output = output.unwrap_or(&self.format);
        let mut input = serde_json::to_value(&self.format).expect("formats serialize");
        match &self.source {
            Source::Schedule(_) => input = serde_json::json!({ "kind": "json" }),
            Source::File(f) | Source::Sftp(f) if f.split == Split::Records => {
                if matches!(self.format, Format::Csv(_) | Format::Fixed(_)) {
                    input["record"] = true.into();
                }
            }
            _ => {}
        }
        serde_json::json!({ "input": input, "output": output, "http": self.responds() }).to_string()
    }

    /// The resources.yaml entries this config refers to, each with where (`source`,
    /// `destination `lab``, `dedicated_pools`). Code may use more (`db()`, `api()`).
    pub fn resource_references(&self) -> Vec<(Kind, &str, String)> {
        self.resource_references_at().into_iter().map(|(kind, name, place, _)| (kind, name, place)).collect()
    }

    /// `resource_references`, each with its key in interface.yaml.
    pub fn resource_references_at(&self) -> Vec<(Kind, &str, String, Vec<&str>)> {
        let mut out = Vec::new();
        if let Source::Sftp(FileSource { server: Some(s), .. }) = &self.source {
            out.push((Kind::Sftp, s.as_str(), "source".to_string(), vec!["source", "sftp", "server"]));
        }
        for c in self.connections() {
            if let Some((kind, resource)) = c.destination.resource() {
                out.push((kind, resource, format!("destination `{}`", c.name()), c.at()));
            }
        }
        for db in self.dedicated_pools.keys() {
            out.push((
                Kind::Database,
                db.as_str(),
                "dedicated_pools".to_string(),
                vec!["dedicated_pools", db.as_str()],
            ));
        }
        for u in crate::pgp::uses([self]) {
            out.push((Kind::Pgp, u.key, format!("{} pgp.{}", u.place, u.what.setting()), u.at));
        }
        out
    }

    /// The cluster pool that runs it (`pool:`, 1.2.5): `default` when it names none.
    pub fn pool(&self) -> &str {
        self.pool.as_deref().unwrap_or(DEFAULT_POOL)
    }

    /// An HTTP source in `respond` mode: requests are answered directly, nothing is queued.
    pub fn responds(&self) -> bool {
        matches!(self.source, Source::Http { mode: HttpMode::Respond, .. })
    }

    /// The project folder: an interface's folder is `<project>/interfaces/<name>`.
    pub fn project_root(&self) -> &Path {
        self.dir.parent().and_then(Path::parent).unwrap_or(Path::new("."))
    }

    pub fn script_path(&self) -> Option<PathBuf> {
        self.script.as_ref().map(|s| self.dir.join(s))
    }

    /// Number of independent workers (slots) processing this interface's lanes:
    /// one in the shared pool, `workers` when dedicated or in processes (one each).
    pub fn slots(&self) -> u32 {
        match self.isolation {
            Isolation::Shared => 1,
            Isolation::Process => self.workers.unwrap_or(1),
            Isolation::Dedicated => self.workers.unwrap_or(defaults::workers()),
        }
    }

    /// Effective partition count: one lane when there's no ordering key.
    pub fn partition_count(&self) -> u32 {
        if self.ordering.key.is_some() { self.ordering.partitions } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_config() {
        let yaml = r#"
name: adt
source: { mllp: { port: 6661 } }
script: transform.ts
ordering: { key: PID-3.1, partitions: 8 }
isolation: dedicated
workers: 2
destinations: { receiver: { mllp: { host: 127.0.0.1, port: 6662 } } }
retry: { max_attempts: 3 }
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(c.name, "adt");
        assert!(matches!(c.source, Source::Mllp { port: 6661, .. }));
        assert_eq!(c.ordering.key.as_ref().map(|k| k.to_string()).as_deref(), Some("PID-3.1"));
        assert_eq!(c.retry.max_attempts, Some(3));
        assert_eq!((c.partition_count(), c.slots()), (8, 2));
    }

    #[test]
    fn script_timeout_has_a_safe_default_and_range() {
        let load = |extra: &str| -> InterfaceConfig {
            let dest = "destinations: { files: { file: { dir: o } } }";
            serde_yaml_ng::from_str(&format!("name: a\nsource: {{ mllp: {{ port: 6661 }} }}\n{dest}\n{extra}")).unwrap()
        };
        assert_eq!(load("").timeout, Duration::from_secs(5));
        let c = load("timeout: 250ms");
        assert_eq!(c.timeout, Duration::from_millis(250));
        assert!(c.validate().is_ok());
        for bad in ["timeout: 5ms", "timeout: 1h"] {
            assert!(load(bad).validate().unwrap_err().to_string().contains("between 10ms and 10m"), "{bad}");
        }
    }

    #[test]
    fn a_link_s_contract_is_checked_where_it_is_written() {
        let check = |source: &str, contract: &str| {
            let yaml = format!(
                "name: a\nsource: {source}\ndestinations: {{ b: {{ ductus: {{ host: h, port: 7701, interface: i, tls: {{ certificate: c }}{contract} }} }} }}\n"
            );
            let c: InterfaceConfig = serde_yaml_ng::from_str(&yaml).unwrap();
            c.validate().map_err(|e| e.to_string())
        };
        let mllp = "{ mllp: { port: 6661 } }";
        assert!(check(mllp, ", contract: { types: [ADT^A01, ORU], version: '2.5.1' }").is_ok());
        let err = check(mllp, ", contract: { on_mismatch: refuse }").unwrap_err();
        assert!(err.contains("`on_mismatch` is the receiving interface's to decide"), "{err}");
        let err = check(mllp, ", contract: { types: ['ADT A01'] }").unwrap_err();
        assert!(err.contains("`ADT A01` isn't a message type"), "{err}");
        let link = "{ link: { from: ['CN=a'], contract: { types: [ADT], on_mismatch: refuse } } }";
        assert!(check(link, "").is_ok());
        let err = check("{ link: { from: ['CN=a'], contract: { types: ['^A01'] } } }", "").unwrap_err();
        assert!(err.contains("`^A01` isn't a message type"), "{err}");
    }

    #[test]
    fn http_sources_and_destinations() {
        let respond: InterfaceConfig = serde_yaml_ng::from_str(
            "name: api\nsource: { http: { port: 8080, path: '/patients/{mrn}', method: GET, mode: respond } }\nscript: t.ts\nformat: json\n",
        )
        .unwrap();
        assert!(respond.responds() && respond.destinations.is_empty());
        assert!(respond.format_spec().contains(r#""http":true"#));

        let queue: InterfaceConfig = serde_yaml_ng::from_str(
            "name: orders\nsource: { http: { port: 8080, path: /orders } }\nformat: json\ndestinations: { receiver: { http: { url: 'https://x/api', headers: { Authorization: Bearer t } } } }\n",
        )
        .unwrap();
        assert!(!queue.responds());
        assert!(matches!(&queue.source, Source::Http { method, mode: HttpMode::Queue, .. } if method == "POST"));
        assert!(
            matches!(&queue.destinations.values().next().unwrap().connector, Destination::Http { headers, .. } if headers["Authorization"] == "Bearer t")
        );
        assert!(queue.validate().is_ok());

        let mut bad = respond.clone();
        bad.script = None; // no script file in this test; the destination check comes first
        bad.destinations = queue.destinations.clone();
        assert!(bad.validate().unwrap_err().to_string().contains("remove `destinations`"));
        let mut bad = queue.clone();
        bad.destinations.clear();
        assert!(bad.validate().unwrap_err().to_string().contains("required"));

        // `ca` and `certificate`: for an https URL; an API brings its own.
        let with = |http: &str| {
            let c: InterfaceConfig = serde_yaml_ng::from_str(&format!(
                "name: orders\nsource: {{ http: {{ port: 8080, path: /orders }} }}\nformat: json\ndestinations: {{ receiver: {{ http: {{ {http} }} }} }}\n"
            ))
            .unwrap();
            c.validate().map_err(|e| e.to_string())
        };
        assert!(with("url: 'https://x/api', ca: lab-ca, certificate: ours").is_ok());
        assert!(with("url: 'http://x/api', ca: lab-ca").unwrap_err().contains("are for an https:// `url`"));
        assert!(with("api: lab, certificate: ours").unwrap_err().contains("go on the API in resources.yaml"));

        // Who may call, how often, with what body.
        let source = |http: &str, format: &str| {
            let c: InterfaceConfig = serde_yaml_ng::from_str(&format!(
                "name: orders\nsource: {{ http: {{ port: 8080, path: /orders, {http} }} }}\nformat: {format}\ndestinations: {{ r: {{ mllp: {{ host: h, port: 1 }} }} }}\n"
            ))
            .unwrap();
            c.validate().map_err(|e| e.to_string())
        };
        let jwt = "jwt: { jwks: 'https://idp/jwks', issuer: 'https://idp', audience: orders }";
        assert!(
            source(&format!("auth: {{ keys: {{ a: aaaaaaaaaaaaaaaa }}, {jwt} }}, limit: {{ per_minute: 60 }}"), "json")
                .is_ok()
        );
        assert!(source("schema: o.schema.json", "json").is_ok());
        for (http, said) in [
            ("auth: {}", "`auth` needs `keys`, `jwt` or both"),
            ("auth: { keys: { a: short } }", "the key of caller `a` is shorter than 16 characters"),
            ("auth: { jwt: { jwks: 'http://idp/jwks', issuer: i, audience: a } }", "`jwks` must be an https:// URL"),
            ("limit: { per_minute: 0 }", "`limit.per_minute` must be at least 1"),
        ] {
            assert!(source(http, "json").unwrap_err().contains(said), "{http}");
        }
        assert!(source("schema: o.schema.json", "hl7").unwrap_err().contains("it needs `format: json`"));
        assert_eq!(CallerLimit { per_minute: 600, burst: None }.burst(), 10);
        assert_eq!(CallerLimit { per_minute: 5, burst: None }.burst(), 1);
    }

    #[test]
    fn retention_is_one_of_the_fixed_windows() {
        let load = |extra: &str| {
            serde_yaml_ng::from_str::<InterfaceConfig>(&format!(
                "name: a\nsource: {{ mllp: {{ port: 6661 }} }}\ndestinations: {{ files: {{ file: {{ dir: o }} }} }}\n{extra}"
            ))
        };
        assert_eq!(load("").unwrap().retention, None, "ductus.yaml's applies");
        assert_eq!(load("retention: 3w").unwrap().retention.map(|r| r.days()), Some(21));
        let err = load("retention: 60d").unwrap_err().to_string();
        assert!(err.contains("1w, 3w or 7w"), "{err}");
        assert_eq!(load("").unwrap().quarantined, None);
        assert_eq!(load("quarantined: purge").unwrap().quarantined, Some(crate::Quarantined::Purge));

        // Respond mode stores nothing, so it has nothing to keep.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.ts"), "").unwrap();
        let mut respond: InterfaceConfig = serde_yaml_ng::from_str(
            "name: api\nsource: { http: { port: 8080, path: /p, mode: respond } }\nscript: t.ts\nformat: json\nretention: 1w\n",
        )
        .unwrap();
        respond.dir = dir.path().to_path_buf();
        assert!(respond.validate().unwrap_err().to_string().contains("remove `retention`"));
        respond.retention = None;
        respond.quarantined = Some(crate::Quarantined::Keep);
        assert!(respond.validate().unwrap_err().to_string().contains("remove `quarantined`"));
        respond.quarantined = None;
        respond.archive = crate::archive::Archive::On(true);
        assert!(respond.validate().unwrap_err().to_string().contains("remove `archive`"));
    }

    #[test]
    fn archive_is_off_unless_said() {
        let load = |yaml: &str| -> InterfaceConfig {
            serde_yaml_ng::from_str(&format!("name: a\nsource: {{ mllp: {{ port: 2575 }} }}\n{yaml}")).unwrap()
        };
        assert!(!load("").archive.enabled());
        assert!(load("archive: true").archive.enabled());
        assert!(!load("archive: false").archive.enabled());
    }

    #[test]
    fn finds_port_conflicts() {
        let load = |yaml: &str| -> InterfaceConfig { serde_yaml_ng::from_str(yaml).unwrap() };
        let dest = "destinations: { files: { file: { dir: o } } }";
        let a = load(&format!("name: a\nsource: {{ mllp: {{ port: 6661 }} }}\n{dest}"));
        let b = load(&format!("name: b\nsource: {{ mllp: {{ port: 6661 }} }}\n{dest}"));
        let c = load(&format!("name: c\nsource: {{ http: {{ port: 8080, path: /x }} }}\nformat: json\n{dest}"));
        let d = load(&format!(
            "name: d\nsource: {{ http: {{ port: 8080, path: /x, method: post }} }}\nformat: json\n{dest}"
        ));
        let e = load(&format!("name: e\nsource: {{ http: {{ port: 8080, path: /y }} }}\nformat: json\n{dest}"));
        let f = load(&format!("name: f\nsource: {{ http: {{ port: 6661, path: /z }} }}\nformat: json\n{dest}"));
        assert!(check_endpoints([&c, &e]).is_empty(), "different paths may share a port");
        let tls = |name: &str, certificate: &str| {
            load(&format!(
                "name: {name}\nsource: {{ http: {{ port: 8443, path: /{name}, tls: {{ certificate: {certificate} }} }} }}\nformat: json\n{dest}"
            ))
        };
        let (g, h, i) = (tls("g", "api"), tls("h", "api"), tls("i", "other"));
        assert!(check_endpoints([&g, &h]).is_empty(), "the same tls may share a port");
        assert_eq!(
            check_endpoints([&g, &i]),
            ["port 8443: `g` and `i` share it with different `tls` (one server per port: give them the same)"]
        );
        let allow = |name: &str, list: &str| {
            load(&format!(
                "name: {name}\nsource: {{ http: {{ port: 8081, path: /{name}, allow: [{list}] }} }}\nformat: json\n{dest}"
            ))
        };
        let (j, k, l) = (allow("j", "10.1.20.0/24"), allow("k", "10.1.20.0/24"), allow("l", "epic"));
        assert!(check_endpoints([&j, &k]).is_empty(), "the same allow may share a port");
        assert_eq!(
            check_endpoints([&j, &l]),
            [
                "port 8081: `j` and `l` share it with different `allow` (it's checked before the request is read: give them the same)"
            ]
        );
        assert_eq!(j.source.allow().map(|a| a.summary()).as_deref(), Some("10.1.20.0/24"));
        let mut bad = load(&format!("name: m\nsource: {{ mllp: {{ port: 6670, allow: [] }} }}\n{dest}"));
        bad.dir = std::env::temp_dir();
        let err = format!("{:#}", bad.validate().unwrap_err());
        assert!(err.contains("source: allow") && err.contains("lets no one connect"), "{err}");
        assert_eq!(
            check_endpoints([&a, &b, &c, &d, &f]),
            [
                "port 6661: MLLP (`a`) and HTTP (`f`) can't share a port",
                "port 6661: MLLP listeners for both `a` and `b`",
                "port 8080: `c` and `d` both handle POST /x",
            ]
        );
    }

    #[test]
    fn parses_reliability_options() {
        let yaml = r#"
name: device
source: { mllp: { port: 1 } }
destinations: { receiver: { mllp: { host: h, port: 2, ack: none, on_reject: retry } } }
dedupe: { keys: [PID-3.1, EVN-2], window: 30m }
rate_limit: { per_minute: 100, burst: 500, over_limit: drop }
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        assert!(matches!(
            c.destinations.values().next().unwrap().connector,
            Destination::Mllp { ack: AckMode::None, on_reject: OnReject::Retry, .. }
        ));
        let d = c.dedupe.unwrap();
        assert_eq!(d.keys, [KeyPart::from("PID-3.1"), "EVN-2".into()]);
        assert_eq!(d.window, Duration::from_secs(1800));
        let r = c.rate_limit.unwrap();
        assert_eq!((r.per_minute, r.burst, r.mode, r.over_limit), (100, Some(500), RateMode::Average, OverLimit::Drop));

        let defaults: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { receiver: { mllp: { host: h, port: 2 } } }\ndedupe: {}\n",
        )
        .unwrap();
        assert!(matches!(
            defaults.destinations.values().next().unwrap().connector,
            Destination::Mllp { ack: AckMode::Wait, on_reject: OnReject::Quarantine, .. }
        ));
        assert_eq!(defaults.dedupe.unwrap().keys, [KeyPart::from("MSH-10")]);
    }

    #[test]
    fn a_malformed_key_is_refused_at_its_part() {
        let refused = |settings: &str| {
            let yaml = format!(
                "name: x\nsource: {{ mllp: {{ port: 1 }} }}\ndestinations: {{ f: {{ file: {{ dir: o }} }} }}\n{settings}"
            );
            let c: InterfaceConfig = serde_yaml_ng::from_str(&yaml).unwrap();
            let e = c.validate().unwrap_err();
            let located = crate::yaml::Located::of(&e).expect("located");
            (located.key.join("."), e.to_string())
        };
        let (place, text) = refused("ordering: { key: 'PID-3[.5]' }\n");
        assert_eq!(place, "ordering.key");
        assert!(text.contains("a filter is `.component=value`"), "{text}");
        assert_eq!(refused("ordering: { key: [MSH-4, 'PID-3[0]'] }\n").0, "ordering.key.1");
        assert_eq!(refused("dedupe: { keys: [MSH-10, { regex: '(' }] }\n").0, "dedupe.keys.1");

        let composite: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { f: { file: { dir: o } } }\nordering: { key: [MSH-4, 'PID-3[.5=MR].1'] }\n",
        )
        .unwrap();
        assert!(composite.validate().is_ok());
        assert_eq!(composite.ordering.key.unwrap().to_string(), "[MSH-4, PID-3[.5=MR].1]");

        // A key function's file must exist, refused at the part's `script`.
        let (place, text) = refused("ordering: { key: [MSH-4, { script: nope.ts }] }\n");
        assert_eq!(place, "ordering.key.1.script");
        assert!(text.contains("script not found") && text.contains("nope.ts"), "{text}");
        assert_eq!(refused("dedupe: { keys: [{ script: k.ts, function: '1x' }] }\n").0, "dedupe.keys.0");
    }

    /// Key functions (0.7.7.3): listed once each, ordering's first, with the interface's input
    /// format; their files are among the interface's modules (its code version counts them).
    #[test]
    fn key_functions_are_listed_once_and_are_code() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("key.ts"), "export function key() { return \"\"; }").unwrap();
        let mut c: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { f: { file: { dir: o } } }\nordering: { key: [{ script: key.ts }, MSH-4] }\ndedupe: { keys: [{ script: key.ts }, { script: key.ts, function: dedupe }] }\n",
        )
        .unwrap();
        c.dir = dir.path().to_path_buf();
        c.validate().unwrap();
        let functions: Vec<String> = c.key_functions().iter().map(|f| f.name.clone()).collect();
        assert_eq!(functions, ["key", "dedupe"]);
        assert_eq!(c.key_functions()[0].module, dir.path().join("key.ts"));
        assert_eq!(c.modules(), [dir.path().join("key.ts")]);
        assert!(c.has_code(), "a key function is code");
        assert!(c.functions().iter().all(Option::is_none), "no destination runs it");
    }

    #[test]
    fn shared_interfaces_have_one_slot_with_every_lane() {
        let shared: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\nordering: { key: PID-3.1, partitions: 4 }\ndestinations: { files: { file: { dir: o } } }\n",
        )
        .unwrap();
        assert_eq!(shared.isolation, Isolation::Shared);
        assert_eq!((shared.slots(), shared.partition_count()), (1, 4));

        let mut bad = shared.clone();
        bad.workers = Some(4);
        assert!(bad.validate().unwrap_err().to_string().contains("isolation: dedicated"));
    }

    #[test]
    fn dedicated_pools_need_a_dedicated_interface() {
        let mut c: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { files: { file: { dir: o } } }\ndedicated_pools: { patient_db: 4 }\n",
        )
        .unwrap();
        assert!(c.validate().unwrap_err().to_string().contains("dedicated_pools needs `isolation: dedicated`"));
        c.isolation = Isolation::Dedicated;
        assert!(c.validate().is_ok());
        c.dedicated_pools.insert("patient_db".into(), 0);
        assert!(c.validate().unwrap_err().to_string().contains("at least 1"));
    }

    #[test]
    fn a_process_interface_runs_its_workers_and_queues() {
        let mut c: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\nisolation: process\nordering: { key: PID-3.1 }\ndestinations: { files: { file: { dir: o } } }\n",
        )
        .unwrap();
        assert_eq!(c.isolation, Isolation::Process);
        assert!(c.validate().is_ok());
        assert_eq!(c.slots(), 1);
        c.workers = Some(2);
        assert!(c.validate().is_ok());
        assert_eq!(c.slots(), 2);
        c.workers = Some(0);
        assert!(c.validate().unwrap_err().to_string().contains("at least 1"));
        c.workers = None;
        c.dedicated_pools.insert("patient_db".into(), 2);
        assert!(c.validate().unwrap_err().to_string().contains("dedicated_pools needs"));
        let respond: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { http: { port: 1, path: /a, mode: respond } }\nisolation: process\n",
        )
        .unwrap();
        assert!(respond.validate().unwrap_err().to_string().contains("isn't for respond mode"));
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("90s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("24h").unwrap(), Duration::from_secs(86_400));
        assert_eq!(parse_duration("7d").unwrap(), Duration::from_secs(604_800));
        assert!(parse_duration("5 weeks").is_err());
        assert!(parse_duration("h").is_err());
    }

    #[test]
    fn file_sftp_and_schedule_sources() {
        let load = |yaml: &str| -> Result<InterfaceConfig> {
            let c: InterfaceConfig = serde_yaml_ng::from_str(yaml)?;
            c.validate()?;
            Ok(c)
        };
        let dest = "destinations: { files: { file: { dir: out } } }";
        let csv = load(&format!(
            "name: a\nsource: {{ file: {{ dir: in, pattern: '*.csv', poll: 2s, split: records }} }}\nformat: csv\n{dest}"
        ))
        .unwrap();
        let Source::File(f) = &csv.source else { panic!() };
        assert_eq!((f.poll, f.after, f.archive().as_str()), (Duration::from_secs(2), After::Move, "in/archive"));
        assert!(csv.format_spec().contains(r#""record":true"#), "a split CSV passes one record");
        assert!(csv.resource_references().is_empty());

        let whole = load(&format!("name: b\nsource: {{ file: {{ dir: in }} }}\nformat: csv\n{dest}")).unwrap();
        assert!(!whole.format_spec().contains("record"));

        let sftp = load(
            "name: c\nsource: { sftp: { server: lab, dir: /out, after: delete } }\ndestinations: { receiver: { sftp: { server: emr, dir: inbound } } }\n",
        )
        .unwrap();
        assert_eq!(
            sftp.resource_references(),
            [(Kind::Sftp, "lab", "source".into()), (Kind::Sftp, "emr", "destination `receiver`".into())]
        );
        let flush = |c: &InterfaceConfig| match &c.destinations().next().unwrap().1.connector {
            Destination::File { flush, .. } | Destination::Sftp { flush, .. } => *flush,
            _ => panic!(),
        };
        assert!(flush(&csv) && flush(&sftp), "a file is flushed to the disk unless asked not to");
        let unflushed = load(
            "name: c2\nsource: { file: { dir: in } }\ndestinations: { sink: { file: { dir: o, flush: false } } }\n",
        )
        .unwrap();
        assert!(!flush(&unflushed));

        let err = |yaml: &str| format!("{:#}", load(yaml).unwrap_err());
        assert!(err(&format!("name: d\nsource: {{ sftp: {{ dir: x }} }}\n{dest}")).contains("needs `server`"));
        assert!(err(&format!("name: d\nsource: {{ file: {{ dir: x, server: s }} }}\n{dest}")).contains("for SFTP"));
        assert!(
            err(&format!("name: d\nsource: {{ file: {{ dir: x, split: records }} }}\nformat: xml\n{dest}"))
                .contains("XML")
        );
        assert!(err(&format!("name: d\nsource: {{ file: {{ dir: x, poll: 10ms }} }}\n{dest}")).contains("100ms"));

        let mut nightly: InterfaceConfig = serde_yaml_ng::from_str(&format!(
            "name: e\nsource: {{ schedule: {{ cron: '0 2 * * *' }} }}\nscript: t.ts\nformat: csv\n{dest}"
        ))
        .unwrap();
        assert!(nightly.format_spec().contains(r#""input":{"kind":"json"}"#), "the transform gets the run details");
        nightly.script = None;
        assert!(nightly.validate().unwrap_err().to_string().contains("needs a `script`"));
        assert!(
            err(&format!("name: f\nsource: {{ schedule: {{ every: 1m, cron: '* * * * *' }} }}\n{dest}"))
                .contains("one of `every`")
        );
    }

    #[test]
    fn several_destinations_each_with_their_own_options() {
        let yaml = r#"
name: adt
source: { mllp: { port: 6661 } }
script: transform.ts
output: hl7
retry: { max_attempts: 9 }
destinations:
  lab: { mllp: { host: lab, port: 6662 } }
  billing:
    http: { url: 'https://billing/api' }
    transform: toBilling
    output: json
    retry: { max_attempts: 2 }
    rate_limit: { per_minute: 60 }
    save_output: true
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        let all: Vec<_> = c.destinations().collect();
        assert_eq!(all.iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["billing", "lab"]);
        let (billing, lab) = (all[0].1, all[1].1);
        assert!(matches!(billing.connector, Destination::Http { .. }) && billing.save_output);
        assert_eq!((billing.function(), lab.function()), ("toBilling", "transform"));
        assert_eq!((c.retry_for(billing).max_attempts, c.retry_for(lab).max_attempts), (Some(2), Some(9)));
        assert!(c.rate_limit_for(billing).is_some() && c.rate_limit_for(lab).is_none());
        assert_eq!((c.output_for(billing), c.output_for(lab)), (&Format::Json, &Format::Hl7));
        let functions: Vec<Function> = c.functions().into_iter().map(Option::unwrap).collect();
        assert_eq!(functions[0].name, "toBilling");
        assert!(functions[0].formats.contains(r#""output":{"kind":"json"}"#), "{}", functions[0].formats);
        assert!(functions[1].formats.contains(r#""output":{"kind":"hl7"}"#));
        assert!(functions.iter().all(|f| f.module == Path::new("transform.ts")), "the interface's script");

        let single: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { files: { file: { dir: o }, save_output: true } }\n",
        )
        .unwrap();
        let (name, d) = single.destinations().next().unwrap();
        assert_eq!(name, "files");
        assert!(d.save_output && matches!(d.connector, Destination::File { .. }));
        assert_eq!(single.functions(), [None], "no code: messages as they came");
        assert!(single.modules().is_empty() && !single.has_code());

        let err = |yaml: &str| match serde_yaml_ng::from_str::<InterfaceConfig>(yaml) {
            Ok(c) => format!("{:#}", c.validate().unwrap_err()),
            Err(e) => e.to_string(),
        };
        let head = "name: x\nsource: { mllp: { port: 1 } }\n";
        assert!(err(&format!("{head}destinations: {{ a: {{ transform: t }} }}")).contains("exactly one of"));
        assert!(
            err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o }}, mllp: {{ host: h, port: 2 }} }} }}"))
                .contains("exactly one of")
        );
        assert!(err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o }}, bogus: 1 }} }}")).contains("bogus"));
        assert!(err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o, bogus: 1 }} }} }}")).contains("bogus"));
        assert!(err(&format!("{head}destinations: {{ Lab: {{ file: {{ dir: o }} }} }}")).contains("lower-case"));
        assert!(
            err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o }}, transform: to-x }} }}"))
                .contains("isn't a function name")
        );
        assert!(
            err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o }}, transform: toA }} }}"))
                .contains("needs a `script`")
        );
        assert!(
            err(&format!("{head}destinations: {{ a: {{ file: {{ dir: o }}, rate_limit: {{ per_minute: 0 }} }} }}"))
                .contains("destination `a`")
        );
        assert!(err(&format!("{head}destinations: {{}}")).contains("is required"));
    }

    /// `fallback:` and `hold_after` (1.2.8): read with the destination's own options, and refused
    /// where they can't work.
    #[test]
    fn a_fallback_is_the_destination_with_another_connector() {
        let yaml = r#"
name: x
source: { mllp: { port: 1 } }
destinations:
  lab:
    mllp: { host: lab, port: 6662 }
    output: json
    retry: { max_attempts: 9 }
    owner: lab-it@hospital.org
    fallback: { after: 2m, sftp: { server: held, dir: inbound } }
    hold_after: 30m
  billing: { file: { dir: o }, fallback: { mllp: { host: dr, port: 7, tls: true } } }
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        c.validate().unwrap();
        let lab = &c.destinations["lab"];
        let f = lab.fallback.as_ref().expect("a fallback");
        assert_eq!((f.after, lab.hold_after), (Duration::from_secs(120), Some(Duration::from_secs(1800))));
        assert!(matches!(&f.destination.connector, Destination::Sftp { server, .. } if server == "held"));
        // Its code's output, retries and owner are the destination's own; it has no fallback itself.
        assert_eq!(c.output_for(&f.destination), &Format::Json);
        assert_eq!(c.retry_for(&f.destination).max_attempts, Some(9));
        assert_eq!(f.destination.owner.as_deref(), Some("lab-it@hospital.org"));
        assert!(f.destination.fallback.is_none() && f.destination.hold_after.is_none());
        let billing = c.destinations["billing"].fallback.as_ref().unwrap();
        assert_eq!(billing.after, Duration::from_secs(300), "the default");
        // Connections: each destination, then its fallback, named and placed.
        let all: Vec<(String, Vec<&str>)> = c.connections().map(|c| (c.name(), c.at())).collect();
        assert_eq!(
            all,
            [
                ("billing".to_string(), vec!["destinations", "billing"]),
                ("billing (fallback)".to_string(), vec!["destinations", "billing", "fallback"]),
                ("lab".to_string(), vec!["destinations", "lab"]),
                ("lab (fallback)".to_string(), vec!["destinations", "lab", "fallback"]),
            ]
        );
        assert_eq!(
            c.resource_references(),
            [(Kind::Sftp, "held", "destination `lab (fallback)`".to_string())],
            "the fallback's server is a reference like any"
        );

        let err = |yaml: &str| match serde_yaml_ng::from_str::<InterfaceConfig>(yaml) {
            Ok(c) => format!("{:#}", c.validate().unwrap_err()),
            Err(e) => e.to_string(),
        };
        let head = "name: x\nsource: { mllp: { port: 1 } }\n";
        let refused = [
            ("a: { file: { dir: o }, fallback: { after: 1m } }", "exactly one of `mllp`, `file`, `sftp` or `http`"),
            ("a: { file: { dir: o }, fallback: { file: { dir: p }, http: { url: 'http://h' } } }", "exactly one of"),
            ("a: { file: { dir: o }, fallback: { interface: y } }", "unknown field `interface`"),
            ("a: { file: { dir: o }, fallback: { file: { dir: p, bogus: 1 } } }", "bogus"),
            ("a: { interface: y, fallback: { file: { dir: p } } }", "`fallback` is for destinations that send"),
            (
                "a: { ductus: { host: h, port: 1, interface: y, tls: { certificate: c } }, fallback: { file: { dir: p } } }",
                "a link names other receiving engines in `ductus: { standby: [...] }`",
            ),
            (
                "a: { file: { dir: o }, fallback: { sftp: { server: '', dir: d } } }",
                "destination `a`: fallback: SFTP needs `server`",
            ),
            ("a: { interface: y, hold_after: 5m }", "`hold_after` is for destinations that send"),
            ("a: { file: { dir: o }, hold_after: 30s }", "at least `1m`"),
            (
                "a: { file: { dir: o }, hold_after: 5m, fallback: { after: 5m, file: { dir: p } } }",
                "`hold_after` (5 min) must be longer than `fallback.after` (5 min)",
            ),
        ];
        for (destinations, expected) in refused {
            let text = err(&format!("{head}destinations: {{ {destinations} }}"));
            assert!(text.contains(expected), "{destinations}: {text}");
        }
    }

    /// A link's standby receivers are tried after `host`, each on the destination's port unless
    /// it names its own; one named twice (or `host` again) is refused.
    #[test]
    fn a_link_tries_its_standby_receivers_after_its_host() {
        let head = "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { a: { ductus: { host: b1, port: 7701, interface: y, tls: { certificate: c }";
        let parse =
            |rest: &str| serde_yaml_ng::from_str::<InterfaceConfig>(&format!("{head}{rest} }} }} }}\n")).unwrap();
        let c = parse(", standby: [{ host: b2 }, { host: dr.example.org, port: 7801 }]");
        c.validate().unwrap();
        let Destination::Ductus(link) = &c.destinations["a"].connector else { panic!("a link") };
        assert_eq!(link.receivers(), [("b1", 7701), ("b2", 7701), ("dr.example.org", 7801)]);
        let Destination::Ductus(alone) = &parse("").destinations["a"].connector.clone() else { panic!() };
        assert_eq!(alone.receivers(), [("b1", 7701)], "no standby: only `host`");
        for (rest, expected) in [
            (", standby: [{ host: B1 }]", "`B1:7701` is named twice"),
            (", standby: [{ host: b2 }, { host: b2, port: 7701 }]", "`b2:7701` is named twice"),
            (", standby: [{ host: '' }]", "a standby needs a `host`"),
        ] {
            let text = format!("{:#}", parse(rest).validate().unwrap_err());
            assert!(text.contains(expected), "{rest}: {text}");
        }
        assert!(parse(", standby: [{ host: b1, port: 7702 }]").validate().is_ok(), "another port is another engine");
    }

    /// `destination:` (before 0.7.4) is refused with what to write instead: a name suggested from
    /// where it goes, the keys it held, never their values (they may be secrets).
    #[test]
    fn the_old_single_destination_is_refused_with_what_to_write() {
        let refused = |yaml: &str| {
            let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
            format!("{:#}", c.validate().unwrap_err())
        };
        let head = "name: x\nsource: { mllp: { port: 1 } }\n";
        let text = refused(&format!(
            "{head}destination: {{ mllp: {{ host: lab.hospital.org, port: 2, password: s3cret }}, transform: toLab }}\n"
        ));
        assert!(text.contains("`destination:` is no longer read"), "{text}");
        assert!(text.contains("destinations:\n    lab:"), "the host's first label: {text}");
        assert!(text.contains("(`mllp`, `transform`)") && !text.contains("s3cret"), "{text}");
        let named = |yaml: &str| {
            let text = refused(&format!("{head}{yaml}"));
            text.split("destinations:\n    ").nth(1).unwrap().split(':').next().unwrap().to_string()
        };
        assert_eq!(named("destination: { interface: billing-in }\n"), "billing-in");
        assert_eq!(
            named("about: { to: { application: Sunquest Lab } }\ndestination: { file: { dir: o } }\n"),
            "sunquest-lab"
        );
        assert_eq!(named("destination: { mllp: { host: 10.1.2.3, port: 2 } }\n"), "receiver");
        // With `destinations:` beside it, it's still the old key that's refused.
        let both = refused(&format!(
            "{head}destination: {{ file: {{ dir: o }} }}\ndestinations: {{ a: {{ file: {{ dir: o }} }} }}\n"
        ));
        assert!(both.contains("no longer read"), "{both}");
    }

    /// Each destination's code in a file of its own (0.7.4.1): `script:` on the destination, the
    /// interface's for the others, none for a destination without code.
    #[test]
    fn a_destination_s_own_script() {
        let dir = tempfile::tempdir().unwrap();
        let interface = dir.path().join("interfaces/adt");
        std::fs::create_dir_all(&interface).unwrap();
        for file in ["lab.ts", "billing.ts", "shared.ts"] {
            std::fs::write(interface.join(file), "export function transform(m: unknown) { return m; }\n").unwrap();
        }
        let load = |yaml: &str| -> Result<InterfaceConfig> {
            std::fs::write(interface.join("interface.yaml"), yaml)?;
            InterfaceConfig::load_in(&interface, &crate::Environment::default())
        };
        let head = "name: adt\nsource: { mllp: { port: 1 } }\n";
        let c = load(&format!(
            "{head}script: shared.ts\ndestinations:\n  lab: {{ mllp: {{ host: lab, port: 2 }}, script: lab.ts }}\n  billing: {{ file: {{ dir: o }}, script: billing.ts, transform: toBilling }}\n  archive: {{ file: {{ dir: a }} }}\n"
        ))
        .unwrap();
        let functions = c.functions();
        let file = |i: usize| functions[i].as_ref().map(|f| (f.module.file_name().unwrap().to_owned(), f.name.clone()));
        // By name: archive, billing, lab.
        assert_eq!(file(0), Some(("shared.ts".into(), "transform".into())), "the interface's script");
        assert_eq!(file(1), Some(("billing.ts".into(), "toBilling".into())));
        assert_eq!(file(2), Some(("lab.ts".into(), "transform".into())));
        let modules: Vec<_> = c.modules().iter().map(|m| m.file_name().unwrap().to_owned()).collect();
        assert_eq!(modules, ["shared.ts", "billing.ts", "lab.ts"], "the interface's first, then by destination");

        // Without the interface's script, a destination without its own runs no code.
        let c = load(&format!("{head}destinations:\n  lab: {{ mllp: {{ host: lab, port: 2 }}, script: lab.ts }}\n  archive: {{ file: {{ dir: a }} }}\n")).unwrap();
        assert_eq!(c.functions().iter().map(Option::is_some).collect::<Vec<_>>(), [false, true]);
        assert!(c.has_code());

        let refused = |yaml: &str| format!("{:#}", load(yaml).unwrap_err());
        let missing =
            refused(&format!("{head}destinations: {{ lab: {{ mllp: {{ host: lab, port: 2 }}, script: nope.ts }} }}\n"));
        assert!(missing.contains("destination `lab`: script not found"), "{missing}");
        // `transform:` with a destination's own script needs no interface script.
        load(&format!(
            "{head}destinations: {{ b: {{ file: {{ dir: o }}, script: billing.ts, transform: toBilling }} }}\n"
        ))
        .unwrap();
        // A schedule's code makes the messages: every destination needs some.
        let schedule = "name: adt\nsource: { schedule: { every: 1h } }\nformat: json\n";
        let text = refused(&format!(
            "{schedule}destinations:\n  lab: {{ file: {{ dir: o }}, script: lab.ts }}\n  archive: {{ file: {{ dir: a }} }}\n"
        ));
        assert!(text.contains("destination `archive` needs a `script`"), "{text}");
    }

    #[test]
    fn about_and_api_destinations() {
        let yaml = r#"
name: adt
source: { mllp: { port: 6661 } }
about:
  description: ADT to the lab and billing
  owner: Integration team
  from: { application: Epic, vendor: Epic Systems, hosts: [10.20.30.0/24, epic-vpn.local] }
  to: { application: Sunquest Lab }
destinations:
  lab: { mllp: { host: lab, port: 6662 } }
  billing:
    http: { api: billing, path: /charges, headers: { X-Source: ductus } }
    vendor: Experian
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        assert!(c.validate().is_ok(), "{:#}", c.validate().unwrap_err());
        assert_eq!(c.about.from.system().label(), "Epic (Epic Systems)");
        let all: Vec<_> = c.destinations().collect();
        let (billing, lab) = (all[0].1, all[1].1);
        assert_eq!((billing.system().label(), lab.system().is_known()), ("(Experian)".to_string(), false));
        assert_eq!(billing.resource(), Some((Kind::Api, "billing")));
        assert_eq!(c.resource_references(), [(Kind::Api, "billing", "destination `billing`".into())]);

        let err = |yaml: &str| {
            let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
            format!("{:#}", c.validate().unwrap_err())
        };
        let head = "name: x\nsource: { mllp: { port: 1 } }\n";
        assert!(
            err(&format!("{head}destinations: {{ receiver: {{ http: {{ method: PUT }} }} }}"))
                .contains("either `url` or `api`")
        );
        assert!(
            err(&format!("{head}destinations: {{ receiver: {{ http: {{ url: 'https://a/b', api: b }} }} }}"))
                .contains("either `url` or `api`")
        );
        assert!(
            err(&format!("{head}destinations: {{ receiver: {{ http: {{ url: 'https://a/b', path: /c }} }} }}"))
                .contains("goes with `api`")
        );
        assert!(
            err(&format!("{head}destinations: {{ receiver: {{ http: {{ url: 'ftp://a/b' }} }} }}"))
                .contains("http(s) URL")
        );
        assert!(
            err(&format!("{head}destinations: {{ files: {{ file: {{ dir: o }} }} }}\nabout: {{ from: {{ hosts: [10.1.2.0/40] }} }}"))
                .contains("about.from.hosts")
        );
        assert!(
            serde_yaml_ng::from_str::<InterfaceConfig>(&format!(
                "{head}destinations: {{ files: {{ file: {{ dir: o }} }} }}\nabout: {{ to: {{ hosts: [h] }} }}"
            ))
            .is_err(),
            "hosts are for the sending side"
        );
    }

    #[test]
    fn a_pool_is_a_short_lower_case_name() {
        let check = |pool: &str| -> Result<InterfaceConfig> {
            let c: InterfaceConfig = serde_yaml_ng::from_str(&format!(
                "name: a\nsource: internal\npool: '{pool}'\ndestinations: {{ files: {{ file: {{ dir: o }} }} }}\n"
            ))?;
            c.validate()?;
            Ok(c)
        };
        assert_eq!(check("epic-adt_2").unwrap().pool(), "epic-adt_2");
        for bad in ["", "Epic", "epic adt", "epic.adt", &"p".repeat(64)] {
            let e = format!("{:#}", check(bad).unwrap_err());
            assert!(e.contains("a pool's name is 1 to 63 lower-case letters"), "{bad:?}: {e}");
        }
        assert!(is_pool_name(&"p".repeat(63)));
    }

    #[test]
    fn routes_between_interfaces() {
        let load = |yaml: &str| -> InterfaceConfig {
            let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
            c.validate().unwrap();
            c
        };
        let front = load(
            "name: front\nsource: { mllp: { port: 1 } }\ndestinations:\n  lab: { interface: lab }\n  billing: { interface: billing, output: json }\n",
        );
        let lab = load("name: lab\nsource: internal\ndestinations: { files: { file: { dir: o } } }\n");
        let billing =
            load("name: billing\nsource: internal\nformat: json\ndestinations: { archive: { interface: archive } }\n");
        let archive =
            load("name: archive\nsource: internal\nformat: json\ndestinations: { files: { file: { dir: o } } }\n");
        assert!(matches!(lab.source, Source::Internal));
        assert_eq!(front.destinations().map(|(_, d)| d.route()).collect::<Vec<_>>(), [Some("billing"), Some("lab")]);
        assert!(check_routes([&front, &lab, &billing, &archive]).is_empty());
        assert!(unrouted([&front, &lab, &billing, &archive]).is_empty());
        assert_eq!(unrouted([&front, &lab, &billing]), Vec::<&str>::new(), "archive isn't loaded");
        assert_eq!(unrouted([&lab]), ["lab"], "nothing routes to it");
        assert!(check_endpoints([&front, &lab]).is_empty());

        // A target that's missing, has another source, or reads another format.
        let wrong_format =
            load("name: lab\nsource: internal\nformat: json\ndestinations: { files: { file: { dir: o } } }\n");
        let outside = load("name: lab\nsource: { mllp: { port: 2 } }\ndestinations: { files: { file: { dir: o } } }\n");
        assert_eq!(
            check_routes([&front, &wrong_format, &billing]),
            [
                "`billing` destination `archive`: no interface named `archive`",
                "`front` destination `lab` sends hl7 but `lab` reads json: set `output:` on the destination or `format:` on `lab`",
            ]
        );
        assert_eq!(
            check_routes([&front, &outside, &billing, &archive]),
            ["`front` destination `lab` routes to `lab`, which has a `mllp` source: give `lab` `source: internal`"]
        );
        // A route stays in its pool (1.2.5): `default` is the pool of an interface naming none.
        let epic_lab = load("name: lab\nsource: internal\npool: epic\ndestinations: { files: { file: { dir: o } } }\n");
        assert_eq!((epic_lab.pool(), lab.pool()), ("epic", "default"));
        assert_eq!(
            check_routes([&front, &epic_lab, &billing, &archive]),
            ["`front` destination `lab` routes to `lab`, which is in the pool `epic`, not `default`: a route stores \
                 into its target on the cluster member that sends it, so give both the same `pool:`"]
        );
        let named_default =
            load("name: lab\nsource: internal\npool: default\ndestinations: { files: { file: { dir: o } } }\n");
        assert!(check_routes([&front, &named_default, &billing, &archive]).is_empty(), "the same pool");

        // Loops, each reported once.
        let a = load("name: a\nsource: internal\ndestinations: { b: { interface: b } }\n");
        let b = load("name: b\nsource: internal\ndestinations: { x: { interface: c }, y: { interface: a } }\n");
        let c = load("name: c\nsource: internal\ndestinations: { a: { interface: a } }\n");
        assert_eq!(check_routes([&a, &b, &c]), ["routes loop: a → b → a", "routes loop: a → b → c → a"]);

        let err = |yaml: &str| {
            format!("{:#}", serde_yaml_ng::from_str::<InterfaceConfig>(yaml).unwrap().validate().unwrap_err())
        };
        assert!(err("name: a\nsource: internal\ndestinations: { a: { interface: a } }\n").contains("route to itself"));
        assert!(
            err("name: a\nsource: internal\ndestinations: { receiver: { interface: ' ' } }\n")
                .contains("needs the name")
        );
        assert!(err("name: a\nsource: internal\n").contains("is required"));
    }

    #[test]
    fn monitor_expectations_with_a_destination_of_its_own() {
        let yaml = r#"
name: adt
source: { mllp: { port: 6661 } }
monitor: { active_within: 30m, between: "06:00-22:00", behind: 500 }
destinations:
  lab: { mllp: { host: lab, port: 6662 } }
  billing: { file: { dir: o }, monitor: { behind: { age: 10m } } }
"#;
        let c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
        assert!(c.validate().is_ok());
        let all: Vec<_> = c.destinations().collect();
        let (billing, lab) = (all[0].1, all[1].1);
        assert_eq!(c.behind_for(lab).unwrap().messages, Some(500));
        let own = c.behind_for(billing).unwrap();
        assert_eq!((own.messages, own.age), (None, Some(Duration::from_secs(600))), "replaces, not merges");

        let err = |yaml: &str| match serde_yaml_ng::from_str::<InterfaceConfig>(yaml) {
            Ok(c) => format!("{:#}", c.validate().unwrap_err()),
            Err(e) => e.to_string(),
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.ts"), "").unwrap();
        let mut respond: InterfaceConfig = serde_yaml_ng::from_str(
            "name: api\nsource: { http: { port: 8080, path: /p, mode: respond } }\nscript: t.ts\nformat: json\nmonitor: { behind: 5 }\n",
        )
        .unwrap();
        respond.dir = dir.path().to_path_buf();
        assert!(respond.validate().unwrap_err().to_string().contains("`respond` mode has none"));
        let head = "name: x\nsource: { mllp: { port: 1 } }\n";
        assert!(
            err(&format!(
                "{head}destinations: {{ files: {{ file: {{ dir: o }}, monitor: {{ active_within: 5m }} }} }}"
            ))
            .contains("active_within")
        );
    }

    #[test]
    fn rejects_unknown_fields() {
        let yaml =
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { files: { file: { dir: out } } }\nbogus: 1\n";
        assert!(serde_yaml_ng::from_str::<InterfaceConfig>(yaml).is_err());
    }
}
