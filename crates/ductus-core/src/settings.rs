//! `ductus.yaml`: project settings (optional; everything has a default).
//!
//! ```yaml
//! ports:              # ranges `ductus new interface` picks free ports from
//!   mllp: 6661-6699
//!   http: 8080-8099
//! isolates:
//!   heap_mb: 512      # memory limit of each V8 isolate (one per pool thread and per dedicated worker)
//!   superseded_mb: 64 # replaced code an isolate may hold before its thread gets a fresh one
//! require_about: true # `ductus validate` fails when an interface doesn't name the systems it connects
//! api:
//!   listen: 127.0.0.1:7700  # the REST API (`/api/v1`); `off` to run without it
//!   tls: { certificate: ductus-api }  # HTTPS (a `certificates:` entry in resources.yaml)
//! retention: 7w       # how long messages are kept when an interface doesn't say (1w, 3w, 7w)
//! quarantined: keep   # quarantined messages past it: keep until resolved, or purge
//! auth:               # sign-in for people (all optional; see `AuthSettings`)
//!   session: { idle: 12h, max: 7d }
//!   password: { min_length: 12 }
//!   lockout: { attempts: 5, window: 15m, for: 15m }
//!   token_sign_in: true
//!   user_tokens: true
//!   ldap: ...         # sign-in with a directory (see `crate::ldap::LdapAuth`)
//! audit:              # the audit log
//!   keep: 6y          # at least 1y
//!   payload_reads: true
//!   payload_read_window: 10m
//! timezone: America/Chicago  # schedules, monitor hours, quiet hours (default: the server's zone)
//! alerts: ...         # where alerts go and when (see `crate::alerts`); may use ${secret:...}
//! owners:             # owners that aren't users
//!   "Lab Systems": { email: lab-systems@hospital.org }
//! doctor:             # connection checks the engine runs by itself
//!   schedule: 6h      # or `off`; the first a minute after start
//!   mode: certificates  # certificates (DNS, TCP, TLS handshake: nothing logs in) | full
//! telemetry:          # metrics pushed with OTLP (see `crate::telemetry`); may use ${secret:...}
//!   otlp: { endpoint: http://localhost:4318, interval: 60s }
//! ```

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::Path;

pub const FILE: &str = "ductus.yaml";

