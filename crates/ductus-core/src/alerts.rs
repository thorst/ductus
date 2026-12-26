//! Alerts (`alerts:` in ductus.yaml): where notifications go (an SMTP server, email and webhook
//! channels), which health states send them to whom (rules), and how an alert lives. It **fires**
//! when a state turns bad, **escalates** when it gets worse (a higher severity), **reminds** every
//! `repeat` while nobody acknowledges it, and **recovers** once it has been fine for `settle`
//! (going bad again before that reopens the same alert: flap damping). Getting better without
//! being fine (stalled → behind) changes the alert quietly.
//!
//! ```yaml
//! alerts:
//!   smtp: { host: smtp.hospital.org, port: 587, tls: starttls, username: ductus,
//!           password: "${secret:SMTP_PASSWORD}", from: ductus@hospital.org,
//!           ca: hospital-ca }   # optional, as `certificate:` (mTLS): `certificates:` names in resources.yaml
//!   sms: { twilio: { account: "${TWILIO_ACCOUNT}", token: "${secret:TWILIO_TOKEN}", from: "+15550100" } }
//!        # or { sns: { region: us-east-1, access_key: "${AWS_KEY}", secret_key: "${secret:AWS_SECRET}" } }
//!   channels:                                # teams' lists and chats: who alerts go to
//!     oncall: { email: [interfaces-oncall@hospital.org] }
//!     chat:   { webhook: { url: "${secret:CHAT_WEBHOOK}", format: slack } }   # slack | teams | json
//!     pager:  { pagerduty: { routing_key: "${secret:PAGERDUTY_KEY}" } }       # opens and resolves incidents
//!     phones: { sms: ["+15551234567"] }                                       # needs `sms:` below
//!   rules:                                   # first match wins
//!     - { when: [error, stalled, stopped, hung], severity: critical, to: [oncall, chat] }
//!     - { when: [behind, fallback, silent, missed, keyless, hotspot], severity: warning, to: [chat] }
//!     # `owner` in `to:` also mails whoever owns the interface (optional; teams usually suffice)
//!   repeat: 4h          # remind while still bad and not acknowledged (0 = never)
//!   recovery: true      # say when it's fine again
//!   settle: 2m          # fine for this long before it counts as recovered
//!   quiet: { between: "22:00-06:00", severities: [warning] }   # wait until morning
//!   heartbeat: { url: "${secret:HEARTBEAT_URL}", every: 5m }   # a dead-man's switch
//!   keep: 1y            # alert history
//!   certificates: { warn_before: [30d, 14d, 7d] }   # a `certificate` alert's steps (and expired)
//! owners:               # owners that aren't users (a team's mailing list)
//!   "Lab Systems": { email: lab-systems@hospital.org }
//! ```
//!
//! This section of ductus.yaml may use `${NAME}` and `${secret:NAME}`: it is read per environment
//! (`Settings::alerts`). Everything here is pure; the engine (`ductus-runtime`'s `alerts.rs`)
//! feeds it the health states and stores what it decides.

use crate::monitor::{Hours, InterfaceState, State};
use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

/// A rule's recipient meaning "whoever owns the interface (or the destination)".
pub const OWNER: &str = "owner";

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertSettings {
    /// The mail server that email channels (and owners' email) go through. Needed only for
    /// email; webhooks need none. Default: none. Example: `smtp: { host: smtp.hospital.org,
    /// from: ductus@hospital.org }`.
    #[serde(default)]
    pub smtp: Option<Smtp>,
    /// The service that sends text messages, for channels with `sms:`: Twilio or AWS SNS (one of
    /// them). Default: none. Example: `sms: { twilio: { account: ${TWILIO_ACCOUNT}, token:
    /// "${secret:TWILIO_TOKEN}", from: "+15550100" } }`.
    #[serde(default)]
    pub sms: Option<Sms>,
    /// Where alerts can go, by a name rules use in `to:`: each an email list, a chat webhook, a
    /// PagerDuty service, phone numbers to text, or several of them. Send to teams (a mailing list, a chat channel) rather than to one person: people
    /// change and sleep; a team's list doesn't. `ductus alerts test <channel>` sends a test from
    /// the command line, no engine needed. Default: none. Example: `channels: { oncall: { email:
    /// interfaces-oncall@hospital.org }, chat: { webhook: { url: "${secret:CHAT_WEBHOOK}", format:
    /// teams } } }`.
    #[serde(default)]
    pub channels: BTreeMap<String, Channel>,
    /// Which health states alert, how badly, and to whom. Each state is matched by the first
    /// rule that names it; a state no rule names doesn't alert (`ductus validate` says which).
    /// Default: none (nothing alerts). Example: `rules: [{ when: [error, stalled, stopped, hung],
    /// severity: critical, to: [oncall, chat] }, { when: [behind, fallback, silent, missed, keyless, hotspot, certificate],
    /// severity: warning, to: [chat] }]`.
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// While an alert stays open and nobody has acknowledged it, remind its recipients this
    /// often; `0` never reminds. Acknowledging (on the Alerts page) stops reminders until it gets
    /// worse or recovers. Keep it long where a channel pages someone. Default: `4h`. Example:
    /// `repeat: 1h`.
    #[serde(default = "default_repeat", deserialize_with = "zero_or_duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::ZeroOrDuration"))]
    pub repeat: Duration,
    /// Tell the people who heard about an alert when it's fine again (after `settle`), so they
    /// can stand down. Default: `true`. Example: `recovery: false`.
    #[serde(default = "yes")]
    pub recovery: bool,
    /// How long a state must be fine before its alert counts as over. Bad again sooner, and the
    /// same alert goes on: a receiver flapping up and down is one alert, not dozens. `0` ends it
    /// at once. Default: `2m`. Example: `settle: 10m`.
    #[serde(default = "default_settle", deserialize_with = "zero_or_duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::ZeroOrDuration"))]
    pub settle: Duration,
    /// Hours when notifications of some severities wait until morning (warnings, overnight). A
    /// warning that comes and goes in the night is never sent, only kept in the history; one
    /// that turns critical goes at once. Default: none. Example: `quiet: { between:
    /// "22:00-06:00", severities: [warning] }`.
    #[serde(default)]
    pub quiet: Option<Quiet>,
    /// A URL the engine calls every `every` while it runs, for a service elsewhere that raises
    /// its own alarm when the calls stop (healthchecks.io, Better Stack, Uptime Kuma, a
    /// monitoring tool's push check). An engine that is down, or can't reach its database, can't
    /// send alerts itself: this is how anyone hears about it. Set it in production. Default:
    /// none. Example: `heartbeat: { url: "${secret:HEARTBEAT_URL}", every: 5m }`.
    #[serde(default)]
    pub heartbeat: Option<Heartbeat>,
    /// How long alerts' history (what fired, who was told, who acknowledged) is kept, in years
    /// (`1y`) or any duration. Default: `1y`. Example: `keep: 2y`.
    #[serde(default = "default_keep", deserialize_with = "crate::settings::keep_duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Keep"))]
    pub keep: Duration,
    /// When an expiring certificate alerts (`certificate` in a rule): the steps before expiry.
    /// Default: 30, 14 and 7 days.
    #[serde(default)]
    pub certificates: CertificateSettings,
    /// ductus.yaml's `timezone` (not written here: `Settings::alerts` sets it), which `quiet`
    /// hours are read in.
    #[serde(skip)]
    #[cfg_attr(test, schemars(skip))]
    pub zone: crate::zone::Zone,
}

/// `alerts.certificates`: how long before expiry a `certificate` alert fires (the first step)
/// and escalates (each later one); an expired certificate is always critical.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CertificateSettings {
    /// How long before a certificate expires its alert is told, in whole days: it fires at the
    /// first step (with the rule's severity) and is told again at each later one, then as
    /// critical once expired. No reminders between steps: the steps are the reminders. Counted
    /// from the earliest expiry in the certificate's chain. Pick the first step to leave time for
    /// your slowest renewal (a vendor's CA, a change board). Default: `[30d, 14d, 7d]`. Example:
    /// `warn_before: [45d, 14d, 3d]`.
    #[serde(default = "default_warn_before", deserialize_with = "durations")]
    #[cfg_attr(test, schemars(with = "Vec<crate::schema::shapes::Duration>"))]
    pub warn_before: Vec<Duration>,
}

impl CertificateSettings {
    /// The steps as whole days, longest first (validated: each a whole number of days).
    pub fn warn_days(&self) -> Vec<u32> {
        self.warn_before.iter().map(|d| (d.as_secs() / 86_400) as u32).collect()
    }
}

impl Default for CertificateSettings {
    fn default() -> Self {
        Self { warn_before: default_warn_before() }
    }
}

fn default_warn_before() -> Vec<Duration> {
    [30, 14, 7].map(|d| Duration::from_secs(d * 86_400)).to_vec()
}

fn durations<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Duration>, D::Error> {
    Vec::<String>::deserialize(d)?
        .iter()
        .map(|t| crate::config::parse_duration(t).map_err(serde::de::Error::custom))
        .collect()
}

fn default_repeat() -> Duration {
    Duration::from_secs(4 * 3600)
}

fn default_settle() -> Duration {
    Duration::from_secs(120)
}

fn default_keep() -> Duration {
    Duration::from_secs(365 * 86_400)
}

fn yes() -> bool {
    true
}

/// `0` (off), or a duration. A bare `0` is a number in YAML, so numbers are read too.
fn zero_or_duration<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Duration, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Number(u64),
        Text(String),
    }
    let text = match Written::deserialize(d)? {
        Written::Number(0) => return Ok(Duration::ZERO),
        Written::Number(n) => {
            return Err(serde::de::Error::custom(format!(
                "`{n}`: write a duration with its unit (90s, 15m, 4h), or 0 for never"
            )));
        }
        Written::Text(text) => text,
    };
    if text.trim() == "0" {
        return Ok(Duration::ZERO);
    }
    crate::config::parse_duration(&text).map_err(serde::de::Error::custom)
}

/// The mail server.
#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Smtp {
    /// The mail server's host name: your organization's relay or submission server. Its
    /// certificate must be for this name. Required. Example: `host: smtp.hospital.org`.
    pub host: String,
    /// The mail server's port. Default: `587` with `tls: starttls`, `465` with `tls: tls`, `25`
    /// with `tls: none`. Example: `port: 2525`.
    #[serde(default)]
    pub port: Option<u16>,
    /// How the connection is protected:
    ///
    /// - `starttls`: a plain connection turned into TLS before anything else (submission, port
    ///   587); refused if the server can't.
    /// - `tls`: TLS from the first byte (port 465).
    /// - `none`: no encryption, for a relay on this machine or its network segment only; mail and
    ///   any password cross readable.
    ///
    /// Default: `starttls`. Example: `tls: tls`.
    #[serde(default)]
    pub tls: SmtpTls,
    /// The account to log in as, when the server asks for one (most submission servers do; an
    /// internal relay often doesn't). Goes with `password`. Default: none (no login). Example:
    /// `username: ductus@hospital.org`.
    #[serde(default)]
    pub username: Option<String>,
    /// The account's password, from a secret (`${secret:SMTP_PASSWORD}`). Goes with `username`.
    /// Example: `password: "${secret:SMTP_PASSWORD}"`.
    #[serde(default)]
    pub password: Option<String>,
    /// The address notifications come from. Use one your mail server lets this account send as,
    /// and that recipients' filters let through (ask the mail team to add it to their allow
    /// list). Required. Example: `from: ductus@hospital.org`.
    pub from: String,
    /// A CA to trust for the mail server besides the ones this server trusts (a `certificates:`
    /// entry in resources.yaml), for an internal relay with a private CA's certificate. Not with
    /// `tls: none`. Default: the system's trusted CAs only. Example: `ca: hospital-ca`.
    #[serde(default)]
    pub ca: Option<String>,
    /// A client certificate to present to the mail server (a `certificates:` entry with its key),
    /// for servers that admit senders by certificate. Not with `tls: none`. Default: none.
    /// Example: `certificate: ductus-client`.
    #[serde(default)]
    pub certificate: Option<String>,
}

impl std::fmt::Debug for Smtp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Smtp")
            .field("host", &self.host)
            .field("port", &self.port())
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

impl Smtp {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(match self.tls {
            SmtpTls::Starttls => 587,
            SmtpTls::Tls => 465,
            SmtpTls::None => 25,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SmtpTls {
    /// Plain connection upgraded to TLS (submission, port 587). Refused if the server can't.
    #[default]
    Starttls,
    /// TLS from the first byte (port 465).
    Tls,
    /// No encryption: only for a relay on the same host or network segment.
    None,
}

/// A place to send to: email addresses, a webhook, a PagerDuty service, phone numbers, or any of them together.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// The address, or addresses, notifications are mailed to: best a team's list
    /// (`interfaces-oncall@hospital.org`), or a pager's email gateway. Needs `alerts.smtp`.
    /// Default: none. Example: `email: [interfaces-oncall@hospital.org, lab-it@hospital.org]`.
    #[serde(default, deserialize_with = "one_or_many")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::OneOrMany"))]
    pub email: Vec<String>,
    /// A chat or incident tool's incoming webhook that notifications are posted to (Teams,
    /// Slack, or your own tool with `format: json`). Default: none. Example: `webhook: { url:
    /// "${secret:CHAT_WEBHOOK}", format: teams }`.
    #[serde(default)]
    pub webhook: Option<Webhook>,

    /// A PagerDuty service to open incidents on (Events API v2): an alert opens one when it fires,
    /// updates it when it gets worse, and resolves it when it recovers; PagerDuty's own escalation
    /// pages the people on call. Default: none. Example: `pagerduty: { routing_key:
    /// "${secret:PAGERDUTY_KEY}" }`.
    #[serde(default)]
    pub pagerduty: Option<PagerDuty>,
    /// Phone numbers that get a text message (the alert's one-line title), in international form
    /// (`+` and the country code). Needs `alerts.sms` (Twilio or AWS SNS). Keep it for critical
    /// alerts: a text at 3 AM for a warning teaches people to ignore texts. Default: none.
    /// Example: `sms: ["+15551234567"]`.
    #[serde(default, deserialize_with = "one_or_many")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::OneOrMany"))]
    pub sms: Vec<String>,
}

/// A channel's PagerDuty service.
#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PagerDuty {
    /// The service's integration key (an "Events API v2" integration on the service in
    /// PagerDuty). Anyone with it can open incidents there, so keep it in a secret. Required.
    /// Example: `routing_key: "${secret:PAGERDUTY_KEY}"`.
    pub routing_key: String,
    /// Where events are sent, when it isn't PagerDuty's US service: the EU service
    /// (`https://events.eu.pagerduty.com/v2/enqueue`), or a stand-in for tests. Default:
    /// `https://events.pagerduty.com/v2/enqueue`. Example: `url: https://events.eu.pagerduty.com/v2/enqueue`.
    #[serde(default)]
    pub url: Option<String>,
}

impl std::fmt::Debug for PagerDuty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PagerDuty").field("url", &self.url).finish_non_exhaustive()
    }
}

/// `alerts.sms`: the service that sends text messages (one of them).
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Sms {
    /// Twilio's Messages API. Default: none. Example: `twilio: { account: ACxxxx, token:
    /// "${secret:TWILIO_TOKEN}", from: "+15550100" }`.
    #[serde(default)]
    pub twilio: Option<Twilio>,
    /// AWS SNS, which texts a phone number directly (no topic). Default: none. Example: `sns: {
    /// region: us-east-1, access_key: AKIA…, secret_key: "${secret:AWS_SECRET}" }`.
    #[serde(default)]
    pub sns: Option<Sns>,
}

#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Twilio {
    /// The account's SID (`AC…`). Required. Example: `account: ${TWILIO_ACCOUNT}`.
    pub account: String,
    /// The account's auth token (or an API key's secret). Keep it in a secret. Required.
    /// Example: `token: "${secret:TWILIO_TOKEN}"`.
    pub token: String,
    /// The number texts come from: one of the account's numbers, in international form.
    /// Required. Example: `from: "+15550100"`.
    pub from: String,
    /// Where Twilio's API is, for a stand-in in tests. Default: `https://api.twilio.com`.
    #[serde(default)]
    pub url: Option<String>,
}

impl std::fmt::Debug for Twilio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Twilio").field("account", &self.account).field("from", &self.from).finish_non_exhaustive()
    }
}

#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Sns {
    /// The AWS region whose SNS sends the texts (one where SMS is offered). Required. Example:
    /// `region: us-east-1`.
    pub region: String,
    /// An IAM user's access key id, with `sns:Publish`. Required. Example: `access_key: ${AWS_ACCESS_KEY}`.
    pub access_key: String,
    /// Its secret access key. Keep it in a secret. Required. Example: `secret_key: "${secret:AWS_SECRET_KEY}"`.
    pub secret_key: String,
    /// A temporary credential's session token, when the key is one. Default: none.
    #[serde(default)]
    pub session_token: Option<String>,
    /// Where SNS is, for a VPC endpoint or a stand-in in tests. Default:
    /// `https://sns.<region>.amazonaws.com/`.
    #[serde(default)]
    pub url: Option<String>,
}

impl std::fmt::Debug for Sns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sns")
            .field("region", &self.region)
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}

/// A phone number in international (E.164) form: `+`, then 7 to 15 digits, the first not 0.
pub fn is_phone(text: &str) -> bool {
    let Some(digits) = text.strip_prefix('+') else { return false };
    (7..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0')
}

#[derive(Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Webhook {
    /// The webhook's URL. A chat webhook's URL is its own password (anyone with it can post to
    /// the channel), so keep it in a secret: `${secret:CHAT_WEBHOOK}`. The engine shows only its
    /// scheme and host anywhere. Required. Example: `url: "${secret:CHAT_WEBHOOK}"`.
    pub url: String,
    /// What the posted body looks like:
    ///
    /// - `json`: Ductus's own JSON, every field, for scripts and incident tools.
    /// - `slack`: Slack incoming webhooks (also Mattermost and Rocket.Chat).
    /// - `teams`: Microsoft Teams Workflows webhooks (an Adaptive Card; the old Office 365
    ///   connectors are being retired).
    ///
    /// Default: `json`. Example: `format: teams`.
    #[serde(default)]
    pub format: WebhookFormat,
    /// A CA to trust for the webhook's server besides the ones this server trusts (a
    /// `certificates:` entry in resources.yaml), for an internal tool with a private CA's
    /// certificate. Default: the system's trusted CAs only. Example: `ca: hospital-ca`.
    #[serde(default)]
    pub ca: Option<String>,
    /// A client certificate to present to the webhook's server (a `certificates:` entry with its
    /// key), for tools that admit callers by certificate. Default: none. Example: `certificate:
    /// ductus-client`.
    #[serde(default)]
    pub certificate: Option<String>,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook").field("url", &self.masked_url()).field("format", &self.format).finish()
    }
}