/// `ductus.yaml`: the project's settings, for every interface in it and the engine that runs
/// them: how long messages are kept, the REST API and web UI, how people sign in, the audit log,
/// alerts, and the engine's own connection checks.
///
/// The file sits at the top of the project and is optional: every setting has a default, which
/// `ductus init` writes out for the main ones. Only `alerts:`, `telemetry:` and `cold_stores:` may
/// use the environment's `${NAME}` and `${secret:NAME}`; everything else is read as written.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The port ranges `ductus new interface` picks a free port from for a new interface's
    /// listener (each interface's own port is in its interface.yaml). Set them to the ranges
    /// your firewall team opened, so new interfaces land inside. Default: MLLP `6661-6699`, HTTP
    /// `8080-8099`. Example: `ports: { mllp: 7000-7099 }`.
    #[serde(default)]
    pub ports: PortRanges,
    /// Limits of the JavaScript engine that runs interface code (`heap_mb`, `superseded_mb`).
    /// Default: `heap_mb: 512`, `superseded_mb: 64`.
    #[serde(default)]
    pub isolates: Isolates,
    /// The cache every interface's lookups share, for those whose code says how long an answer may
    /// be used (`db("x").one(sql, params, { cache: "1h" })`). Default: `cache_mb: 64`.
    #[serde(default)]
    pub lookups: Lookups,
    /// Make `ductus validate` fail (not only warn) when an interface doesn't name the application
    /// or vendor on each side in `about:`, so `ductus impact` never misses one. Turn it on once
    /// the existing interfaces are documented, and every new one must be. Default: `false`.
    /// Example: `require_about: true`.
    #[serde(default)]
    pub require_about: bool,
    /// The REST API and the web UI: where they listen, HTTPS, and who may connect. Default:
    /// `127.0.0.1:7700`, plain HTTP, this machine only.
    #[serde(default)]
    pub api: ApiSettings,
    /// The receiving side of the Ductus link (docs/link-protocol.md): where other Ductus engines
    /// connect to send to this engine's interfaces with `source: link`. One port for the whole
    /// engine (each sender names the interface it sends to), always TLS with a certificate on
    /// both sides. Needed only on an engine that receives over a link. Default: none (no link
    /// listener). Example: `link: { listen: 0.0.0.0:7701, tls: { certificate: engine-b, clients:
    /// { ca: site-a-ca } } }`.
    #[serde(default)]
    pub link: Option<LinkSettings>,
    /// Limits every listening port shares: the interfaces' MLLP and HTTP ports, the REST API's and
    /// the link's. Default: `max_connections: 1000`.
    #[serde(default)]
    pub listeners: ListenerSettings,
    /// Where interface code's `fetch()` may send requests: `allow:`, a list of host names
    /// (`lab.example.org`), domains (`*.hie.org`: every name under it), addresses and subnets.
    /// Anything else is refused with an error the message is quarantined with, and so is a
    /// redirect to anything else. `api("name")` calls go to their resources.yaml URL and aren't
    /// checked against it.
    ///
    /// Code can send a message wherever `fetch()` reaches; this makes "where" something the
    /// release's reviewer reads in one place rather than in every interface's code, and stops
    /// code that builds a URL from a message's contents from being sent anywhere a sender
    /// chooses. Link-local addresses (`169.254.0.0/16`, where clouds answer with a server's own
    /// credentials) are refused with or without it. Default: none (any `http`/`https` address but
    /// link-local ones). Example: `fetch: { allow: [lab.example.org, "*.hie.org", 10.20.0.0/16] }`.
    #[serde(default)]
    pub fetch: Option<FetchSettings>,
    /// How long messages are kept, for every interface whose interface.yaml has no `retention`:
    /// `1w`, `3w` or `7w` (or the same in days: `7d`, `21d`, `49d`).
    ///
    /// Only these three, on purpose: each is a set of partitions of the message tables, and old
    /// messages go by dropping a whole partition at once, which costs nothing however busy the
    /// feed (deleting rows one by one would slow the busiest tables). A message is kept at least
    /// its window and is gone within a day (`1w`) or a week (`3w`, `7w`) after it. Messages still
    /// waiting for a destination, and quarantined ones (see `quarantined`), are never deleted:
    /// past the window they move to the held area until they're delivered or resolved.
    ///
    /// Pick the window that covers how far back you look into problems; longer history belongs
    /// in the source system or an archive. Shortening it later deletes messages, so it waits for
    /// `ductus retention confirm <interface>`. Default: `7w`. Example: `retention: 3w`.
    #[serde(default)]
    pub retention: crate::Retention,
    /// What happens to quarantined messages once the retention window has passed, for every
    /// interface whose interface.yaml doesn't say: `keep` them in the held area until someone
    /// resends, corrects or dismisses them, or `purge` them with the rest.
    ///
    /// In most engines unresolved quarantines pile up for years; here they're kept until a
    /// person decides, with no second time limit. Watch them with `ductus retention` and the
    /// `ductus_held_messages` metric. `purge` suits feeds whose senders resend anyway. Default:
    /// `keep`. Example: `quarantined: purge`.
    #[serde(default)]
    pub quarantined: crate::Quarantined,
    /// The archive's windows for interfaces with `archive: true` (1.3.3), and what an
    /// interface's own `archive: { … }` doesn't say: how long payloads stay (`payloads`), how
    /// long their index rows do (`index`, at least as long), and `rules` by message type and
    /// status (an interface's own `rules` replace these). Nothing is archived until an interface
    /// says `archive`. Set it once for the site's record-keeping rule; an interface states its own
    /// only where it differs. Default: everything kept forever. Example: `archive: { payloads: 1y,
    /// index: 7y, rules: [{ status: filtered, payloads: 0 }] }`.
    #[serde(default)]
    pub archive: crate::archive::ArchivePolicy,
    /// The archive's cold tier (1.3.6, the official build): object stores by name, for
    /// `archive.cold.store`. Each is S3 or S3-compatible (`s3: { bucket, region, endpoint,
    /// access_key, secret_key, prefix }`), Azure Blob Storage (`azure: { account, container, key,
    /// endpoint, prefix }`) or a folder such as a mounted NAS share (`folder: { path }`). Every
    /// engine on the database reads cold segments through the stores its own ductus.yaml names,
    /// so give them all the same. May use `${NAME}` and `${secret:NAME}` (keys belong in
    /// secrets). Default: none. Example: `cold_stores: { offsite: { s3: { bucket:
    /// hospital-ductus-archive, region: us-east-2, access_key: "${secret:ARCHIVE_S3_KEY}",
    /// secret_key: "${secret:ARCHIVE_S3_SECRET}" } } }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::cold::ColdStores>"))]
    cold_stores: Option<serde_yaml_ng::Value>,
    /// How people sign in to the web UI and the API: sessions, passwords, lockout, API tokens,
    /// and a directory (Active Directory, OpenLDAP). Local accounts are made with `ductus user`
    /// on the server. Default: local accounts and tokens, with the session and password rules
    /// below.
    #[serde(default)]
    pub auth: AuthSettings,
    /// The audit log of who did what (sign-ins, resends, edits, pauses, account changes, payload
    /// reads): how long it's kept and whether reading a message's payload is logged. Default:
    /// kept 6 years, payload reads logged.
    #[serde(default)]
    pub audit: AuditSettings,
    /// The time zone the engine's wall-clock settings are read in, as an IANA name: schedules'
    /// `cron` (unless a schedule names its own `timezone`), `monitor` hours (`between`) and
    /// deadlines (`active_by`, `from`), the hour-of-week "normal" each destination learns, and
    /// alerts' quiet hours; also the times in notifications and health summaries.
    ///
    /// Set it when the server's own zone isn't the one the site works in: most containers and
    /// many cloud servers run on UTC, and a `cron: "0 6 * * *"` there runs at midnight in
    /// Chicago. The zone database is inside the binary, so Windows and Linux read a name alike,
    /// daylight saving included. Changing it moves the learned hour-of-week normals by the
    /// difference until a few weeks relearn them. Default: the server's zone (what the
    /// operating system says; on Windows, the service account's). Example: `timezone:
    /// America/Chicago`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::TimeZone"))]
    pub timezone: crate::zone::Zone,
    /// Where notifications go and when: a mail server, channels (email lists, chat webhooks), and
    /// rules saying which health states alert, how badly and to whom. The engine judges every
    /// interface and destination every 15 seconds and tells people once, then reminds, and says
    /// when it's fine again.
    ///
    /// May use `${NAME}` and `${secret:NAME}` (as `telemetry` may, and nothing else), read for the environment the
    /// engine runs in (webhook URLs and mail passwords are secrets). Default: no alerts (states
    /// show in the web UI only). Example: `alerts: { channels: { oncall: { email:
    /// oncall@hospital.org } }, rules: [{ when: [error, stalled], severity: critical, to: [oncall]
    /// }] }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::alerts::AlertSettings>"))]
    alerts: Option<serde_yaml_ng::Value>,
    /// Owners that aren't accounts here, by the name interfaces give in `about.owner`, with the
    /// address that reaches them: a team's mailing list (`"Lab Systems": { email:
    /// lab-systems@hospital.org }`). Alert rules with `to: owner` mail it. Owners who are
    /// accounts (best written as their email) need no entry. Default: none.
    #[serde(default)]
    pub owners: std::collections::BTreeMap<String, crate::alerts::OwnerContact>,
    /// Connection checks the engine runs by itself, as `ductus doctor` would: by default every
    /// six hours, only as far as each server's certificate (nothing logs in), so expiring
    /// certificates alert 30, 14 and 7 days ahead. Default: `schedule: 6h`, `mode: certificates`.
    #[serde(default)]
    pub doctor: DoctorSettings,
    /// The engine's care of its own tables in Postgres: whether it runs the maintenance its
    /// measurements call for (`maintenance`), and the hours it may run what locks a table
    /// (`window`). Default: `maintenance: auto`, `window: "01:00-05:00"`. See
    /// docs/operate/database.md.
    #[serde(default)]
    pub database: DatabaseSettings,
    /// The engine's metrics pushed to an observability tool with OTLP (OpenTelemetry's
    /// protocol), besides `GET /api/v1/metrics` that Prometheus scrapes: `otlp: { endpoint,
    /// interval, headers }`. May use `${NAME}` and `${secret:NAME}` (a service's key goes in a
    /// header). Default: none (nothing pushed, no timer). Example: `telemetry: { otlp: {
    /// endpoint: http://localhost:4318 } }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::telemetry::TelemetrySettings>"))]
    telemetry: Option<serde_yaml_ng::Value>,
}

/// `database:` in ductus.yaml: the engine's own tables' maintenance (1.3.2).
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DatabaseSettings {
    /// Who maintains the engine's tables:
    ///
    /// - `auto`: the engine. Every hour it reads Postgres's statistics of its tables and runs what
    ///   they call for, one statement at a time and never while its deliveries are behind: a
    ///   `VACUUM` where autovacuum has fallen behind, an `ANALYZE` where statistics are stale, and
    ///   in the `window`, a `VACUUM FULL` of a partition that is mostly empty space (after a
    ///   shorter retention deleted most of it) and a `REINDEX CONCURRENTLY` of an invalid index.
    ///   Each is logged and recorded in the audit log.
    /// - `report`: a DBA. The engine runs nothing; the Database page, `GET /database` and
    ///   `ductus doctor` show what's needed and the statement to run.
    ///
    /// Either way the engine never touches the server's settings, its backups, or tables and
    /// indexes it didn't make, and never drops an index of its own. Use `report` where a DBA team
    /// runs all maintenance on the server and wants nothing run they didn't schedule. Default:
    /// `auto`. Example: `maintenance: report`.
    #[serde(default)]
    pub maintenance: Maintenance,
    /// The hours (on `timezone`'s clock) the engine may run maintenance that holds a table or
    /// reads it whole: compacting a partition (`VACUUM FULL` holds it for as long as it takes:
    /// seconds for a few hundred MB, minutes for gigabytes) and rebuilding an invalid index.
    /// Vacuums and analyzes that block nothing run any hour. Pick your quietest hours; work
    /// needed for a day without being done opens the `database` alert. Default: `"01:00-05:00"`.
    /// Example: `window: "22:00-04:00"`.
    #[serde(default = "default_database_window")]
    pub window: crate::monitor::Hours,
}