impl Webhook {
    /// The URL without what may be secret (path, query, password): what's shown and logged.
    pub fn masked_url(&self) -> String {
        match url::Url::parse(&self.url) {
            Ok(u) => format!("{}://{}/…", u.scheme(), u.host_str().unwrap_or("?")),
            Err(_) => "(not a URL)".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum WebhookFormat {
    /// Ductus's own JSON: every field, for scripts and incident tools.
    #[default]
    Json,
    /// Slack incoming webhooks (and Mattermost, Rocket.Chat): `{"text": ...}`.
    Slack,
    /// Microsoft Teams Workflows webhooks: an Adaptive Card.
    Teams,
}

impl WebhookFormat {
    pub fn label(self) -> &'static str {
        match self {
            WebhookFormat::Json => "json",
            WebhookFormat::Slack => "slack",
            WebhookFormat::Teams => "teams",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The health states this rule covers:
    ///
    /// - `error`: a destination has quarantined messages someone must look at.
    /// - `stalled`: a destination has had messages waiting for over a minute and sent none
    ///   (its receiver is down, or a message keeps failing).
    /// - `behind`: a destination's queue is past its `monitor.behind`.
    /// - `fallback`: a destination's receiver is down and its messages go to its `fallback:`
    ///   instead: nothing waits, but the receiver isn't getting them. Worth a warning: someone
    ///   should look at the receiver, and at what it missed once it's back.
    /// - `stopped`: an interface's code was stopped (it ran away or ran out of memory).
    /// - `silent`: nothing received within `monitor.active_within`.
    /// - `missed`: nothing received by `monitor.active_by`.
    /// - `keyless`: an interface's ordering or dedupe keys read empty in most of its latest
    ///   messages (`monitor.empty_keys`): usually a key path that doesn't match the sender's.
    /// - `hotspot`: one lane of an interface carries most of its latest messages
    ///   (`monitor.hotspot`): they're sent one at a time, usually because one key sends far more
    ///   than the rest. Worth a warning, rarely more.
    /// - `certificate`: a certificate the engine uses or connects to nears expiry, or expired.
    /// - `hung`: the engine hung and its service ended it and started it again (open for an hour).
    /// - `database`: maintenance the engine's tables need has waited a day (with `database:
    ///   { maintenance: auto }` the engine couldn't do it; with `report`, nobody did). One alert
    ///   for the database, whichever engines share it.
    ///
    /// A paused destination never alerts: it's paused on purpose (one its `hold_after` paused is
    /// `stalled`: a person has to resume it). Required. Example: `when:
    /// [error, stalled, stopped]`.
    pub when: Vec<Condition>,
    /// How bad these states are: `warning` (worth knowing today; held during quiet hours) or
    /// `critical` (act now; never held). An alert that goes from warning to critical is told
    /// again. An expired certificate is always critical. Required. Example: `severity: critical`.
    pub severity: Severity,
    /// Who is told: channel names from `channels`, and `owner` (whoever owns the destination or
    /// its interface: its `owner`, else `about.owner`, mailed at their account's email, an
    /// `owners:` entry, or the text itself if it's an address). Lead with team channels; add
    /// `owner` where a person should hear directly. Required. Example: `to: [oncall, chat,
    /// owner]`.
    pub to: Vec<String>,
}

/// A bad health state an alert is about: a destination's (`error`, `stalled`, `behind`, `fallback`), an
/// interface's (`stopped`, `silent`, `missed`, `keyless`, `hotspot`), a certificate's that is close to expiring or
/// has expired (`certificate`), or the engine's: it hung and the service ended it (`hung`, 1.2.10; open for an hour
/// after the last hang), or its database's: maintenance has waited a day (`database`, 1.3.2). A pause is on purpose,
/// so it never alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    Error,
    Stalled,
    Behind,
    Stopped,
    Silent,
    Missed,
    Certificate,
    Keyless,
    Hotspot,
    Fallback,
    Hung,
    Database,
}

impl Condition {
    pub const ALL: [Condition; 12] = [
        Condition::Error,
        Condition::Stalled,
        Condition::Behind,
        Condition::Stopped,
        Condition::Silent,
        Condition::Missed,
        Condition::Certificate,
        Condition::Keyless,
        Condition::Hotspot,
        Condition::Fallback,
        Condition::Hung,
        Condition::Database,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Condition::Error => "error",
            Condition::Stalled => "stalled",
            Condition::Behind => "behind",
            Condition::Stopped => "stopped",
            Condition::Silent => "silent",
            Condition::Missed => "missed",
            Condition::Certificate => "certificate",
            Condition::Keyless => "keyless",
            Condition::Hotspot => "hotspot",
            Condition::Fallback => "fallback",
            Condition::Hung => "hung",
            Condition::Database => "database",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.label() == label)
    }

    /// A destination's state as a condition (`None`: fine, or paused).
    pub fn of_destination(state: State) -> Option<Self> {
        match state {
            State::Ok | State::Paused => None,
            State::Behind => Some(Condition::Behind),
            State::Error => Some(Condition::Error),
            State::Stalled => Some(Condition::Stalled),
            State::Fallback => Some(Condition::Fallback),
        }
    }

    pub fn of_interface(state: InterfaceState) -> Option<Self> {
        match state {
            InterfaceState::Ok => None,
            InterfaceState::Silent => Some(Condition::Silent),
            InterfaceState::Missed => Some(Condition::Missed),
            InterfaceState::Stopped => Some(Condition::Stopped),
            InterfaceState::Keyless => Some(Condition::Keyless),
            InterfaceState::Hotspot => Some(Condition::Hotspot),
        }
    }

    /// Known as soon as it is true (quarantined messages, a stopped interface, a certificate's
    /// date), rather than after watching for a while: these alert even right after the engine
    /// starts.
    pub fn is_immediate(self) -> bool {
        matches!(
            self,
            Condition::Error | Condition::Stopped | Condition::Certificate | Condition::Hung | Condition::Database
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warning,
    Critical,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        [Severity::Warning, Severity::Critical].into_iter().find(|s| s.label() == label)
    }
}

/// Hours when notifications of some severities wait (critical ones never should).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Quiet {
    /// The quiet hours, in ductus.yaml's `timezone` (by default the server's zone: mind a server
    /// or container that runs on UTC): `"22:00-06:00"`. Notifications due in them wait until
    /// they end. Required. Example: `between: "21:00-07:00"`.
    pub between: Hours,
    /// Which severities wait during the quiet hours. Keep `critical` out: a critical alert that
    /// waits until morning wasn't critical. Default: `[warning]`. Example: `severities:
    /// [warning]`.
    #[serde(default = "warnings")]
    pub severities: Vec<Severity>,
}

fn warnings() -> Vec<Severity> {
    vec![Severity::Warning]
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Heartbeat {
    /// The URL the engine calls (an HTTP GET) while it runs: the "ping" or "push" URL the
    /// watching service gives you. It often holds a secret: `${secret:HEARTBEAT_URL}`. Use a
    /// service that doesn't run on the engine's server, or it goes down with it. Required.
    /// Example: `url: "${secret:HEARTBEAT_URL}"`.
    pub url: String,
    /// How often it's called. Set the watching service's grace period to about twice this.
    /// Default: `5m`. Example: `every: 1m`.
    #[serde(default = "default_heartbeat", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub every: Duration,
    /// A CA to trust for the heartbeat's server besides the ones this server trusts (a
    /// `certificates:` entry in resources.yaml). Default: the system's trusted CAs only. Example:
    /// `ca: hospital-ca`.
    #[serde(default)]
    pub ca: Option<String>,
    /// A client certificate to present to the heartbeat's server (a `certificates:` entry with
    /// its key). Default: none. Example: `certificate: ductus-client`.
    #[serde(default)]
    pub certificate: Option<String>,
}

fn default_heartbeat() -> Duration {
    Duration::from_secs(300)
}

/// An owner that isn't a user (`owners:` in ductus.yaml): a team's mailing list.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OwnerContact {
    /// The address, or addresses, that reach this owner: a team's mailing list. Alert rules with
    /// `to: owner` mail it for the interfaces and destinations this owner owns. Default: none.
    /// Example: `email: lab-systems@hospital.org`.
    #[serde(default, deserialize_with = "one_or_many")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::OneOrMany"))]
    pub email: Vec<String>,
}

/// `x` or `[x, y]`.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// A plausible email address: something@somewhere.
/// An http(s) URL with a host.
fn is_http_url(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    matches!(text.split_once('@'), Some((user, host)) if !user.is_empty() && host.contains('.') && !text.contains(char::is_whitespace))
}

impl AlertSettings {
    /// Problems that stop the engine (and fail `ductus validate`).
    pub fn check(&self) -> Result<()> {
        let mut problems = Vec::new();
        for (name, c) in &self.channels {
            if name == OWNER {
                problems.push(format!("channel `{OWNER}` is reserved for whoever owns the interface: rename it"));
            }
            if c.email.is_empty() && c.webhook.is_none() && c.pagerduty.is_none() && c.sms.is_empty() {
                problems.push(format!("channel `{name}` needs `email`, `webhook`, `pagerduty` or `sms`"));
            }
            for number in c.sms.iter().filter(|n| !is_phone(n)) {
                problems.push(format!(
                    "channel `{name}`: `{number}` isn't a phone number in international form (`+` and the country code, digits only: +15551234567)"
                ));
            }
            if let Some(pd) = &c.pagerduty {
                if pd.routing_key.trim().is_empty() {
                    problems.push(format!("channel `{name}`: pagerduty needs its `routing_key` (the integration key)"));
                }
                if pd.url.as_deref().is_some_and(|u| !is_http_url(u)) {
                    problems.push(format!("channel `{name}`: pagerduty's `url` must be an http(s) URL"));
                }
            }
            for address in c.email.iter().filter(|a| !is_address(a)) {
                problems.push(format!("channel `{name}`: `{address}` isn't an email address"));
            }
            if let Some(w) = &c.webhook {
                match url::Url::parse(&w.url) {
                    Ok(u) if u.scheme() == "http" && (w.ca.is_some() || w.certificate.is_some()) => problems.push(
                        format!("channel `{name}`: the webhook's `ca` and `certificate` are for an https:// `url`"),
                    ),
                    Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {}
                    _ => problems.push(format!("channel `{name}`: the webhook `url` must be an http(s) URL")),
                }
            }
        }
        let texts = self.channels.values().any(|c| !c.sms.is_empty());
        match &self.sms {
            None if texts => problems.push("channels with `sms` need `sms:` in alerts (Twilio or AWS SNS)".into()),
            Some(s) if s.twilio.is_some() == s.sns.is_some() => {
                problems.push("sms: name one service, `twilio` or `sns`".into())
            }
            Some(s) => {
                if let Some(t) = &s.twilio {
                    if !is_phone(&t.from) {
                        problems
                            .push(format!("sms.twilio.from `{}` isn't a phone number in international form", t.from));
                    }
                    if t.account.trim().is_empty() || t.token.trim().is_empty() {
                        problems.push("sms.twilio needs `account` and `token`".into());
                    }
                    if t.url.as_deref().is_some_and(|u| !is_http_url(u)) {
                        problems.push("sms.twilio.url must be an http(s) URL".into());
                    }
                }
                if let Some(a) = &s.sns {
                    if a.region.is_empty()
                        || !a.region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    {
                        problems.push(format!("sms.sns.region `{}` isn't an AWS region (like us-east-1)", a.region));
                    }
                    if a.access_key.trim().is_empty() || a.secret_key.trim().is_empty() {
                        problems.push("sms.sns needs `access_key` and `secret_key`".into());
                    }
                    if a.url.as_deref().is_some_and(|u| !is_http_url(u)) {
                        problems.push("sms.sns.url must be an http(s) URL".into());
                    }
                }
            }
            None => {}
        }
        let emails = self.channels.values().any(|c| !c.email.is_empty())
            || self.rules.iter().any(|r| r.to.iter().any(|t| t == OWNER));
        match &self.smtp {
            None if emails => problems.push("email channels and `owner` need `smtp:` (the mail server)".into()),
            Some(s) if !is_address(&s.from) => problems.push(format!("smtp.from `{}` isn't an email address", s.from)),
            Some(s) if s.username.is_some() != s.password.is_some() => {
                problems.push("smtp: give both `username` and `password`, or neither".into())
            }
            Some(s) if s.tls == SmtpTls::None && (s.ca.is_some() || s.certificate.is_some()) => {
                problems.push("smtp: `ca` and `certificate` need TLS (`tls: starttls` or `tls: tls`)".into())
            }
            _ => {}
        }
        for (n, rule) in self.rules.iter().enumerate() {
            if rule.when.is_empty() || rule.to.is_empty() {
                problems.push(format!("rule {}: needs `when` and `to`", n + 1));
            }
            for to in rule.to.iter().filter(|t| *t != OWNER && !self.channels.contains_key(*t)) {
                problems.push(format!("rule {}: no channel named `{to}` ({})", n + 1, self.channel_names()));
            }
        }
        if let Some(h) = &self.heartbeat {
            match url::Url::parse(&h.url) {
                Ok(u) if u.scheme() == "http" && (h.ca.is_some() || h.certificate.is_some()) => {
                    problems.push("heartbeat: `ca` and `certificate` are for an https:// `url`".into())
                }
                Ok(u) if matches!(u.scheme(), "http" | "https") => {}
                _ => problems.push("heartbeat.url must be an http(s) URL".into()),
            }
            if h.every < Duration::from_secs(30) {
                problems.push("heartbeat.every must be at least 30s".into());
            }
        }
        if !self.repeat.is_zero() && self.repeat < Duration::from_secs(60) {
            problems.push("repeat must be at least 1m (or 0 for never)".into());
        }
        if self.keep < Duration::from_secs(30 * 86_400) {
            problems.push("keep must be at least 30d".into());
        }
        let steps = &self.certificates.warn_before;
        let whole = steps.iter().all(|d| d.as_secs() % 86_400 == 0 && d.subsec_nanos() == 0);
        let days = self.certificates.warn_days();
        if !whole
            || days.is_empty()
            || days.iter().any(|d| !(1..=365).contains(d))
            || days.windows(2).any(|w| w[0] <= w[1])
        {
            problems.push(
                "certificates.warn_before must list whole days from 1d to 365d, longest first, each once (e.g. [30d, 14d, 7d])"
                    .into(),
            );
        }
        if !problems.is_empty() {
            bail!("alerts: {}", problems.join("; "));
        }
        Ok(())
    }

    /// Worth saying, not wrong: states no rule names (they won't alert) and rules a state can
    /// never reach (an earlier rule names it).
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        let unnamed: Vec<&str> =
            Condition::ALL.iter().filter(|c| self.rule_for(**c).is_none()).map(|c| c.label()).collect();
        if !unnamed.is_empty() {
            out.push(format!("alerts: no rule names {}: those states won't alert", unnamed.join(", ")));
        }
        for (n, rule) in self.rules.iter().enumerate() {
            let earlier = &self.rules[..n];
            for c in rule.when.iter().filter(|c| earlier.iter().any(|r| r.when.contains(c))) {
                out.push(format!("alerts: rule {} names `{}`, but an earlier rule already does", n + 1, c.label()));
            }
        }
        out
    }

    fn channel_names(&self) -> String {
        if self.channels.is_empty() {
            return "none are defined".into();
        }
        let names: Vec<&str> = self.channels.keys().map(String::as_str).collect();
        format!("defined: {}, or `{OWNER}`", names.join(", "))
    }

    /// The rule for a state: the first that names it.
    pub fn rule_for(&self, condition: Condition) -> Option<&Rule> {
        self.rules.iter().find(|r| r.when.contains(&condition))
    }

    /// An interface's `alert.to` must name channels (or `owner`).
    pub fn check_interface(&self, interface: &str, options: &AlertOptions) -> Vec<crate::yaml::Problem> {
        options
            .to
            .iter()
            .filter(|t| *t != OWNER && !self.channels.contains_key(*t))
            .map(|t| {
                let text = format!("{interface}: alert.to names `{t}`, but alerts.channels has no such channel");
                crate::yaml::Problem::new(text, interface, &["alert", "to"])
            })
            .collect()
    }

    /// When a notification of this severity may go: now (`None`), or when quiet hours end.
    pub fn quiet_until(&self, severity: Severity, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let quiet = self.quiet.as_ref().filter(|q| q.severities.contains(&severity))?;
        quiet.between.ends(at, self.zone)
    }
}

/// `alert:` in interface.yaml.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertOptions {
    /// More recipients for this interface's alerts, on top of the matching rule's: channel names
    /// from `alerts.channels` in ductus.yaml, or `owner` (whoever owns the interface or the
    /// destination). For a team that wants to hear about its own feeds only. Default: none.
    /// Example: `to: [lab-team]`.
    #[serde(default)]
    pub to: Vec<String>,
    /// Send no notifications about this interface: for a test or half-built interface. Its alerts
    /// still open and show in the web UI, so nothing is hidden from people who look. Default:
    /// `false`. Example: `mute: true`.
    #[serde(default)]
    pub mute: bool,
}