impl Default for DatabaseSettings {
    fn default() -> Self {
        Self { maintenance: Maintenance::default(), window: default_database_window() }
    }
}

fn default_database_window() -> crate::monitor::Hours {
    crate::monitor::Hours::parse("01:00-05:00").expect("a valid window")
}

/// Who maintains the engine's tables (`database.maintenance`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Maintenance {
    /// The engine runs what its measurements call for.
    #[default]
    Auto,
    /// The engine runs nothing and says what's needed.
    Report,
}

impl Maintenance {
    pub fn label(self) -> &'static str {
        match self {
            Maintenance::Auto => "auto",
            Maintenance::Report => "report",
        }
    }
}

/// `doctor:` in ductus.yaml: the engine's own connection checks.
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DoctorSettings {
    /// How often the engine checks its connections: a duration of at least `1m`, or `off`. The
    /// first check is a minute or two after the engine starts (at random, so engines started
    /// together don't check together). Each check takes well under a second for a handful of
    /// servers. Turn it off only if something else watches every certificate the engine
    /// connects to. Default: `6h`. Example: `schedule: 1h`.
    #[serde(default = "default_doctor_schedule", deserialize_with = "off_or_duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::OffOrDuration"))]
    pub schedule: Option<std::time::Duration>,
    /// What a check covers:
    ///
    /// - `certificates`: DNS, TCP and the TLS handshake of every connection with a certificate.
    ///   Nothing logs in, so no service account's log fills up and none is ever locked out.
    /// - `full`: everything `ductus doctor` checks, logins included (databases, SFTP, the
    ///   directory), so a changed password is noticed before a message needs it.
    ///
    /// Use `full` where the servers' owners agree to a login every `schedule`. Default:
    /// `certificates`. Example: `mode: full`.
    #[serde(default)]
    pub mode: DoctorMode,
}

impl Default for DoctorSettings {
    fn default() -> Self {
        Self { schedule: default_doctor_schedule(), mode: DoctorMode::default() }
    }
}

fn default_doctor_schedule() -> Option<std::time::Duration> {
    Some(std::time::Duration::from_secs(6 * 3600))
}

/// What a check covers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum DoctorMode {
    /// DNS, TCP and the TLS handshake of every connection with a certificate: nothing logs in,
    /// so no service account's log fills up and none is locked out.
    #[default]
    Certificates,
    /// Everything `ductus doctor` checks, logins included.
    Full,
}

impl DoctorMode {
    pub fn label(self) -> &'static str {
        match self {
            DoctorMode::Certificates => "certificates",
            DoctorMode::Full => "full",
        }
    }
}

/// `off`, or a duration.
fn off_or_duration<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<std::time::Duration>, D::Error> {
    let text = String::deserialize(d)?;
    if text.trim().eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    crate::config::parse_duration(&text).map(Some).map_err(serde::de::Error::custom)
}

/// The audit log (`audit:` in ductus.yaml).
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AuditSettings {
    /// How long audit rows, and the record of what was done to messages, are kept: at least a
    /// year, in years (`6y`, 365 days each) or any duration (`2190d`). Older rows are deleted
    /// hourly. Six years is the usual HIPAA documentation period; ask your compliance office for
    /// yours. The log is the record of who did what, so it can't be shorter than a year.
    /// Default: `6y`. Example: `keep: 7y`.
    #[serde(default = "default_keep", deserialize_with = "keep_duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Keep"))]
    pub keep: std::time::Duration,
    /// Log who reads a message's payload (in the web UI or through the API), before it's shown:
    /// with patient data, who looked matters as much as who changed. Turn it off only where
    /// messages hold no personal data. Reading needs the `payloads` permission either way.
    /// Default: `true`. Example: `payload_reads: false`.
    #[serde(default = "yes")]
    pub payload_reads: bool,
    /// One person reading the same message again within this long counts as one read, one row
    /// (a page that reloads itself would otherwise write a row each time). `0s` writes a row for
    /// every read. Default: `10m`. Example: `payload_read_window: 0s`.
    #[serde(default = "default_read_window", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub payload_read_window: std::time::Duration,
}

impl Default for AuditSettings {
    fn default() -> Self {
        Self { keep: default_keep(), payload_reads: true, payload_read_window: default_read_window() }
    }
}

/// Six years.
fn default_keep() -> std::time::Duration {
    std::time::Duration::from_secs(6 * 365 * 86_400)
}

fn default_read_window() -> std::time::Duration {
    std::time::Duration::from_secs(10 * 60)
}

/// `6y` (365 days each), or any duration (`2190d`).
pub(crate) fn keep_duration<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<std::time::Duration, D::Error> {
    let text = String::deserialize(d)?;
    let text = text.trim();
    if let Some(years) = text.strip_suffix('y') {
        let years: u64 =
            years.trim().parse().map_err(|_| serde::de::Error::custom(format!("invalid duration `{text}`")))?;
        return Ok(std::time::Duration::from_secs(years * 365 * 86_400));
    }
    crate::config::parse_duration(text).map_err(serde::de::Error::custom)
}

/// Sign-in for people (`auth:` in ductus.yaml).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AuthSettings {
    /// How long a browser session lasts: `idle` (unused) and `max` (in all). Default: 12 hours
    /// idle, 7 days at most.
    #[serde(default)]
    pub session: SessionSettings,
    /// What a local account's password must be (`min_length`). Directory accounts follow the
    /// directory's rules. Default: at least 12 characters.
    #[serde(default)]
    pub password: PasswordSettings,
    /// How many wrong passwords lock a username, and for how long. Default: 5 within 15 minutes
    /// lock it for 15 minutes.
    #[serde(default)]
    pub lockout: LockoutSettings,
    /// Whether the sign-in page also takes an API token instead of a username and password: how
    /// the first people get in before accounts exist. Turn it off once everyone has an account;
    /// `ductus user` on the server always works. Default: `true`. Example: `token_sign_in:
    /// false`.
    #[serde(default = "yes")]
    pub token_sign_in: bool,
    /// Whether people may make API tokens of their own (for scripts, under Account in the web
    /// UI). A person's token can do no more than they can, and stops when their account is
    /// disabled. Turn it off to keep tokens to the ones admins make. Default: `true`. Example:
    /// `user_tokens: false`.
    #[serde(default = "yes")]
    pub user_tokens: bool,
    /// Whether local accounts must have a second factor: a 6-digit code from an authenticator app
    /// (Google Authenticator, Microsoft Authenticator, 1Password, …) after the password, set up
    /// under Account. `optional`: each person chooses; `required`: someone without one is led to
    /// set it up at their next sign-in, and can do nothing else until they have. Directory
    /// accounts keep their directory's controls, and tokens are unaffected. Needs the engine's
    /// `DUCTUS_SECRET_KEY`, which keeps the apps' keys encrypted. Default: `optional`. Example:
    /// `second_factor: required`.
    #[serde(default)]
    pub second_factor: SecondFactor,
    /// Sign-in with a directory (Active Directory, OpenLDAP), beside local accounts: which `ldap:`
    /// entry in resources.yaml, where people are, and which groups give which role. People in
    /// none of the groups can't sign in. Default: local accounts only. Example: `ldap: {
    /// resource: corp-ad, user_base: "OU=Staff,DC=hospital,DC=org", groups: { admin:
    /// "CN=Ductus Admins,OU=Groups,DC=hospital,DC=org" } }`.
    #[serde(default)]
    pub ldap: Option<crate::ldap::LdapAuth>,
}

impl Default for AuthSettings {
    fn default() -> Self {
        Self {
            session: SessionSettings::default(),
            password: PasswordSettings::default(),
            lockout: LockoutSettings::default(),
            token_sign_in: true,
            user_tokens: true,
            second_factor: SecondFactor::default(),
            ldap: None,
        }
    }
}

/// Whether local accounts must have a second factor (`auth.second_factor`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SecondFactor {
    /// Each person chooses.
    #[default]
    Optional,
    /// Everyone with a local account has one: without, a sign-in leads to setting it up.
    Required,
}

fn yes() -> bool {
    true
}

/// How long a browser session lasts.
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SessionSettings {
    /// A session ends after this long with nobody at the screen, and the person signs in again: a
    /// shift, with room to spare, so an analyst isn't signed out mid-task. A page left open refreshes
    /// by itself; that doesn't count. Shorten it where screens are shared or left unlocked; for a
    /// status screen on a wall, make it as long as `max`. No longer than `max`. Default: `12h`. Example: `idle: 30m`.
    #[serde(default = "default_idle", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub idle: std::time::Duration,
    /// A session ends this long after sign-in however much it's used, so a stolen session
    /// cookie doesn't last forever. Default: `7d`. Example: `max: 1d`.
    #[serde(default = "default_max", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub max: std::time::Duration,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self { idle: default_idle(), max: default_max() }
    }
}

fn default_idle() -> std::time::Duration {
    std::time::Duration::from_secs(12 * 3600)
}

fn default_max() -> std::time::Duration {
    std::time::Duration::from_secs(7 * 86_400)
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PasswordSettings {
    /// The shortest password a local account may have, at least 8. Length matters more than
    /// mixing kinds of characters, so there's no rule for those (a few ordinary words together
    /// work well); a password can't contain the username, be one character repeated, be one of
    /// the ~27,000 most common ones (from public breaches), or be little more than a word anyone
    /// here would guess (`words`). Applies to new passwords; existing ones keep working. Default:
    /// `12`. Example: `min_length: 16`.
    #[serde(default = "default_min_length")]
    pub min_length: usize,
    /// Words of your own that a password may not be made of, besides Ductus's (ductus,
    /// hospital, health, clinic, hl7, interface, password, admin, welcome …): your organisation's
    /// name and its short forms, the site, the city, a project's code name. A password that is
    /// one of these words plus digits and symbols (`StMarys2026!`) is refused; one that uses
    /// such a word among others of its own (`st marys tulip lantern`) is fine. Case doesn't
    /// matter. Default: none. Example: `words: [stmarys, smh, riverside]`.
    #[serde(default)]
    pub words: Vec<String>,
}

impl Default for PasswordSettings {
    fn default() -> Self {
        Self { min_length: default_min_length(), words: Vec::new() }
    }
}

fn default_min_length() -> usize {
    12
}

/// Wrong passwords for one username: after `attempts` within `window`, sign-in as that user is
/// refused for `for`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LockoutSettings {
    /// How many wrong passwords for one username, within `window`, lock it, at least 1. It
    /// slows anyone guessing; a person who forgot waits `for`, or an admin unlocks them (`ductus
    /// user unlock`). Directory accounts count here and in the directory. Default: `5`.
    /// Example: `attempts: 10`.
    #[serde(default = "default_attempts")]
    pub attempts: u32,
    /// How far back wrong passwords are counted. Default: `15m`. Example: `window: 1h`.
    #[serde(default = "default_window", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub window: std::time::Duration,
    /// How long a locked username stays locked. Default: `15m`. Example: `for: 30m`.
    #[serde(rename = "for", default = "default_window", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub lock_for: std::time::Duration,
}

impl Default for LockoutSettings {
    fn default() -> Self {
        Self { attempts: default_attempts(), window: default_window(), lock_for: default_window() }
    }
}

fn default_attempts() -> u32 {
    5
}

fn default_window() -> std::time::Duration {
    std::time::Duration::from_secs(15 * 60)
}

/// The REST API the engine serves (`/api/v1`).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ApiSettings {
    /// Where the REST API and the web UI listen, as `host:port`, or `off` to run without them
    /// (then `ductus status --token`, `drain`, `pause` and the web UI can't reach this engine).
    ///
    /// The default listens on this machine only, so opening it to the network is a choice you
    /// make. For people to use the web UI from their own computers, listen on the server's
    /// address (or `0.0.0.0` for all of them) and add `tls` (the UI's sign-in needs HTTPS
    /// anywhere but on the server itself) and `allow`. Every call needs a token or a signed-in
    /// person either way. `ductus run --api-listen` (or `DUCTUS_API_LISTEN`) overrides it for
    /// one engine. Default: `127.0.0.1:7700`. Example: `listen: 0.0.0.0:7700`.
    #[serde(default = "default_api_listen")]
    pub listen: String,
    /// HTTPS only, presenting the `certificate` named here (a `certificates:` entry in
    /// resources.yaml); with `clients`, callers must present a certificate too. Needed for the
    /// web UI anywhere but on the server itself (its sign-in cookie is only sent over HTTPS), and
    /// for tokens not to cross the network readable; the start warns without it when `listen`
    /// isn't this machine only. Default: plain HTTP. Example: `tls: { certificate: ductus-api }`.
    #[serde(default)]
    pub tls: Option<crate::tls::ListenTls>,
    /// Who may connect: addresses, subnets and host names (the operators' and developers'
    /// networks, the monitoring server). Anyone else is disconnected before anything is read.
    /// List `127.0.0.1` too, or commands run on the server itself (`ductus status --token`,
    /// `drain`) are refused. Default: anyone who can reach `listen`. Example: `allow: [127.0.0.1,
    /// 10.1.50.0/24]`.
    #[serde(default)]
    pub allow: Option<crate::allow::Allow>,
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self { listen: default_api_listen(), tls: None, allow: None }
    }
}

/// `fetch:` in ductus.yaml: where interface code's `fetch()` may go.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FetchSettings {
    /// The hosts `fetch()` may reach: names, `*.` and a domain, addresses, subnets. A name matches
    /// the URL's host as written (`lab.example.org`, not its address); an address or subnet
    /// matches a URL with an address, or a name that resolves into it. Required (with `fetch:`).
    /// Example: `allow: [lab.example.org, "*.hie.org", 10.20.0.0/16]`.
    pub allow: Vec<String>,
}

impl FetchSettings {
    /// The list read.
    pub fn destinations(&self) -> Result<crate::allow::Destinations> {
        crate::allow::Destinations::parse(&self.allow)
    }
}

impl Settings {
    /// `fetch.allow` read (None: no list).
    pub fn fetch_destinations(&self) -> Result<Option<crate::allow::Destinations>> {
        self.fetch.as_ref().map(FetchSettings::destinations).transpose()
    }
}