/// Who hears about an alert: the rule's recipients, then the interface's own, each once.
pub fn recipients<'a>(rule: &'a Rule, options: &'a AlertOptions) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for to in rule.to.iter().chain(&options.to) {
        if !out.contains(&to.as_str()) {
            out.push(to);
        }
    }
    out
}

pub use crate::owners::Person;

/// An owner's email addresses: the account the owner text names (`owners::find`: username,
/// email or display name, ignoring case; not a disabled one, nor one of several), else the
/// `owners:` directory, else an account that had the text before (at its email now), else the
/// text itself if it is an address, unless it names a disabled account (someone who left: their
/// old mailbox gets nothing). `None`: nobody to send to (the rule's other recipients still hear).
pub fn owner_addresses(
    owner: &str,
    people: &[Person],
    directory: &BTreeMap<String, OwnerContact>,
) -> Option<Vec<String>> {
    use crate::owners::Found;
    let owner = owner.trim();
    if owner.is_empty() {
        return None;
    }
    let same = |a: &str| a.trim().eq_ignore_ascii_case(owner);
    let found = crate::owners::find(owner, people);
    let account = || match found.person() {
        Some(p) if !p.disabled => p.email.map(|e| vec![e.to_string()]),
        _ => None,
    };
    if !matches!(found, Found::Renamed { .. })
        && let Some(addresses) = account()
    {
        return Some(addresses);
    }
    if let Some((_, contact)) = directory.iter().find(|(name, _)| same(name))
        && !contact.email.is_empty()
    {
        return Some(contact.email.clone());
    }
    match found.person() {
        // Someone who left (disabled here, refused by the directory): not their old mailbox either.
        Some(p) if p.disabled => None,
        _ => account().or_else(|| is_address(owner).then(|| vec![owner.to_string()])),
    }
}

/// The key of an interface's own alert.
pub fn interface_key(interface: &str) -> String {
    format!("iface:{interface}")
}

/// The key of a destination's alert.
pub fn destination_key(interface: &str, destination: &str) -> String {
    format!("dest:{interface}/{destination}")
}

/// The engine's own alert on a server (`hung`, 1.2.10): one per host, as each engine reads the hangs
/// its own service ended.
pub fn engine_key(host: &str) -> String {
    format!("engine:{host}")
}

/// The key of the database's alert (`database`, 1.3.2): one for the database, as every engine on it
/// reads the same maintenance table.
pub fn database_key() -> String {
    "database".into()
}

/// The key of a certificate's alert: the resource it belongs to (`empi`, `alerts.smtp`,
/// `adt/lab`) and the server's address.
pub fn certificate_key(resource: &str, host: &str, port: u16) -> String {
    format!("cert:{resource}:{host}:{port}")
}

/// Where a certificate is in its countdown, as a `certificate` alert's step: the smallest of
/// `warn_before` step (in days) it is within (whole days, UTC dates), `0` once it has expired, `None` while it is
/// further out than the first.
pub fn certificate_stage(not_after: DateTime<Utc>, now: DateTime<Utc>, warn_days: &[u32]) -> Option<i32> {
    if not_after <= now {
        return Some(0);
    }
    let days = days_left(not_after, now);
    warn_days.iter().rev().find(|d| days <= i64::from(**d)).map(|d| *d as i32)
}

/// Whole days until `not_after`, counted in UTC dates: a certificate that ends tomorrow at 00:30
/// UTC has 1 day left all of today. Negative once past.
pub fn days_left(not_after: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (not_after.date_naive() - now.date_naive()).num_days()
}

/// What a certificate alert's words are made of.
#[derive(Debug, Clone)]
pub struct CertificateFacts<'a> {
    pub resource: &'a str,
    pub host: &'a str,
    pub port: u16,
    /// The earliest expiry in the chain the server presents.
    pub not_after: DateTime<Utc>,
    /// The certificate that expires first, when it isn't the server's own (an intermediate).
    pub earliest: Option<&'a str>,
    /// The last check's failure, if it failed (the dates are then from the check before). Ours:
    /// why renewed files can't be used.
    pub error: Option<&'a str>,
    /// Ours (a pair the engine presents): where it is presented (`0.0.0.0:6661 MLLP over TLS
    /// (adt)`, ...). None for a server the engine connects to.
    pub ours: Option<&'a str>,
    /// An OpenPGP key of ours (`pgp:`), not a certificate: `ours` says what it's used for, and
    /// `earliest` the part of it that ends first (`its encryption subkey`).
    pub pgp: bool,
}