/// `max_connections`' default.
pub const DEFAULT_MAX_CONNECTIONS: usize = 1000;

/// `listeners:` in ductus.yaml: limits each listening port has.
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ListenerSettings {
    /// The most connections each listening port holds at once (each MLLP or HTTP port, the REST
    /// API's, the link's). Past it a new connection is closed before anything is read, and the
    /// log says so once a minute per port.
    ///
    /// Each connection holds a file descriptor and a little memory; without a limit, anyone who
    /// can reach a port could open connections until the engine had no descriptor left to open
    /// a file or a database connection with. A sender keeps one connection or a few open, so the
    /// default leaves plenty of room. Raise it for an HTTP API many clients call at once with
    /// connections kept open; keep the ports' sum under the engine's file limit (the Linux
    /// service's `LimitNOFILE`, 65,536). Default: `1000`. Example: `listeners: {
    /// max_connections: 5000 }`.
    #[serde(default = "default_max_connections")]
    pub max_connections: usize,
}

impl Default for ListenerSettings {
    fn default() -> Self {
        Self { max_connections: DEFAULT_MAX_CONNECTIONS }
    }
}

fn default_max_connections() -> usize {
    DEFAULT_MAX_CONNECTIONS
}

/// `link:` in ductus.yaml: where this engine takes messages from other Ductus engines.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkSettings {
    /// Where the link listens, as `host:port`: one port for every interface with `source: link`
    /// (the sender names the interface), so one firewall rule between two sites covers them all.
    /// Required. Example: `listen: 0.0.0.0:7701`.
    pub listen: String,
    /// The certificate this engine presents (`certificate`, a `certificates:` entry with its key)
    /// and the CA that issues the sending engines' certificates (`clients: { ca }`). Both are
    /// required: a link is always TLS 1.3 with a certificate on each side, and an interface's
    /// `source: { link: { from } }` names which of that CA's engines may send to it. Required.
    /// Example: `tls: { certificate: engine-b, clients: { ca: site-a-ca } }`.
    pub tls: crate::tls::ListenTls,
    /// Who may connect: addresses, subnets and host names (the sending engines' servers). Anyone
    /// else is disconnected before the handshake. Default: anyone who can reach `listen` (the
    /// certificates still decide). Example: `allow: [10.2.0.0/16]`.
    #[serde(default)]
    pub allow: Option<crate::allow::Allow>,
}

impl LinkSettings {
    /// Where to listen, and that the senders must present a certificate.
    pub fn address(&self) -> Result<(String, u16)> {
        if self.tls.clients.is_none() {
            bail!(
                "link.tls needs `clients: {{ ca: <the CA of the sending engines' certificates> }}`: a link always checks the sender's certificate"
            );
        }
        let listen = self.listen.trim();
        match listen.rsplit_once(':').map(|(h, p)| (h.trim_matches(['[', ']']), p.parse::<u16>())) {
            Some((host, Ok(port))) if !host.is_empty() && port > 0 => Ok((host.to_string(), port)),
            _ => bail!("link.listen `{listen}`: write it like 0.0.0.0:7701"),
        }
    }
}

/// Whether `host` is only reachable from this machine (`127.0.0.1`, `::1`, `localhost`).
pub fn loopback(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    }
}

pub const DEFAULT_API_LISTEN: &str = "127.0.0.1:7700";

fn default_api_listen() -> String {
    DEFAULT_API_LISTEN.into()
}

impl ApiSettings {
    /// Where to listen, or `None` when it's `off`. `override_` (a command-line option) wins.
    pub fn address(&self, override_: Option<&str>) -> Result<Option<(String, u16)>> {
        let listen = override_.unwrap_or(&self.listen).trim();
        if listen.eq_ignore_ascii_case("off") {
            return Ok(None);
        }
        match listen.rsplit_once(':').map(|(h, p)| (h.trim_matches(['[', ']']), p.parse::<u16>())) {
            Some((host, Ok(port))) if !host.is_empty() && port > 0 => Ok(Some((host.to_string(), port))),
            _ => bail!("api.listen `{listen}`: write it like 127.0.0.1:7700 (or `off`)"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Isolates {
    /// The memory limit, in MB, of each isolate: one copy of the JavaScript engine (V8) that runs
    /// interface code. At least `64`.
    ///
    /// Every thread of the shared pool has an isolate (one thread per CPU core, or `--threads`),
    /// and so does every worker of an `isolation: dedicated` interface, so the code can use up
    /// to about `heap_mb` × (threads + dedicated workers) in all: size the server with that.
    /// Code that fills its isolate is stopped, its message quarantined and its interface stopped
    /// until a restart; the engine and every other interface keep running. In the shared pool
    /// the limit is shared by every interface on the thread, so the one that runs out isn't
    /// always the one that filled it (a cache in another interface that only grows).
    ///
    /// Raise it for code that holds a lot on purpose (a large lookup table loaded once), or give
    /// that interface `isolation: dedicated`; lower it on a small server with many cores.
    /// Default: `512`. Example: `isolates: { heap_mb: 1024 }`.
    #[serde(default = "default_heap_mb")]
    pub heap_mb: usize,
    /// How much replaced code, in MB, an isolate may hold before the engine gives its thread a
    /// fresh one. A deploy or reload in place loads an interface's new code beside the old, and the
    /// JavaScript engine keeps every version it loaded until its isolate ends: about 14 KB plus 16
    /// times the size of the files, per version (measured). The engine counts what each deploy
    /// replaces, and once a thread's count passes this, it makes a new thread beside it, loads
    /// every interface of the old one there, and moves them over one at a time, between messages;
    /// the old thread and its memory are then gone. So an engine deployed to many times a day stays
    /// the same size without a restart.
    ///
    /// A move resets the module-level state of every interface on that thread (a cache, a
    /// counter), as a restart does; each interface pauses only while it moves (the message in
    /// hand finishes first). It happens only after a deploy, never on a timer. Raise it to move
    /// less often on a server with memory to spare; lower it on a small one. A fraction is
    /// allowed. Default: `64`. Example: `isolates: { superseded_mb: 128 }`.
    #[serde(default = "default_superseded_mb")]
    pub superseded_mb: f64,
}

impl Default for Isolates {
    fn default() -> Self {
        Self { heap_mb: default_heap_mb(), superseded_mb: default_superseded_mb() }
    }
}

fn default_heap_mb() -> usize {
    512
}

fn default_superseded_mb() -> f64 {
    64.0
}

impl Isolates {
    /// `superseded_mb` in bytes.
    pub fn superseded_bytes(&self) -> usize {
        (self.superseded_mb * 1024.0 * 1024.0) as usize
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Lookups {
    /// The most memory, in MB, the engine keeps lookups' answers in. Past it, those used longest
    /// ago go first, and are asked for again when next needed; an answer over 1 MB is never kept.
    /// It is memory of the engine's process, beside the isolates' heaps, used only as answers come
    /// in: a project whose code never says `cache` uses none. Count on up to half as much again for
    /// the process (a full cache of 64 MB of small answers took 95 MB).
    ///
    /// The default holds about 200,000 rows of a provider's id and number. Raise it when a busy
    /// feed's answers are asked for again before their time is up (the resource's `kept` stays low
    /// against its calls); `0` keeps nothing, so every lookup is asked. Default: `64`. Example:
    /// `lookups: { cache_mb: 256 }`.
    #[serde(default = "default_cache_mb")]
    pub cache_mb: usize,
}

impl Default for Lookups {
    fn default() -> Self {
        Self { cache_mb: default_cache_mb() }
    }
}

fn default_cache_mb() -> usize {
    64
}

impl Lookups {
    pub fn cache_bytes(&self) -> usize {
        self.cache_mb.saturating_mul(1 << 20)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PortRanges {
    /// The range a new MLLP interface's port is picked from, as `first-last`. Default:
    /// `6661-6699`. Example: `mllp: 7000-7099`.
    #[serde(default = "default_mllp")]
    pub mllp: PortRange,
    /// The range a new HTTP interface's port is picked from, as `first-last` (HTTP interfaces can
    /// also share one port). Default: `8080-8099`. Example: `http: 9080-9099`.
    #[serde(default = "default_http")]
    pub http: PortRange,
}

impl Default for PortRanges {
    fn default() -> Self {
        Self { mllp: default_mllp(), http: default_http() }
    }
}

fn default_mllp() -> PortRange {
    PortRange { first: 6661, last: 6699 }
}

fn default_http() -> PortRange {
    PortRange { first: 8080, last: 8099 }
}

/// Inclusive, written `6661-6699`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    pub first: u16,
    pub last: u16,
}

impl std::fmt::Display for PortRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.first, self.last)
    }
}

impl<'de> Deserialize<'de> for PortRange {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let parsed = text.split_once('-').and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)));
        match parsed {
            Some((first, last)) if first <= last && first > 0 => Ok(Self { first, last }),
            _ => Err(serde::de::Error::custom(format!("port range `{text}`: write it like 6661-6699"))),
        }
    }
}

impl Settings {
    /// `<root>/ductus.yaml`, or the defaults if there's none.
    pub fn load(root: &Path) -> Result<Self> {
        let file = root.join(FILE);
        if !file.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        Self::from_text(root, Some(&text))
    }

    /// `load`, from the file's text read already (`ProjectFiles`; None: the project has none).
    pub fn from_text(root: &Path, text: Option<&str>) -> Result<Self> {
        let file = root.join(FILE);
        let Some(text) = text else { return Ok(Self::default()) };
        // `${...}` references (alerts only) must not break the YAML: parsed protected.
        let value = crate::yaml::parse(text).with_context(|| format!("parsing {}", file.display()))?;
        if value.is_null() {
            return Ok(Self::default());
        }
        let settings: Self = crate::yaml::from_value(value).with_context(|| format!("in {}", file.display()))?;
        use crate::yaml::at;
        let in_file = || format!("in {}", file.display());
        at(&["api", "listen"], settings.api.address(None).with_context(in_file))?;
        if let Some(allow) = &settings.api.allow {
            at(&["api", "allow"], allow.rules().with_context(|| format!("in {}: api.allow", file.display())))?;
        }
        let refuse = |key: &[&str], text: &str| -> Result<Self> {
            Err(crate::yaml::Located::rule(key, format!("in {}: {text}", file.display())).into())
        };
        if let Some(fetch) = &settings.fetch
            && let Err(e) = fetch.destinations()
        {
            return refuse(&["fetch", "allow"], &format!("{e:#}"));
        }
        if settings.listeners.max_connections == 0 {
            return refuse(
                &["listeners", "max_connections"],
                "listeners.max_connections must be at least 1 (0 would refuse every sender)",
            );
        }
        if settings.isolates.heap_mb < 64 {
            return refuse(
                &["isolates", "heap_mb"],
                "isolates.heap_mb must be at least 64 (the SDK alone needs a few MB)",
            );
        }
        if !(settings.isolates.superseded_mb > 0.0 && settings.isolates.superseded_mb.is_finite()) {
            return refuse(
                &["isolates", "superseded_mb"],
                "isolates.superseded_mb must be above 0 (how many MB of replaced code an isolate may hold; default 64)",
            );
        }
        at(&["auth"], settings.auth.check().with_context(in_file))?;
        if settings.audit.keep < std::time::Duration::from_secs(365 * 86_400) {
            return refuse(
                &["audit", "keep"],
                "audit.keep must be at least a year (`1y`): the log is the record of who did what",
            );
        }
        if settings.doctor.schedule.is_some_and(|s| s < std::time::Duration::from_secs(60)) {
            return refuse(&["doctor", "schedule"], "doctor.schedule must be at least 1m (or `off`)");
        }
        let archive = crate::archive::Windows::resolve(None, &settings.archive);
        if let Some(problem) = archive.problems().into_iter().next() {
            return refuse(&["archive"], &problem);
        }
        if let Some(cold) = &settings.archive.cold
            && let Some(problem) = cold.problems(&archive).into_iter().next()
        {
            return refuse(&["archive", "cold"], &problem);
        }
        Ok(settings)
    }

    /// The alerts, with the environment's variables and secrets filled in and checked; `None`
    /// when ductus.yaml has no `alerts:`.
    pub fn alerts(&self, env: &crate::Environment) -> Result<Option<crate::alerts::AlertSettings>> {
        let Some(raw) = &self.alerts else { return Ok(None) };
        let mut value = raw.clone();
        crate::yaml::substitute(env, &mut value).with_context(|| format!("in {FILE}: alerts"))?;
        let mut alerts: crate::alerts::AlertSettings = crate::yaml::from_value(value)
            .map_err(|e| crate::yaml::under(&["alerts"], e))
            .with_context(|| format!("in {FILE}: alerts"))?;
        crate::yaml::at(&["alerts"], alerts.check().with_context(|| format!("in {FILE}")))?;
        alerts.zone = self.timezone;
        Ok(Some(alerts))
    }

    /// `cold_stores:`, with the environment's variables and secrets filled in and checked; none
    /// when ductus.yaml has none.
    pub fn cold_stores(&self, env: &crate::Environment) -> Result<crate::cold::ColdStores> {
        let Some(raw) = &self.cold_stores else { return Ok(Default::default()) };
        let mut value = raw.clone();
        crate::yaml::substitute(env, &mut value).with_context(|| format!("in {FILE}: cold_stores"))?;
        let stores: crate::cold::ColdStores = crate::yaml::from_value(value)
            .map_err(|e| crate::yaml::under(&["cold_stores"], e))
            .with_context(|| format!("in {FILE}: cold_stores"))?;
        if let Some(problem) = crate::cold::problems(&stores).into_iter().next() {
            return Err(crate::yaml::Located::rule(&["cold_stores"], format!("in {FILE}: {problem}")).into());
        }
        Ok(stores)
    }

    /// Whether ductus.yaml names cold stores (without reading their secrets).
    pub fn has_cold_stores(&self) -> bool {
        self.cold_stores.is_some()
    }