/// "Certificate of empi.example.org:443 (empi) expires in 14 days, on 2026-10-29." and what else
/// matters; dates in UTC. The first sentence is a notification's title. Ours: "Our certificate
/// ductus-mllp (on engine-1) expires ...", then where senders meet it.
pub fn certificate_summary(f: &CertificateFacts, now: DateTime<Utc>) -> String {
    let date = f.not_after.format("%Y-%m-%d");
    let days = days_left(f.not_after, now);
    let plural = |n: i64| if n == 1 { "day" } else { "days" };
    let what = match f.ours {
        Some(_) if f.pgp => format!("OpenPGP key {} (on {})", f.resource, f.host),
        Some(_) => format!("Our certificate {} (on {})", f.resource, f.host),
        None => format!("Certificate of {}:{} ({})", f.host, f.port, f.resource),
    };
    let mut text = if f.not_after <= now {
        match -days {
            0 => format!("{what} expired today ({} UTC).", f.not_after.format("%Y-%m-%d %H:%M")),
            n => format!("{what} expired on {date} ({n} {} ago).", plural(n)),
        }
    } else {
        match days {
            0 => format!("{what} expires today ({} UTC).", f.not_after.format("%Y-%m-%d %H:%M")),
            n => format!("{what} expires in {n} {}, on {date}.", plural(n)),
        }
    };
    match (f.earliest, f.pgp) {
        (Some(part), true) => {
            text.push_str(&format!(" That's when {part} ends: extend it, or get a new key, before then."))
        }
        (Some(subject), false) => {
            let whose = if f.ours.is_some() { "our certificate's own" } else { "the server's own certificate" };
            text.push_str(&format!(" The earliest expiry in its chain is {subject}'s (an intermediate), not {whose}."));
        }
        (None, _) => {}
    }
    match (f.ours, f.pgp) {
        (Some(uses), true) => text.push_str(&format!(" It {uses}.")),
        (Some(places), false) => text.push_str(&format!(" Presented at {places}.")),
        (None, _) => {}
    }
    if let Some(error) = f.error {
        let error: String = error.chars().take(200).collect();
        match f.ours {
            Some(_) if f.pgp => text.push_str(&format!(
                " Its file changed but can't be used ({error}): the engine still uses the key loaded before."
            )),
            Some(_) => text.push_str(&format!(
                " Its files changed but can't be used ({error}): the engine still presents the one loaded before."
            )),
            None => text.push_str(&format!(" The last check failed ({error}): these dates are from the check before.")),
        }
    }
    text
}

/// What is true now for a certificate: its step and severity (the rule's, critical once expired),
/// fine (renewed, or further out than the first step), or not known yet (never checked).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CertificateNow {
    Fine,
    At { stage: i32, severity: Severity },
    Hold,
}

impl CertificateNow {
    pub fn of(stage: Option<i32>, rule: Severity) -> Self {
        match stage {
            None => CertificateNow::Fine,
            Some(0) => CertificateNow::At { stage: 0, severity: Severity::Critical },
            Some(stage) => CertificateNow::At { stage, severity: rule },
        }
    }
}

/// The next step for a certificate's alert. It fires at the first step and escalates at each
/// closer one (whatever the severity: 14 days is news after 30); each step is told once. It
/// doesn't remind before it has expired (the steps are the reminders: `repeat` would mail every
/// few hours for a month); an expired one reminds like any alert. A renewal that still lands
/// within a step moves it quietly; past the first step it recovers after `settle`.
pub fn certificate_step(
    stored: &Stored,
    stored_stage: Option<i32>,
    now: CertificateNow,
    at: DateTime<Utc>,
    repeat: Duration,
    settle: Duration,
) -> Step {
    match now {
        CertificateNow::Hold => Step::Nothing,
        CertificateNow::Fine => step(stored, Now::Fine, at, repeat, settle),
        CertificateNow::At { stage, severity } => {
            let Some(old) = stored.condition.and(stored_stage) else { return Step::Fire };
            if stage < old {
                Step::Escalate
            } else if stored.ok_since.is_some() {
                Step::Reopen
            } else if stage > old {
                Step::Change
            } else if stage == 0 {
                step(stored, Now::Bad(Condition::Certificate, severity), at, repeat, settle)
            } else {
                Step::Nothing
            }
        }
    }
}

/// An alert as stored.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stored {
    /// The bad state it is in; `None` when it's fine (or never was bad).
    pub condition: Option<Condition>,
    pub severity: Option<Severity>,
    /// Since when it is bad.
    pub since: Option<DateTime<Utc>>,
    /// Fine again since then, but not for `settle` yet.
    pub ok_since: Option<DateTime<Utc>>,
    /// When people were last told (or will be, after quiet hours).
    pub last_notified_at: Option<DateTime<Utc>>,
    pub acknowledged: bool,
}

/// What is true now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Now {
    Fine,
    Bad(Condition, Severity),
    /// Leave it as it is: a paused destination (its alert neither recovers nor reminds), or a
    /// state not watched long enough to judge.
    Hold,
}

/// What happens to an alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// It turned bad: tell people.
    Fire,
    /// It got worse (a higher severity): tell people again, even if they acknowledged.
    Escalate,
    /// Still bad, in another way or less so: change it, tell nobody.
    Change,
    /// Bad again before it settled: the same alert goes on, nobody is told.
    Reopen,
    /// Fine, but not for long enough yet.
    Recovering,
    /// Fine for `settle`: it's over.
    Recover,
    /// Still bad and nobody acknowledged it for `repeat`.
    Remind,
}

impl Step {
    /// The event this step records (`alert_events.kind`), if any.
    pub fn event(self) -> Option<&'static str> {
        match self {
            Step::Fire => Some("fired"),
            Step::Escalate => Some("escalated"),
            Step::Recover => Some("recovered"),
            Step::Remind => Some("reminded"),
            Step::Nothing | Step::Change | Step::Reopen | Step::Recovering => None,
        }
    }
}

/// The next step for an alert.
pub fn step(stored: &Stored, now: Now, at: DateTime<Utc>, repeat: Duration, settle: Duration) -> Step {
    let elapsed = |t: DateTime<Utc>| (at - t).to_std().unwrap_or_default();
    match (now, stored.condition) {
        (Now::Hold, _) | (Now::Fine, None) => Step::Nothing,
        (Now::Bad(..), None) => Step::Fire,
        (Now::Bad(condition, severity), Some(old)) => {
            if Some(severity) > stored.severity {
                Step::Escalate
            } else if stored.ok_since.is_some() {
                Step::Reopen
            } else if condition != old || Some(severity) != stored.severity {
                Step::Change
            } else if !repeat.is_zero()
                && !stored.acknowledged
                && stored.last_notified_at.or(stored.since).is_some_and(|t| elapsed(t) >= repeat)
            {
                Step::Remind
            } else {
                Step::Nothing
            }
        }
        (Now::Fine, Some(_)) => match stored.ok_since {
            Some(since) if elapsed(since) >= settle => Step::Recover,
            None if settle.is_zero() => Step::Recover,
            None => Step::Recovering,
            Some(_) => Step::Nothing,
        },
    }
}

/// What an alert is about, for the words of a notification.
#[derive(Debug, Clone)]
pub struct Notice<'a> {
    /// `fired`, `escalated`, `reminded`, `recovered`, or `test`.
    pub kind: &'a str,
    pub id: i64,
    pub key: &'a str,
    pub interface: &'a str,
    pub destination: Option<&'a str>,
    pub condition: Option<Condition>,
    pub severity: Option<Severity>,
    /// Since when it was bad.
    pub since: Option<DateTime<Utc>>,
    pub at: DateTime<Utc>,
    /// The health view's words ("stalled: nothing sent for 12 min, 340 waiting; ...").
    pub summary: &'a str,
    pub environment: &'a str,
    /// Where the times in the words are told (ductus.yaml's `timezone`).
    pub zone: crate::zone::Zone,
}

impl Notice<'_> {
    /// `adt-relay → lab`, or `adt-relay` (the interface's own alert).
    pub fn subject(&self) -> String {
        match self.destination {
            Some(d) => format!("{} → {d}", self.interface),
            None => self.interface.to_string(),
        }
    }

    fn lasted(&self) -> String {
        let since = self.since.unwrap_or(self.at);
        crate::monitor::human((self.at - since).to_std().unwrap_or_default())
    }

    /// One line: an email subject, a chat message's first line.
    pub fn title(&self) -> String {
        let state = self.condition.map_or("", Condition::label);
        let severity = self.severity.map_or("", |s| s.label()).to_uppercase();
        let env = format!("[Ductus {}]", self.environment);
        if self.condition == Some(Condition::Certificate) {
            // The summary's first sentence says it all: "Certificate of x:443 (empi) expires in 14 days (…)".
            let what = self.summary.split(". ").next().unwrap_or(self.summary).trim_end_matches('.');
            return match self.kind {
                "recovered" => format!("{env} RECOVERED {what}"),
                "reminded" => format!("{env} {severity} still: {what}"),
                _ => format!("{env} {severity} {what}"),
            };
        }
        match self.kind {
            "recovered" => format!("{env} RECOVERED {}: no longer {state} (after {})", self.subject(), self.lasted()),
            "reminded" => format!("{env} {severity} still {state}: {} (for {})", self.subject(), self.lasted()),
            "escalated" => format!("{env} {severity} worse: {} is {state}", self.subject()),
            "test" => format!("{env} test notification"),
            _ => format!("{env} {severity} {} is {state}", self.subject()),
        }
    }

    /// The details, as plain text.
    pub fn body(&self) -> String {
        if self.kind == "test" {
            return format!(
                "This is a test from Ductus ({} environment), sent at {}. If you can read it, this channel works.\n",
                self.environment,
                self.local(self.at)
            );
        }
        if self.condition == Some(Condition::Certificate) {
            // Ours (`certificate_summary` starts so): renewing it is our side's job.
            let ours = self.summary.starts_with("Our certificate");
            let key = self.summary.starts_with("OpenPGP key");
            let todo = if self.kind == "recovered" {
                "It was renewed: nothing more to do."
            } else if key && self.summary.contains(" expired") {
                "Files that use it wait or are quarantined until it's replaced: put the new key in its file (the engine reads it within a minute), or its secret and restart. A partner's key: ask them for their new one."
            } else if key {
                "Replace it before then: extend it (`gpg --quick-set-expire`) or make a new one and give the partner its public key; then replace its file (read within a minute, no restart), or its secret and restart. A partner's key: ask them for their new one."
            } else if ours && self.summary.contains(" expired") {
                "Senders that check it refuse to connect until it is renewed: replace its files (certificate_file and key_file; the engine picks them up within a minute), or its secrets and restart."
            } else if ours {
                "Renew it before then: replace its files (certificate_file and key_file; the engine picks them up within a minute, no restart), or its secrets and restart. Senders refuse it once it expires."
            } else if self.summary.contains(" expired") {
                "Connections that check it fail until the server's owner renews it."
            } else {
                "Ask the server's owner to renew it before then; the engine's connections to it fail once it expires."
            };
            return format!(
                "{}\n\n{todo}\n\nAlert {} ({}), {} environment. The Connections page of the Ductus web UI lists every certificate; acknowledge or silence this alert on its Alerts page.\n",
                self.summary, self.id, self.key, self.environment
            );
        }
        let since = self.since.map(|t| format!(" since {}", self.local(t))).unwrap_or_default();
        let what = match self.kind {
            "recovered" => format!("{} is fine again (it was {}{since}).", self.subject(), self.state_text()),
            _ => format!("{} is {}{since}.", self.subject(), self.state_text()),
        };
        format!(
            "{what}\n\n{}\n\nAlert {} ({}), {} environment. Acknowledge or silence it on the Alerts page of the Ductus web UI.\n",
            self.summary, self.id, self.key, self.environment
        )
    }

    fn state_text(&self) -> String {
        match (self.condition, self.severity) {
            (Some(c), Some(s)) => format!("{} ({})", c.label(), s.label()),
            (Some(c), None) => c.label().into(),
            _ => "bad".into(),
        }
    }

    /// The request body a webhook gets.
    pub fn webhook_body(&self, format: WebhookFormat) -> serde_json::Value {
        match format {
            WebhookFormat::Json => json!({
                "kind": self.kind, "alert": self.id, "key": self.key, "interface": self.interface,
                "destination": self.destination, "state": self.condition.map(Condition::label),
                "severity": self.severity.map(Severity::label), "since": self.since.map(|t| t.to_rfc3339()),
                "at": self.at.to_rfc3339(),
                "summary": self.summary, "environment": self.environment, "title": self.title(),
            }),
            WebhookFormat::Slack => json!({ "text": format!("*{}*\n{}", self.title(), self.summary) }),
            WebhookFormat::Teams => json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "content": {
                        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                        "type": "AdaptiveCard", "version": "1.4",
                        "body": [
                            { "type": "TextBlock", "text": self.title(), "weight": "Bolder", "wrap": true },
                            { "type": "TextBlock", "text": self.summary, "wrap": true },
                        ],
                    },
                }],
            }),
        }
    }
}