    /// `telemetry:`, with the environment's variables and secrets filled in and checked; the
    /// defaults (nothing pushed) when ductus.yaml has none.
    pub fn telemetry(&self, env: &crate::Environment) -> Result<crate::telemetry::TelemetrySettings> {
        let Some(raw) = &self.telemetry else { return Ok(Default::default()) };
        let mut value = raw.clone();
        crate::yaml::substitute(env, &mut value).with_context(|| format!("in {FILE}: telemetry"))?;
        let telemetry: crate::telemetry::TelemetrySettings = crate::yaml::from_value(value)
            .map_err(|e| crate::yaml::under(&["telemetry"], e))
            .with_context(|| format!("in {FILE}: telemetry"))?;
        crate::yaml::at(&["telemetry"], telemetry.check().with_context(|| format!("in {FILE}: telemetry")))?;
        Ok(telemetry)
    }
}

impl AuthSettings {
    fn check(&self) -> Result<()> {
        if self.session.idle.is_zero() || self.session.max < self.session.idle {
            bail!("auth.session: `idle` must be above zero and no longer than `max`");
        }
        if self.password.min_length < crate::password::MIN_LENGTH_FLOOR {
            bail!("auth.password.min_length must be at least {}", crate::password::MIN_LENGTH_FLOOR);
        }
        if let Some(short) = self.password.words.iter().find(|w| w.trim().chars().count() < 3) {
            bail!("auth.password.words: `{short}` is too short to refuse passwords by (3 letters at least)");
        }
        if self.lockout.attempts == 0 {
            bail!("auth.lockout.attempts must be at least 1");
        }
        if let Some(ldap) = &self.ldap {
            ldap.check().context("auth.ldap")?;
        }
        Ok(())
    }
}

/// The project's environments: the files in `environments/`, or just `dev` if there are none.
pub fn environments(root: &Path) -> Result<Vec<String>> {
    let dir = root.join("environments");
    if !dir.is_dir() {
        return Ok(vec!["dev".into()]);
    }
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| {
            let path = e.ok()?.path();
            if path.extension()? != "yaml" {
                return None;
            }
            Some(path.file_stem()?.to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    if names.is_empty() {
        bail!("{} has no <env>.yaml files", dir.display());
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_port_ranges_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!((s.ports.mllp.to_string(), s.ports.http.to_string()), ("6661-6699".into(), "8080-8099".into()));

        std::fs::write(dir.path().join(FILE), "ports:\n  mllp: 7000 - 7010\n").unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!((s.ports.mllp, s.ports.http), (PortRange { first: 7000, last: 7010 }, default_http()));

        std::fs::write(dir.path().join(FILE), "ports:\n  http: 9000-8000\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("write it like 6661-6699"), "{err}");
    }

    #[test]
    fn loads_the_listeners_connection_limit() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().listeners.max_connections, 1000, "the default");
        std::fs::write(dir.path().join(FILE), "listeners: { max_connections: 5000 }\n").unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().listeners.max_connections, 5000);
        std::fs::write(dir.path().join(FILE), "listeners: { max_connections: 0 }\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("at least 1"), "{err}");
    }

    #[test]
    fn loads_where_fetch_may_go() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Settings::load(dir.path()).unwrap().fetch.is_none(), "the default: no list");
        std::fs::write(dir.path().join(FILE), "fetch: { allow: [lab.example.org, \"*.hie.org\"] }\n").unwrap();
        let d = Settings::load(dir.path()).unwrap().fetch.unwrap().destinations().unwrap();
        assert!(d.names_host("x.hie.org"));
        std::fs::write(dir.path().join(FILE), "fetch: { allow: [] }\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("reach nothing"), "{err}");
    }

    #[test]
    fn loads_the_isolate_heap_limit() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().isolates.heap_mb, 512);
        assert!(!Settings::load(dir.path()).unwrap().require_about);
        std::fs::write(dir.path().join(FILE), "isolates: { heap_mb: 2048 }\nrequire_about: true\n").unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!((s.isolates.heap_mb, s.require_about), (2048, true));
        assert_eq!(s.retention.days(), 49, "the default");
        assert_eq!(s.quarantined, crate::Quarantined::Keep, "the default");
        std::fs::write(dir.path().join(FILE), "retention: 3w\nquarantined: purge\n").unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!((s.retention.days(), s.quarantined), (21, crate::Quarantined::Purge));
        std::fs::write(dir.path().join(FILE), "isolates: { heap_mb: 8 }\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("at least 64"), "{err}");
    }

    #[test]
    fn loads_the_sites_time_zone() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().timezone, crate::zone::Zone::Server, "the default");
        std::fs::write(dir.path().join(FILE), "timezone: America/Chicago\n").unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().timezone.to_string(), "America/Chicago");
        std::fs::write(dir.path().join(FILE), "timezone: america/chicago\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("unknown time zone `america/chicago`: did you mean `America/Chicago`?"), "{err}");
    }

    #[test]
    fn loads_the_superseded_code_budget() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().isolates.superseded_bytes(), 64 << 20);
        std::fs::write(dir.path().join(FILE), "isolates: { superseded_mb: 0.5 }\n").unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().isolates.superseded_bytes(), 512 << 10, "a fraction");
        std::fs::write(dir.path().join(FILE), "isolates: { superseded_mb: 0 }\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("superseded_mb must be above 0"), "{err}");
    }

    #[test]
    fn reads_where_the_api_listens() {
        let dir = tempfile::tempdir().unwrap();
        let api = Settings::load(dir.path()).unwrap().api;
        assert_eq!(api.address(None).unwrap(), Some(("127.0.0.1".into(), 7700)));
        assert_eq!(api.address(Some("0.0.0.0:9000")).unwrap(), Some(("0.0.0.0".into(), 9000)));
        assert_eq!(api.address(Some("[::1]:9000")).unwrap(), Some(("::1".into(), 9000)));
        assert_eq!(api.address(Some("OFF")).unwrap(), None);
        std::fs::write(
            dir.path().join(FILE),
            "api: { listen: off }
",
        )
        .unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().api.address(None).unwrap(), None);
        std::fs::write(
            dir.path().join(FILE),
            "api: { listen: localhost }
",
        )
        .unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("write it like 127.0.0.1:7700"), "{err}");

        std::fs::write(dir.path().join(FILE), "api: { listen: '0.0.0.0:7700', tls: { certificate: ductus-api } }\n")
            .unwrap();
        let api = Settings::load(dir.path()).unwrap().api;
        assert_eq!(api.tls.map(|t| t.certificate).as_deref(), Some("ductus-api"));
        std::fs::write(dir.path().join(FILE), "api: { listen: '0.0.0.0:7700', allow: [127.0.0.1, 10.1.0.0/16] }\n")
            .unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().api.allow.unwrap().summary(), "127.0.0.1, 10.1.0.0/16");
        std::fs::write(dir.path().join(FILE), "api: { allow: [10.1.0.0/40] }\n").unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("api.allow") && err.contains("prefix"), "{err}");
        assert!(loopback("127.0.0.1") && loopback("::1") && loopback("LOCALHOST"));
        assert!(!loopback("0.0.0.0") && !loopback("10.1.2.3") && !loopback("engine.hospital.org"));
    }

    #[test]
    fn auth_has_safe_defaults_and_checks_itself() {
        let dir = tempfile::tempdir().unwrap();
        let a = Settings::load(dir.path()).unwrap().auth;
        assert_eq!((a.session.idle.as_secs(), a.session.max.as_secs()), (12 * 3600, 7 * 86_400));
        assert_eq!((a.password.min_length, a.lockout.attempts, a.lockout.lock_for.as_secs()), (12, 5, 900));
        assert!(a.token_sign_in && a.user_tokens);
        std::fs::write(
            dir.path().join(FILE),
            "auth: { session: { idle: 1h, max: 2d }, lockout: { attempts: 3, for: 1m }, token_sign_in: false }
",
        )
        .unwrap();
        let a = Settings::load(dir.path()).unwrap().auth;
        assert_eq!((a.session.idle.as_secs(), a.lockout.attempts, a.lockout.lock_for.as_secs()), (3600, 3, 60));
        assert!(!a.token_sign_in);
        for bad in ["auth: { session: { idle: 2d, max: 1d } }", "auth: { password: { min_length: 4 } }"] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert!(Settings::load(dir.path()).is_err(), "{bad}");
        }
        assert!(a.ldap.is_none());
    }

    #[test]
    fn directory_sign_in_is_read_from_auth() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            "auth:\n  ldap:\n    resource: corp\n    user_base: ou=people,dc=example,dc=org\n    user_filter: (uid={username})\n    groups:\n      admin: cn=admins,ou=groups,dc=example,dc=org\n    nested: true\n    refresh: 5m\n",
        )
        .unwrap();
        let l = Settings::load(dir.path()).unwrap().auth.ldap.unwrap();
        assert_eq!((l.resource.as_str(), l.filter_for("anna").as_str()), ("corp", "(uid=anna)"));
        assert_eq!((l.nested, l.refresh.as_secs(), l.groups.admin.len()), (true, 300, 1));
        std::fs::write(
            dir.path().join(FILE),
            "auth:\n  ldap:\n    resource: corp\n    user_base: dc=x\n    groups: {}\n",
        )
        .unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap_err());
        assert!(err.contains("auth.ldap") && err.contains("at least one group"), "{err}");
    }

    #[test]
    fn the_audit_log_is_kept_six_years_unless_told_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let a = Settings::load(dir.path()).unwrap().audit;
        assert_eq!((a.keep.as_secs() / 86_400, a.payload_reads, a.payload_read_window.as_secs()), (2190, true, 600));
        std::fs::write(dir.path().join(FILE), "audit: { keep: 7y, payload_reads: false, payload_read_window: 0s }")
            .unwrap();
        let a = Settings::load(dir.path()).unwrap().audit;
        assert_eq!((a.keep.as_secs() / 86_400, a.payload_reads, a.payload_read_window.as_secs()), (2555, false, 0));
        std::fs::write(dir.path().join(FILE), "audit: { keep: 400d }").unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().audit.keep.as_secs() / 86_400, 400);
        for bad in ["audit: { keep: 90d }", "audit: { keep: 6months }", "audit: { keep: y }"] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert!(Settings::load(dir.path()).is_err(), "{bad}");
        }
    }

    #[test]
    fn alerts_are_read_per_environment() {
        let dir = tempfile::tempdir().unwrap();
        let env = crate::Environment::with_variables("prod", &[("HOOK", "https://hooks.example.org/x"), ("HB", "300")]);
        assert!(Settings::load(dir.path()).unwrap().alerts(&env).unwrap().is_none());
        std::fs::write(
            dir.path().join(FILE),
            "alerts:\n  channels: { chat: { webhook: { url: ${HOOK}, format: teams } } }\n  rules: [{ when: [error], severity: critical, to: [chat] }]\nowners:\n  Lab: { email: lab@example.org }\n",
        )
        .unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!(s.owners["Lab"].email, ["lab@example.org"]);
        let a = s.alerts(&env).unwrap().unwrap();
        assert_eq!(a.channels["chat"].webhook.as_ref().unwrap().url, "https://hooks.example.org/x");
        let err = format!("{:#}", s.alerts(&crate::Environment::with_variables("dev", &[])).unwrap_err());
        assert!(err.contains("missing in environment `dev`: HOOK"), "{err}");
        std::fs::write(
            dir.path().join(FILE),
            "alerts:\n  rules: [{ when: [error], severity: critical, to: [nope] }]\n",
        )
        .unwrap();
        let err = format!("{:#}", Settings::load(dir.path()).unwrap().alerts(&env).unwrap_err());
        assert!(err.contains("no channel named `nope`"), "{err}");
    }

    #[test]
    fn telemetry_is_off_unless_set_and_reads_its_secrets_per_environment() {
        let dir = tempfile::tempdir().unwrap();
        let env = crate::Environment::with_variables("prod", &[("KEY", "abc123")]);
        assert!(Settings::load(dir.path()).unwrap().telemetry(&env).unwrap().otlp.is_none());
        std::fs::write(
            dir.path().join(FILE),
            "telemetry:\n  otlp: { endpoint: 'https://o.example.com/otlp', interval: 15s, headers: { x-key: ${KEY} } }\n",
        )
        .unwrap();
        let s = Settings::load(dir.path()).unwrap();
        let o = s.telemetry(&env).unwrap().otlp.unwrap();
        assert_eq!((o.url(), o.interval.as_secs()), ("https://o.example.com/otlp/v1/metrics".into(), 15));
        assert_eq!(o.headers["x-key"], "abc123");
        let err = format!("{:#}", s.telemetry(&crate::Environment::with_variables("dev", &[])).unwrap_err());
        assert!(err.contains("missing in environment `dev`: KEY"), "{err}");
        for (bad, says) in [
            ("telemetry: { otlp: { endpoint: 'http://x:4318', interval: 0s } }", "at least 1s"),
            ("telemetry: { otlp: { interval: 1m } }", "endpoint"),
            ("telemetry: { otlp: { endpoint: 'http://x:4318', every: 1m } }", "every"),
        ] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            let err = format!("{:#}", Settings::load(dir.path()).unwrap().telemetry(&env).unwrap_err());
            assert!(err.contains(says), "{bad}: {err}");
        }
    }

    #[test]
    fn the_doctor_checks_certificates_every_six_hours_unless_told_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let d = Settings::load(dir.path()).unwrap().doctor;
        assert_eq!((d.schedule.map(|s| s.as_secs()), d.mode), (Some(6 * 3600), DoctorMode::Certificates));
        std::fs::write(dir.path().join(FILE), "doctor: { schedule: 30m, mode: full }").unwrap();
        let d = Settings::load(dir.path()).unwrap().doctor;
        assert_eq!((d.schedule.map(|s| s.as_secs()), d.mode), (Some(1800), DoctorMode::Full));
        std::fs::write(dir.path().join(FILE), "doctor: { schedule: off }").unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap().doctor.schedule, None);
        for bad in ["doctor: { schedule: 10s }", "doctor: { mode: logins }", "doctor: { schedule: sometimes }"] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert!(Settings::load(dir.path()).is_err(), "{bad}");
        }
    }

    #[test]
    fn lists_environments() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(environments(dir.path()).unwrap(), ["dev"]);
        std::fs::create_dir(dir.path().join("environments")).unwrap();
        for f in ["prod.yaml", "dev.yaml", "notes.txt"] {
            std::fs::write(dir.path().join("environments").join(f), "").unwrap();
        }
        assert_eq!(environments(dir.path()).unwrap(), ["dev", "prod"]);
    }
}