impl Notice<'_> {
    /// A time as the site's clock shows it.
    fn local(&self, t: DateTime<Utc>) -> String {
        self.zone.at(t).format("%Y-%m-%d %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    fn settings(yaml: &str) -> AlertSettings {
        let s: AlertSettings = serde_yaml_ng::from_str(yaml).unwrap();
        s.check().unwrap();
        s
    }

    const SAMPLE: &str = "
smtp: { host: smtp.example.org, from: ductus@example.org, username: d, password: p }
channels:
  oncall: { email: [oncall@example.org] }
  chat: { webhook: { url: 'https://hooks.example.org/T0/B0/secret', format: slack } }
rules:
  - { when: [error, stalled, stopped, hung], severity: critical, to: [oncall, chat, owner] }
  - { when: [behind, fallback, silent, missed, keyless, hotspot], severity: warning, to: [chat, owner] }
  - { when: [certificate, database], severity: warning, to: [oncall] }
";

    #[test]
    fn reads_the_settings_with_safe_defaults() {
        let s = settings(SAMPLE);
        assert_eq!((s.repeat.as_secs(), s.settle.as_secs(), s.keep.as_secs() / 86_400), (4 * 3600, 120, 365));
        assert!(s.recovery && s.quiet.is_none() && s.heartbeat.is_none());
        let smtp = s.smtp.as_ref().unwrap();
        assert_eq!((smtp.port(), smtp.tls), (587, SmtpTls::Starttls));
        assert!(!format!("{smtp:?}").contains("\"p\""), "the password isn't printed");
        let chat = s.channels["chat"].webhook.as_ref().unwrap();
        assert_eq!(chat.masked_url(), "https://hooks.example.org/…");
        assert!(!format!("{chat:?}").contains("secret"));
        assert_eq!(s.rule_for(Condition::Stalled).unwrap().severity, Severity::Critical);
        assert_eq!(s.rule_for(Condition::Silent).unwrap().severity, Severity::Warning);
        assert!(s.warnings().is_empty(), "{:?}", s.warnings());
        let s = settings(
            "repeat: '0'\nsettle: 0s\nchannels: { a: { webhook: { url: 'http://x.org/h' } } }\nrules: [{ when: [error], severity: critical, to: [a] }]",
        );
        assert!(s.repeat.is_zero() && s.settle.is_zero());
        assert_eq!(
            s.warnings(),
            [
                "alerts: no rule names stalled, behind, stopped, silent, missed, certificate, keyless, hotspot, fallback, hung, database: those states won't alert"
            ]
        );
        assert_eq!(s.certificates.warn_days(), [30, 14, 7]);
    }

    #[test]
    fn says_what_is_wrong_with_the_settings() {
        for (yaml, expected) in [
            ("channels: { a: {} }", "channel `a` needs `email`, `webhook`, `pagerduty` or `sms`"),
            ("channels: { a: { sms: '5551234567' } }", "isn't a phone number in international form"),
            ("channels: { a: { sms: '+15551234567' } }", "channels with `sms` need `sms:` in alerts"),
            ("channels: { a: { pagerduty: { routing_key: ' ' } } }", "pagerduty needs its `routing_key`"),
            (
                "channels: { a: { pagerduty: { routing_key: k, url: 'x' } } }",
                "pagerduty's `url` must be an http(s) URL",
            ),
            ("sms: {}", "sms: name one service"),
            (
                "sms: { twilio: { account: a, token: t, from: '+15550100' }, sns: { region: r, access_key: a, secret_key: s } }",
                "name one service",
            ),
            ("sms: { twilio: { account: a, token: t, from: '555-0100' } }", "sms.twilio.from `555-0100`"),
            ("sms: { sns: { region: US East, access_key: a, secret_key: s } }", "isn't an AWS region"),
            ("channels: { a: { email: nobody } }", "`nobody` isn't an email address"),
            ("channels: { a: { email: a@b.org } }", "email channels and `owner` need `smtp:`"),
            ("channels: { a: { webhook: { url: 'ftp://x' } } }", "must be an http(s) URL"),
            ("channels: { a: { webhook: { url: 'http://x/h', ca: c } } }", "are for an https:// `url`"),
            ("smtp: { host: m, from: a@b.org, tls: none, certificate: c }", "smtp: `ca` and `certificate` need TLS"),
            ("heartbeat: { url: 'http://x/h', certificate: c }", "heartbeat: `ca` and `certificate` are for an https"),
            (
                "rules: [{ when: [error], severity: critical, to: [pager] }]",
                "no channel named `pager` (none are defined)",
            ),
            ("channels: { owner: { webhook: { url: 'http://x.org' } } }", "reserved"),
            ("repeat: 10s", "repeat must be at least 1m"),
            ("heartbeat: { url: 'http://x.org', every: 5s }", "at least 30s"),
            ("smtp: { host: h, from: me }", "isn't an email address"),
            ("certificates: { warn_before: [7d, 14d] }", "longest first"),
            ("certificates: { warn_before: [36h] }", "whole days"),
            ("certificates: { warn_before: [] }", "certificates.warn_before"),
            ("certificates: { warn_before: [400d] }", "1d to 365d"),
        ] {
            let s: AlertSettings = serde_yaml_ng::from_str(yaml).unwrap();
            let err = s.check().unwrap_err().to_string();
            assert!(err.contains(expected), "{yaml}: {err}");
        }
        assert!(
            serde_yaml_ng::from_str::<AlertSettings>("rules: [{ when: [paused], severity: warning, to: [] }]").is_err()
        );
        let s = settings(
            "channels: { a: { webhook: { url: 'http://x.org' } } }\nrules:\n  - { when: [error], severity: critical, to: [a] }\n  - { when: [error, behind], severity: warning, to: [a] }",
        );
        assert!(s.warnings().iter().any(|w| w.contains("rule 2 names `error`, but an earlier rule already does")));
        assert_eq!(
            s.check_interface("lab", &AlertOptions { to: vec!["a".into(), OWNER.into(), "x".into()], mute: false }),
            ["lab: alert.to names `x`, but alerts.channels has no such channel"]
        );
    }

    #[test]
    fn reads_pagerduty_and_text_message_channels() {
        let s = settings(
            "sms: { sns: { region: eu-west-1, access_key: AKIA1, secret_key: s3cret } }\n\
             channels: { pager: { pagerduty: { routing_key: abc } }, phones: { sms: ['+15551234567', '+447700900123'] } }",
        );
        assert_eq!(s.channels["phones"].sms.len(), 2);
        assert_eq!(s.channels["pager"].pagerduty.as_ref().unwrap().routing_key, "abc");
        // Secrets stay out of logs.
        let shown = format!("{:?} {:?}", s.channels["pager"], s.sms);
        assert!(!shown.contains("abc") && !shown.contains("s3cret"), "{shown}");
        for (number, ok) in [("+15551234567", true), ("+1555", false), ("+05551234567", false), ("+1 555 123", false)] {
            assert_eq!(is_phone(number), ok, "{number}");
        }
    }

    #[test]
    fn recipients_are_the_rule_s_then_the_interface_s_each_once() {
        let s = settings(SAMPLE);
        let rule = s.rule_for(Condition::Error).unwrap();
        let options = AlertOptions { to: vec!["chat".into(), "oncall".into()], mute: false };
        assert_eq!(recipients(rule, &options), ["oncall", "chat", "owner"]);
        let rule = s.rule_for(Condition::Behind).unwrap();
        assert_eq!(recipients(rule, &options), ["chat", "owner", "oncall"]);
    }

    #[test]
    fn finds_an_owner_s_address() {
        use crate::owners::{Former, Level};
        let person = |username, display_name, email, disabled| Person {
            username,
            display_name,
            email,
            disabled,
            former: Vec::new(),
        };
        let mut people = [
            person("anna", Some("Anna Lee"), Some("anna@example.org"), false),
            person("bo", Some("Bo"), None, false),
            person("cy", Some("Cy Gone"), Some("cy@example.org"), true),
            person("dee", Some("Same Name"), Some("dee@example.org"), false),
            person("eve", Some("Same Name"), Some("eve@example.org"), false),
        ];
        // Anna was Anna Smith at another address; "Lab Systems" was once Dee's display name too.
        let until = Utc.with_ymd_and_hms(2026, 3, 2, 0, 0, 0).unwrap();
        people[0].former = vec![
            Former { kind: Level::DisplayName, value: "Anna Smith", until },
            Former { kind: Level::Email, value: "anna@old.example.org", until },
        ];
        people[3].former = vec![Former { kind: Level::DisplayName, value: "Lab Systems", until }];
        let mut directory = BTreeMap::new();
        directory.insert("Lab Systems".to_string(), OwnerContact { email: vec!["lab@example.org".into()] });
        let find = |owner: &str| owner_addresses(owner, &people, &directory);
        assert_eq!(find("anna").unwrap(), ["anna@example.org"]);
        assert_eq!(find(" anna lee ").unwrap(), ["anna@example.org"]);
        assert_eq!(find("ANNA@example.org").unwrap(), ["anna@example.org"]);
        assert_eq!(find("lab systems").unwrap(), ["lab@example.org"]);
        assert_eq!(find("someone@example.org").unwrap(), ["someone@example.org"]);
        assert_eq!(find("Bo"), None, "a user without an email");
        assert_eq!(find("Cy Gone"), None, "a disabled account");
        assert_eq!(find("cy@example.org"), None, "someone who left: not their old mailbox either");
        assert_eq!(find("same name"), None, "two accounts: no guess");
        assert_eq!(find("eve").unwrap(), ["eve@example.org"]);
        assert_eq!(find("Radiology"), None);
        assert_eq!(find(""), None);
        assert_eq!(find("anna smith").unwrap(), ["anna@example.org"], "renamed: their email now");
        assert_eq!(find("anna@old.example.org").unwrap(), ["anna@example.org"], "not the old address");
        assert_eq!(find("Lab Systems").unwrap(), ["lab@example.org"], "a team beats a former name");
    }

    fn t(minutes: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 14, 12, 0, 0).unwrap() + chrono::Duration::minutes(minutes)
    }

    const REPEAT: Duration = Duration::from_secs(4 * 3600);
    const SETTLE: Duration = Duration::from_secs(120);

    /// Apply a step the way the engine stores it.
    fn apply(s: &mut Stored, now: Now, at: DateTime<Utc>) -> Step {
        let step = step(s, now, at, REPEAT, SETTLE);
        match (step, now) {
            (Step::Fire, Now::Bad(c, sev)) => {
                *s = Stored {
                    condition: Some(c),
                    severity: Some(sev),
                    since: Some(at),
                    last_notified_at: Some(at),
                    ..Default::default()
                }
            }
            (Step::Escalate, Now::Bad(c, sev)) => {
                (s.condition, s.severity, s.ok_since, s.acknowledged, s.last_notified_at) =
                    (Some(c), Some(sev), None, false, Some(at))
            }
            (Step::Change | Step::Reopen, Now::Bad(c, sev)) => {
                (s.condition, s.severity, s.ok_since) = (Some(c), Some(sev), None)
            }
            (Step::Recovering, _) => s.ok_since = Some(at),
            (Step::Recover, _) => *s = Stored::default(),
            (Step::Remind, _) => s.last_notified_at = Some(at),
            _ => {}
        }
        step
    }

    #[test]
    fn an_alert_fires_escalates_eases_and_recovers() {
        let mut s = Stored::default();
        let stalled = Now::Bad(Condition::Stalled, Severity::Critical);
        let behind = Now::Bad(Condition::Behind, Severity::Warning);
        assert_eq!(apply(&mut s, Now::Fine, t(0)), Step::Nothing);
        assert_eq!(apply(&mut s, behind, t(1)), Step::Fire);
        assert_eq!(apply(&mut s, behind, t(2)), Step::Nothing, "edge-triggered: told once");
        assert_eq!(apply(&mut s, stalled, t(3)), Step::Escalate);
        assert_eq!(apply(&mut s, behind, t(4)), Step::Change, "better but not fine: nobody is told");
        assert_eq!((s.condition, s.severity), (Some(Condition::Behind), Some(Severity::Warning)));
        assert_eq!(s.since, Some(t(1)), "the alert is still the one that fired");
        assert_eq!(apply(&mut s, Now::Hold, t(5)), Step::Nothing, "paused: left as it is");
        assert_eq!(apply(&mut s, Now::Fine, t(6)), Step::Recovering);
        assert_eq!(apply(&mut s, Now::Fine, t(7)), Step::Nothing, "fine, not for long enough");
        assert_eq!(apply(&mut s, Now::Fine, t(8)), Step::Recover);
        assert_eq!(s, Stored::default());
        assert_eq!(apply(&mut s, behind, t(9)), Step::Fire, "a new alert");
    }

    #[test]
    fn a_flapping_state_is_one_alert() {
        let mut s = Stored::default();
        let error = Now::Bad(Condition::Error, Severity::Critical);
        assert_eq!(apply(&mut s, error, t(0)), Step::Fire);
        assert_eq!(apply(&mut s, Now::Fine, t(1)), Step::Recovering);
        assert_eq!(apply(&mut s, error, t(2)), Step::Reopen, "bad again before it settled");
        assert_eq!(s.ok_since, None);
        assert_eq!(apply(&mut s, Now::Fine, t(3)), Step::Recovering);
        assert_eq!(apply(&mut s, Now::Fine, t(4)), Step::Nothing);
        assert_eq!(apply(&mut s, Now::Fine, t(5)), Step::Recover);
        let no_settle = step(
            &Stored { condition: Some(Condition::Error), ..Default::default() },
            Now::Fine,
            t(0),
            REPEAT,
            Duration::ZERO,
        );
        assert_eq!(no_settle, Step::Recover, "settle 0: recovered at once");
    }

    #[test]
    fn reminders_come_every_repeat_until_acknowledged() {
        let mut s = Stored::default();
        let error = Now::Bad(Condition::Error, Severity::Critical);
        apply(&mut s, error, t(0));
        assert_eq!(apply(&mut s, error, t(239)), Step::Nothing);
        assert_eq!(apply(&mut s, error, t(240)), Step::Remind);
        assert_eq!(apply(&mut s, error, t(300)), Step::Nothing);
        assert_eq!(apply(&mut s, error, t(480)), Step::Remind);
        s.acknowledged = true;
        assert_eq!(apply(&mut s, error, t(800)), Step::Nothing, "acknowledged: no reminders");
        let stalled = Now::Bad(Condition::Stalled, Severity::Critical);
        assert_eq!(apply(&mut s, stalled, t(801)), Step::Change, "the same severity isn't worse");
        assert!(s.acknowledged);
        let worse = Stored { severity: Some(Severity::Warning), ..s.clone() };
        assert_eq!(step(&worse, error, t(802), REPEAT, SETTLE), Step::Escalate, "worse ends the acknowledgement");
        let never = Stored { acknowledged: false, ..s };
        assert_eq!(step(&never, stalled, t(5000), Duration::ZERO, SETTLE), Step::Nothing, "repeat 0: never");
        let untold = Stored { last_notified_at: None, since: Some(t(0)), ..never };
        assert_eq!(step(&untold, stalled, t(240), REPEAT, SETTLE), Step::Remind, "silenced at first: reminded later");
    }

    #[test]
    fn quiet_hours_hold_warnings_until_they_end() {
        let s = settings(&format!("{SAMPLE}quiet: {{ between: '22:00-06:00' }}"));
        let at = |h: u32| Local.with_ymd_and_hms(2026, 10, 14, h, 30, 0).unwrap().with_timezone(&Utc);
        let morning = Local.with_ymd_and_hms(2026, 10, 15, 6, 0, 0).unwrap().with_timezone(&Utc);
        assert_eq!(s.quiet_until(Severity::Warning, at(23)), Some(morning));
        assert_eq!(s.quiet_until(Severity::Critical, at(23)), None, "critical never waits");
        assert_eq!(s.quiet_until(Severity::Warning, at(12)), None);
        let early = Local.with_ymd_and_hms(2026, 10, 15, 2, 0, 0).unwrap().with_timezone(&Utc);
        assert_eq!(s.quiet_until(Severity::Warning, early), Some(morning));
    }

    #[test]
    fn quiet_hours_in_the_sites_zone() {
        // ductus.yaml's `timezone` reaches the alerts through `Settings::alerts`.
        let dir = tempfile::tempdir().unwrap();
        let yaml = "timezone: America/Chicago\nalerts:\n  quiet: { between: '22:00-06:00' }\n";
        let settings = crate::settings::Settings::from_text(dir.path(), Some(yaml)).unwrap();
        let s = settings.alerts(&crate::Environment::default()).unwrap().unwrap();
        let utc = |text: &str| DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc);
        // 23:30 in Chicago (CDT) on Oct 31 waits until 06:00 there: after the change to CST.
        assert_eq!(s.quiet_until(Severity::Warning, utc("2026-11-01T04:30:00Z")), Some(utc("2026-11-01T12:00:00Z")));
        // 23:30 UTC is 18:30 in Chicago: not quiet there.
        assert_eq!(s.quiet_until(Severity::Warning, utc("2026-10-14T23:30:00Z")), None);
    }

    #[test]
    fn notifications_say_what_and_since_when() {
        let n = Notice {
            kind: "fired",
            id: 7,
            key: "dest:adt/lab",
            interface: "adt",
            destination: Some("lab"),
            condition: Some(Condition::Stalled),
            severity: Some(Severity::Critical),
            since: Some(t(0)),
            at: t(12),
            summary: "stalled: nothing sent for 12 min, 340 waiting",
            environment: "prod",
            zone: crate::zone::Zone::parse("America/Chicago").unwrap(),
        };
        assert_eq!(n.title(), "[Ductus prod] CRITICAL adt → lab is stalled");
        // 12:00 UTC, told on the site's clock.
        assert!(n.body().contains("adt → lab is stalled (critical) since 2026-10-14 07:00"), "{}", n.body());
        assert!(n.body().contains("340 waiting") && n.body().contains("Alert 7 (dest:adt/lab)"));
        let recovered = Notice { kind: "recovered", ..n.clone() };
        assert_eq!(recovered.title(), "[Ductus prod] RECOVERED adt → lab: no longer stalled (after 12 min)");
        assert!(recovered.body().contains("adt → lab is fine again (it was stalled (critical)"));
        assert_eq!(n.webhook_body(WebhookFormat::Json)["state"], "stalled");
        assert_eq!(n.webhook_body(WebhookFormat::Slack)["text"], format!("*{}*\n{}", n.title(), n.summary));
        let teams = n.webhook_body(WebhookFormat::Teams);
        assert_eq!(teams["attachments"][0]["content"]["type"], "AdaptiveCard");
        assert_eq!(teams["attachments"][0]["content"]["body"][0]["text"], n.title());
    }

    const WARN: [u32; 3] = [30, 14, 7];

    /// `days` whole days from `now`, at 09:00 UTC that day.
    fn ends_in(days: i64, now: DateTime<Utc>) -> DateTime<Utc> {
        let day = (now + chrono::Duration::days(days)).date_naive();
        day.and_hms_opt(9, 0, 0).unwrap().and_utc()
    }

    #[test]
    fn a_certificate_s_stage_is_the_closest_step_it_is_within() {
        let now = t(0); // 12:00 UTC
        let stage = |days: i64| certificate_stage(ends_in(days, now), now, &WARN);
        assert_eq!(
            [31, 30, 15, 14, 8, 7, 1].map(stage),
            [None, Some(30), Some(30), Some(14), Some(14), Some(7), Some(7)]
        );
        // Later today (whole days in UTC dates: 0 left, not expired yet), and past.
        let tonight = now + chrono::Duration::hours(6);
        assert_eq!(days_left(tonight, now), 0);
        assert_eq!(certificate_stage(tonight, now, &WARN), Some(7));
        assert_eq!(certificate_stage(now - chrono::Duration::seconds(1), now, &WARN), Some(0));
        assert_eq!(certificate_stage(now, now, &WARN), Some(0), "expired at its last second");
        assert_eq!(certificate_stage(ends_in(10, now), now, &[60]), Some(60), "one step of its own");
    }

    /// Apply a certificate step the way the engine stores it.
    fn apply_cert(s: &mut (Stored, Option<i32>), now: CertificateNow, at: DateTime<Utc>) -> Step {
        let step = certificate_step(&s.0, s.1, now, at, REPEAT, SETTLE);
        let stored = &mut s.0;
        match (step, now) {
            (Step::Fire, CertificateNow::At { stage, severity }) => {
                *s = (
                    Stored {
                        condition: Some(Condition::Certificate),
                        severity: Some(severity),
                        since: Some(at),
                        last_notified_at: Some(at),
                        ..Default::default()
                    },
                    Some(stage),
                )
            }
            (Step::Escalate, CertificateNow::At { stage, severity }) => {
                (stored.severity, stored.ok_since, stored.acknowledged, stored.last_notified_at) =
                    (Some(severity), None, false, Some(at));
                s.1 = Some(stage);
            }
            (Step::Change | Step::Reopen, CertificateNow::At { stage, severity }) => {
                (stored.severity, stored.ok_since) = (Some(severity), None);
                s.1 = Some(stage);
            }
            (Step::Recovering, _) => stored.ok_since = Some(at),
            (Step::Recover, _) => *s = (Stored::default(), None),
            (Step::Remind, _) => stored.last_notified_at = Some(at),
            _ => {}
        }
        step
    }

    #[test]
    fn a_certificate_alert_steps_31_30_14_7_expired_renewed() {
        let mut s = (Stored::default(), None);
        let at = |stage: Option<i32>| CertificateNow::of(stage, Severity::Warning);
        assert_eq!(apply_cert(&mut s, at(None), t(0)), Step::Nothing, "31 days: nothing yet");
        assert_eq!(apply_cert(&mut s, at(Some(30)), t(1)), Step::Fire);
        assert_eq!(apply_cert(&mut s, at(Some(30)), t(2)), Step::Nothing, "the same step: told once");
        assert_eq!(apply_cert(&mut s, at(Some(30)), t(600)), Step::Nothing, "no reminders before it expires");
        assert_eq!(apply_cert(&mut s, at(Some(14)), t(601)), Step::Escalate, "14 days: news, the same severity");
        assert_eq!(apply_cert(&mut s, at(Some(14)), t(602)), Step::Nothing);
        s.0.acknowledged = true;
        assert_eq!(apply_cert(&mut s, at(Some(7)), t(603)), Step::Escalate, "7 days: news even when acknowledged");
        assert!(!s.0.acknowledged, "a step ends the acknowledgement");
        assert_eq!(apply_cert(&mut s, at(Some(0)), t(604)), Step::Escalate, "expired");
        assert_eq!(s.0.severity, Some(Severity::Critical), "expired is critical whatever the rule says");
        assert_eq!(apply_cert(&mut s, at(Some(0)), t(605)), Step::Nothing);
        assert_eq!(apply_cert(&mut s, at(Some(0)), t(604 + 240)), Step::Remind, "an expired one reminds");
        assert_eq!(apply_cert(&mut s, at(None), t(900)), Step::Recovering, "renewed");
        assert_eq!(apply_cert(&mut s, at(None), t(902)), Step::Recover);
        assert_eq!(s, (Stored::default(), None));
        assert_eq!(apply_cert(&mut s, CertificateNow::Hold, t(903)), Step::Nothing, "never checked");
    }

    #[test]
    fn a_renewal_still_within_a_step_moves_it_quietly() {
        let mut s = (Stored::default(), None);
        let at = |stage: Option<i32>| CertificateNow::of(stage, Severity::Warning);
        apply_cert(&mut s, at(Some(30)), t(0));
        apply_cert(&mut s, at(Some(7)), t(1));
        assert_eq!(apply_cert(&mut s, at(Some(30)), t(2)), Step::Change, "a short renewal: nobody is told");
        assert_eq!(s.1, Some(30));
        assert_eq!(apply_cert(&mut s, at(Some(14)), t(3)), Step::Escalate, "and its own steps follow");
        // Fine for a moment (the check reached another server behind a balancer), then back.
        assert_eq!(apply_cert(&mut s, at(None), t(4)), Step::Recovering);
        assert_eq!(apply_cert(&mut s, at(Some(14)), t(5)), Step::Reopen);
        assert_eq!(apply_cert(&mut s, at(None), t(6)), Step::Recovering);
        assert_eq!(apply_cert(&mut s, at(Some(7)), t(7)), Step::Escalate, "closer while recovering: news");
    }

    #[test]
    fn certificate_notifications_say_how_long_is_left() {
        let now = t(0);
        let facts = CertificateFacts {
            resource: "empi",
            host: "empi.example.org",
            port: 443,
            not_after: ends_in(14, now),
            earliest: None,
            error: None,
            ours: None,
            pgp: false,
        };
        let summary = certificate_summary(&facts, now);
        assert_eq!(summary, "Certificate of empi.example.org:443 (empi) expires in 14 days, on 2026-10-28.");
        let one = certificate_summary(&CertificateFacts { not_after: ends_in(1, now), ..facts.clone() }, now);
        assert!(one.contains("expires in 1 day, on"), "{one}");
        let expired = certificate_summary(&CertificateFacts { not_after: ends_in(-3, now), ..facts.clone() }, now);
        assert_eq!(expired, "Certificate of empi.example.org:443 (empi) expired on 2026-10-11 (3 days ago).");
        let chain = CertificateFacts { earliest: Some("Example Intermediate"), error: Some("refused"), ..facts };
        let chain = certificate_summary(&chain, now);
        assert!(chain.contains("Example Intermediate's (an intermediate)"), "{chain}");
        assert!(chain.contains("The last check failed (refused)"), "{chain}");

        let n = Notice {
            kind: "escalated",
            id: 9,
            key: "cert:empi:empi.example.org:443",
            interface: "empi",
            destination: Some("empi.example.org:443"),
            condition: Some(Condition::Certificate),
            severity: Some(Severity::Warning),
            since: Some(now),
            at: now,
            summary: &chain,
            environment: "prod",
            zone: crate::zone::Zone::Server,
        };
        assert_eq!(
            n.title(),
            "[Ductus prod] WARNING Certificate of empi.example.org:443 (empi) expires in 14 days, on 2026-10-28"
        );
        assert!(n.body().starts_with(&chain), "{}", n.body());
        assert!(n.body().contains("renew it before then"), "{}", n.body());
        let gone = Notice { summary: &expired, severity: Some(Severity::Critical), ..n.clone() };
        assert!(gone.title().starts_with("[Ductus prod] CRITICAL Certificate of"), "{}", gone.title());
        assert!(gone.body().contains("fail until the server's owner renews it"), "{}", gone.body());
        let renewed = Notice { kind: "recovered", summary: &summary, ..n.clone() };
        assert!(renewed.title().starts_with("[Ductus prod] RECOVERED Certificate of"), "{}", renewed.title());
        assert!(renewed.body().contains("It was renewed"));

        // Ours: where senders meet it, and that renewing it is ours to do.
        let ours = CertificateFacts {
            resource: "ductus-mllp",
            host: "engine-1",
            port: 0,
            ours: Some("0.0.0.0:6661 MLLP over TLS (adt)"),
            error: Some("the private key isn't this certificate's key"),
            ..facts
        };
        let ours = certificate_summary(&ours, now);
        assert_eq!(
            ours,
            "Our certificate ductus-mllp (on engine-1) expires in 14 days, on 2026-10-28. Presented at 0.0.0.0:6661 MLLP over TLS (adt). Its files changed but can't be used (the private key isn't this certificate's key): the engine still presents the one loaded before."
        );
        let n = Notice { summary: &ours, key: "cert:ductus-mllp:engine-1:0", ..n };
        assert!(
            n.title().ends_with("WARNING Our certificate ductus-mllp (on engine-1) expires in 14 days, on 2026-10-28")
        );
        assert!(n.body().contains("Renew it before then: replace its files"), "{}", n.body());

        // An OpenPGP key: what it's used for, the part that ends first, and what to do.
        let key = CertificateFacts {
            resource: "payer",
            host: "engine-1",
            port: 0,
            not_after: ends_in(14, now),
            earliest: Some("its encryption subkey"),
            error: None,
            ours: Some("decrypts files `claims-in` picks up"),
            pgp: true,
        };
        let key = certificate_summary(&key, now);
        assert_eq!(
            key,
            "OpenPGP key payer (on engine-1) expires in 14 days, on 2026-10-28. That's when its encryption subkey ends: extend it, or get a new key, before then. It decrypts files `claims-in` picks up."
        );
        let n = Notice { summary: &key, key: "cert:payer:engine-1:0", ..n };
        assert!(n.body().contains("Replace it before then: extend it (`gpg --quick-set-expire`)"), "{}", n.body());
    }
}
