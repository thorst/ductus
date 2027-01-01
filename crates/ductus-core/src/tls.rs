//! `tls:` on what the engine listens on (MLLP and HTTP sources, the API), and the client
//! certificates it asks for.
//!
//! ```yaml
//! source: { mllp: { port: 6661, tls: { certificate: ductus-mllp } } }
//! source:
//!   mllp:
//!     port: 6662
//!     tls:
//!       certificate: ductus-mllp            # a `certificates:` entry in resources.yaml
//!       clients:                            # senders must present a certificate
//!         ca: hospital-ca                   # issued by this CA (another `certificates:` entry)
//!         subjects: ["CN=bridges*.hospital.org", "O=Quest, OU=Lab"]   # any one; none = any
//! ```
//!
//! A subject pattern is `ATTR=value` parts separated by commas, every part matching (`*` and
//! `?` wildcards, case doesn't matter): `CN`, `O`, `OU`, `C`, `L`, `ST`, `DC`, or `DNS` for the
//! certificate's DNS names. Values can't contain commas.
//!
//! And on what the engine connects to: a server is trusted when the platform trusts it (the
//! system's certificates) or the named CA issued it, and its certificate must cover the host
//! connected to. `certificate` is presented as the client certificate (mTLS).
//!
//! ```yaml
//! destinations: { receiver: { mllp: { host: hie.example.org, port: 7443, tls: true } } }       # the platform's roots
//! destinations: { receiver: { mllp: { host: hie.example.org, port: 7443, tls: { ca: hie-ca, certificate: ductus-client } } } }
//! destinations: { receiver: { http: { url: "https://lab.example.org/orders", ca: lab-ca, certificate: ductus-client } } }
//! apis: { empi: { url: "https://empi.local/api", ca: hospital-ca, certificate: ductus-client } }   # resources.yaml
//! ```

use crate::InterfaceConfig;
use crate::alerts::AlertSettings;
use crate::config::{Destination, Source};
use crate::resources::{CertificateKind, Kind, Resources};
use anyhow::{Result, bail};
use serde::Deserialize;

/// TLS on a connection the engine makes: whom it trusts besides the platform, and the client
/// certificate it presents. Both name `certificates:` entries (a CA, and a pair).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ConnectTls {
    /// A CA to trust for this receiver besides the ones this server trusts: a `certificates:`
    /// entry in resources.yaml holding the CA's certificate, for a receiver whose certificate
    /// comes from a private CA. Default: the system's trusted CAs only. Example: `ca: hie-ca`.
    #[serde(default)]
    pub ca: Option<String>,
    /// The client certificate to present, for receivers that ask for one (mutual TLS): a
    /// `certificates:` entry with its key. Renewing its files takes effect without a restart.
    /// Default: none. Example: `certificate: ductus-client`.
    #[serde(default)]
    pub certificate: Option<String>,
}

impl ConnectTls {
    pub fn new(ca: &Option<String>, certificate: &Option<String>) -> Self {
        Self { ca: ca.clone(), certificate: certificate.clone() }
    }

    /// Whether it names anything (else: the platform's roots, no client certificate).
    pub fn is_set(&self) -> bool {
        self.ca.is_some() || self.certificate.is_some()
    }

    /// How it reads after a connection: ` (hie-ca trusted, client certificate ductus-client)`.
    pub fn describe(&self) -> String {
        let summary = self.summary();
        if summary.is_empty() { summary } else { format!(" ({summary})") }
    }

    /// What it names, for a table: `hie-ca trusted, client certificate ductus-client`; empty when
    /// it names nothing.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        parts.extend(self.ca.as_ref().map(|ca| format!("{ca} trusted")));
        parts.extend(self.certificate.as_ref().map(|c| format!("client certificate {c}")));
        parts.join(", ")
    }
}

/// `tls: true` (the platform's roots), `tls: false` (none), or `tls: { ca, certificate }`.
pub fn connect_tls_opt<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<ConnectTls>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        On(bool),
        With(ConnectTls),
    }
    match Option::<serde_yaml_ng::Value>::deserialize(d)? {
        None => Ok(None),
        Some(value) => match Written::deserialize(value.clone()) {
            Ok(Written::On(on)) => Ok(on.then(ConnectTls::default)),
            Ok(Written::With(tls)) => Ok(Some(tls)),
            // Untagged enums lose the reason: read it again as the map, for its own message.
            Err(_) => ConnectTls::deserialize(value)
                .map(Some)
                .map_err(|e| serde::de::Error::custom(format!("tls: `true`, or {{ ca, certificate }}: {e}"))),
        },
    }
}

/// Every connection the engine makes that names `ca` or `certificate`, with where it is: MLLP and
/// HTTP destinations, `apis:`, `ldap:` and `databases:` entries, the alerts' mail server,
/// webhooks and heartbeat, the OTLP collector.
pub fn outbound<'a>(
    configs: impl IntoIterator<Item = &'a InterfaceConfig>,
    resources: &Resources,
    alerts: Option<&AlertSettings>,
    otlp: Option<&crate::telemetry::Otlp>,
) -> Vec<(String, ConnectTls)> {
    let mut all = Vec::new();
    for c in configs {
        if let crate::config::Source::Link(l) = &c.source
            && let Some(signed) = &l.signed
        {
            let ca = ConnectTls::new(&Some(signed.ca.clone()), &None);
            all.push((format!("interface `{}` source.link.signed", c.name), ca));
        }
        for d in c.connections() {
            let tls = match d.connector() {
                Destination::Mllp { tls: Some(t), .. } => t.clone(),
                Destination::Http { ca, certificate, .. } => ConnectTls::new(ca, certificate),
                _ => continue,
            };
            all.push((format!("interface `{}` destination `{}`", c.name, d.name()), tls));
        }
    }
    for (name, api) in &resources.apis {
        all.push((format!("api `{name}` (resources.yaml)"), ConnectTls::new(&api.ca, &api.certificate)));
    }
    for (name, l) in &resources.ldap {
        all.push((format!("ldap `{name}` (resources.yaml)"), ConnectTls::new(&l.ca, &None)));
    }
    for (name, d) in &resources.databases {
        let tls = match d {
            crate::resources::Database::Postgres(c) => c.connect_tls(),
            crate::resources::Database::Sqlserver(c) => c.connect_tls(),
        };
        all.push((format!("database `{name}` (resources.yaml)"), tls));
    }
    if let Some(a) = alerts {
        if let Some(s) = &a.smtp {
            all.push(("alerts.smtp".to_string(), ConnectTls::new(&s.ca, &s.certificate)));
        }
        for (name, channel) in &a.channels {
            if let Some(w) = &channel.webhook {
                all.push((format!("alerts.channels.{name}.webhook"), ConnectTls::new(&w.ca, &w.certificate)));
            }
        }
        if let Some(h) = &a.heartbeat {
            all.push(("alerts.heartbeat".to_string(), ConnectTls::new(&h.ca, &h.certificate)));
        }
    }
    if let Some(o) = otlp {
        all.push(("telemetry.otlp".to_string(), ConnectTls::new(&o.ca, &o.certificate)));
    }
    all.retain(|(_, tls)| tls.is_set());
    all
}

/// Problems with what connections name: names resources.yaml doesn't define, a pair where a CA
/// belongs (`ca`), or a CA where a certificate with its key belongs (`certificate`).
pub fn check_outbound(connections: &[(String, ConnectTls)], resources: &Resources) -> Vec<String> {
    let mut problems = Vec::new();
    for (place, tls) in connections {
        if let Some(ca) = &tls.ca {
            match resources.certificates.get(ca).map(|c| c.kind()) {
                None => problems.push(format!("{place}: ca: {}", missing(resources, ca))),
                Some(CertificateKind::Pair) => problems.push(format!(
                    "{place}: ca: `{ca}` is a certificate with its key; name an entry with `ca_pem` or `ca_file` (the CA that issued the server's certificate)"
                )),
                Some(CertificateKind::Ca) => {}
            }
        }
        if let Some(certificate) = &tls.certificate {
            match resources.certificates.get(certificate).map(|c| c.kind()) {
                None => problems.push(format!("{place}: certificate: {}", missing(resources, certificate))),
                Some(CertificateKind::Ca) => problems.push(format!(
                    "{place}: certificate: `{certificate}` is a CA; a client certificate needs its key (`certificate_file` and `key_file`, or `certificate_pem` and `key_pem`)"
                )),
                Some(CertificateKind::Pair) => {}
            }
        }
    }
    problems
}

/// `tls:` on a listener.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ListenTls {
    /// The certificate this listener presents: a `certificates:` entry in resources.yaml with
    /// the certificate and its key, for the name senders connect to. A certificate the engine
    /// can't use (expired, its key doesn't match) stops the start with the reason; renewed files
    /// are picked up within a minute, without a restart. Required. Example: `certificate:
    /// ductus-mllp`.
    pub certificate: String,
    /// Ask senders for a certificate of their own, and refuse any connection without one that
    /// `ca` issued and, with `subjects`, that names an allowed system. A client certificate says
    /// which system is connecting, beside `allow:`'s where from. Default: no client
    /// certificates asked for. Example: `clients: { ca: hospital-ca, subjects:
    /// ["CN=*.lab.hospital.org"] }`.
    #[serde(default)]
    pub clients: Option<Clients>,
}

impl ListenTls {
    /// What it presents and asks for, for a table: `presents ductus-mllp, clients need a
    /// certificate from hospital-ca`.
    pub fn summary(&self) -> String {
        match &self.clients {
            None => format!("presents {}", self.certificate),
            Some(c) => format!("presents {}, clients need a certificate from {}", self.certificate, c.ca),
        }
    }
}

/// Which client certificates a listener takes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Clients {
    /// The CA that issues senders' certificates: a `certificates:` entry holding the CA's
    /// certificate (`ca_pem` or `ca_file`). Only certificates it issued are taken. Required. Example:
    /// `ca: hospital-ca`.
    pub ca: String,
    /// Which of that CA's certificates are taken: a certificate matching any one pattern. A
    /// pattern is `ATTR=value` parts separated by commas, all of which must match, with `*` and
    /// `?` wildcards and case ignored: `CN`, `O`, `OU`, `C`, `L`, `ST`, `DC`, or `DNS` for the
    /// certificate's DNS names. Needed when the CA issues certificates to more than your senders
    /// (a hospital-wide CA). Default: any certificate the CA issued. Example: `subjects:
    /// ["CN=bridges*.hospital.org", "O=Quest, OU=Lab"]`.
    #[serde(default)]
    pub subjects: Vec<String>,
}

/// The attributes a subject pattern may name.
const ATTRIBUTES: [&str; 8] = ["CN", "O", "OU", "C", "L", "ST", "DC", "DNS"];

/// One `subjects:` entry, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectPattern {
    /// (attribute in upper case, pattern in lower case), all of which must match.
    parts: Vec<(String, String)>,
}

impl SubjectPattern {
    pub fn parse(text: &str) -> Result<Self> {
        let mut parts = Vec::new();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let Some((attribute, value)) = part.split_once('=') else {
                bail!("subject `{text}`: write each part as ATTR=value, like CN=bridges*.hospital.org");
            };
            let attribute = attribute.trim().to_ascii_uppercase();
            if !ATTRIBUTES.contains(&attribute.as_str()) {
                bail!("subject `{text}`: `{attribute}` isn't one of {}", ATTRIBUTES.join(", "));
            }
            let value = value.trim();
            if value.is_empty() {
                bail!("subject `{text}`: `{attribute}=` needs a value (`*` for any)");
            }
            parts.push((attribute, value.to_lowercase()));
        }
        if parts.is_empty() {
            bail!("a subject pattern can't be empty");
        }
        Ok(Self { parts })
    }

    /// Whether a certificate with these subject attributes and DNS names matches: every part
    /// must match one of the certificate's values for its attribute.
    pub fn matches(&self, presented: &Presented) -> bool {
        self.parts.iter().all(|(attribute, pattern)| {
            let mut values: Box<dyn Iterator<Item = &String>> = if attribute == "DNS" {
                Box::new(presented.dns.iter())
            } else {
                Box::new(presented.subject.iter().filter(|(a, _)| a == attribute).map(|(_, v)| v))
            };
            values.any(|v| crate::glob(pattern, &v.to_lowercase()))
        })
    }
}

/// What a client certificate says about who it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Presented {
    /// Subject attributes in upper case (`CN`, `O`, ...) with their values.
    pub subject: Vec<(String, String)>,
    /// DNS names (subject alternative names).
    pub dns: Vec<String>,
}

/// Whether `presented` is allowed by `subjects` (none: everyone the CA issued).
pub fn allowed(subjects: &[SubjectPattern], presented: &Presented) -> bool {
    subjects.is_empty() || subjects.iter().any(|s| s.matches(presented))
}

/// Every listener's `tls`, with where it is (`interface `adt``, `api`).
pub fn listeners<'a>(
    configs: impl IntoIterator<Item = &'a InterfaceConfig>,
    api: Option<&ListenTls>,
) -> Vec<(String, ListenTls)> {
    let mut all: Vec<(String, ListenTls)> = configs
        .into_iter()
        .filter_map(|c| match &c.source {
            Source::Mllp { tls: Some(t), .. } | Source::Http { tls: Some(t), .. } => {
                Some((format!("interface `{}`", c.name), t.clone()))
            }
            _ => None,
        })
        .collect();
    all.extend(api.map(|t| ("api (ductus.yaml)".to_string(), t.clone())));
    all
}

/// One place the engine presents a `certificates:` pair: a TLS listener (to its senders), or a
/// connection it makes (as its client certificate).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Presenting {
    /// The `certificates:` entry.
    pub certificate: String,
    /// `0.0.0.0:6661 MLLP over TLS (adt)`, `client certificate to hie.example.org:7443 (adt → hie)`.
    pub place: String,
    /// The interface it serves there, if one (the API and resources.yaml entries serve none).
    pub interface: Option<String>,
}

/// Every place the engine presents a pair, sorted by certificate: listeners with `tls`
/// (interfaces sharing an HTTP port are one place), the API's (`api`: its address and `tls`), and
/// connections naming a client `certificate`.
pub fn presented<'a>(
    configs: impl IntoIterator<Item = &'a InterfaceConfig>,
    api: Option<(&str, u16, &ListenTls)>,
    resources: &Resources,
    alerts: Option<&AlertSettings>,
) -> Vec<Presenting> {
    let mut all: Vec<Presenting> = Vec::new();
    let mut add = |certificate: &str, place: String, interface: Option<&str>| {
        all.push(Presenting { certificate: certificate.into(), place, interface: interface.map(str::to_string) })
    };
    // HTTP interfaces on one port share its listener (and `tls`): one place, naming them all.
    let mut ports: Vec<(&str, String, Vec<&str>)> = Vec::new();
    for c in configs {
        match &c.source {
            Source::Mllp { host, port, tls: Some(t), .. } => {
                add(&t.certificate, format!("{host}:{port} MLLP over TLS ({})", c.name), Some(&c.name))
            }
            Source::Http { host, port, tls: Some(t), .. } => {
                let address = format!("{host}:{port}");
                match ports.iter_mut().find(|(_, a, _)| *a == address) {
                    Some((_, _, names)) => names.push(&c.name),
                    None => ports.push((&t.certificate, address, vec![&c.name])),
                }
            }
            _ => {}
        }
        for d in c.connections() {
            let name = d.name();
            let (tls, to) = match d.connector() {
                Destination::Mllp { host, port, tls: Some(t), .. } => (t.clone(), format!("{host}:{port}")),
                Destination::Http { url: Some(url), ca, certificate, .. } => {
                    let to = crate::resources::Endpoint::from_url(url).map(|e| format!("{}:{}", e.host, e.port));
                    (ConnectTls::new(ca, certificate), to.unwrap_or_default())
                }
                _ => continue,
            };
            if let Some(certificate) = &tls.certificate {
                let label = format!("{} → {name}", c.name);
                add(certificate, format!("client certificate to {to} ({label})"), Some(&c.name));
            }
        }
    }
    for (certificate, address, names) in ports {
        let only = (names.len() == 1).then(|| names[0]);
        add(certificate, format!("{address} HTTPS ({})", names.join(", ")), only);
    }
    if let Some((host, port, t)) = api {
        add(&t.certificate, format!("{host}:{port} HTTPS (the REST API and web UI)"), None);
    }
    for (name, a) in &resources.apis {
        if let Some(certificate) = &a.certificate {
            add(certificate, format!("client certificate to api {name}"), None);
        }
    }
    for (name, d) in &resources.databases {
        if let crate::resources::Database::Postgres(c) = d
            && let Some(certificate) = &c.certificate
        {
            add(certificate, format!("client certificate to database {name}"), None);
        }
    }
    if let Some(a) = alerts {
        let mut uses: Vec<(&Option<String>, String)> = Vec::new();
        uses.extend(a.smtp.iter().map(|s| (&s.certificate, "the alerts' mail server".to_string())));
        for (name, channel) in &a.channels {
            uses.extend(channel.webhook.iter().map(|w| (&w.certificate, format!("the {name} webhook (alerts)"))));
        }
        uses.extend(a.heartbeat.iter().map(|h| (&h.certificate, "the heartbeat (alerts)".to_string())));
        for (certificate, to) in uses {
            if let Some(certificate) = certificate {
                add(certificate, format!("client certificate to {to}"), None);
            }
        }
    }
    all.sort();
    all
}

/// Problems with `tls:` across a project: names resources.yaml doesn't define, a CA where a
/// certificate with its key belongs (or the other way round), and subject patterns that don't
/// parse.
pub fn check(listeners: &[(String, ListenTls)], resources: &Resources) -> Vec<String> {
    let mut problems = Vec::new();
    for (place, tls) in listeners {
        match resources.certificates.get(&tls.certificate).map(|c| c.kind()) {
            None => problems.push(format!("{place}: tls.certificate: {}", missing(resources, &tls.certificate))),
            Some(CertificateKind::Ca) => problems.push(format!(
                "{place}: tls.certificate: `{}` is a CA; a listener needs a certificate with its key (`certificate_file` and `key_file`, or `certificate_pem` and `key_pem`)",
                tls.certificate
            )),
            Some(CertificateKind::Pair) => {}
        }
        let Some(clients) = &tls.clients else { continue };
        match resources.certificates.get(&clients.ca).map(|c| c.kind()) {
            None => problems.push(format!("{place}: tls.clients.ca: {}", missing(resources, &clients.ca))),
            Some(CertificateKind::Pair) => problems.push(format!(
                "{place}: tls.clients.ca: `{}` is a certificate with its key; name an entry with `ca_pem` or `ca_file`",
                clients.ca
            )),
            Some(CertificateKind::Ca) => {}
        }
        for subject in &clients.subjects {
            if let Err(e) = SubjectPattern::parse(subject) {
                problems.push(format!("{place}: tls.clients.subjects: {e}"));
            }
        }
    }
    problems
}

fn missing(resources: &Resources, name: &str) -> String {
    resources.missing(Kind::Certificate, name).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presented(subject: &[(&str, &str)], dns: &[&str]) -> Presented {
        Presented {
            subject: subject.iter().map(|(a, v)| (a.to_string(), v.to_string())).collect(),
            dns: dns.iter().map(|d| d.to_string()).collect(),
        }
    }

    #[test]
    fn subject_patterns_match_every_part() {
        let bridges = presented(&[("CN", "Bridges01.Hospital.org"), ("O", "Hospital"), ("OU", "IT")], &["b1.local"]);
        let quest = presented(&[("CN", "lab-feed"), ("O", "Quest"), ("OU", "Lab")], &[]);
        let p = |t: &str| SubjectPattern::parse(t).unwrap();
        assert!(p("CN=bridges*.hospital.org").matches(&bridges), "case doesn't matter");
        assert!(!p("CN=bridges*.hospital.org").matches(&quest));
        assert!(p("O=Quest, OU=Lab").matches(&quest));
        assert!(!p("O=Quest, OU=Billing").matches(&quest), "every part must match");
        assert!(p("dns=b?.local").matches(&bridges));
        assert!(!p("DNS=*").matches(&quest), "no DNS names: a DNS part can't match");
        assert!(p("OU=*").matches(&bridges));

        let subjects = [p("CN=bridges*"), p("O=Quest")];
        assert!(allowed(&subjects, &bridges) && allowed(&subjects, &quest));
        assert!(!allowed(&subjects, &presented(&[("CN", "someone")], &[])));
        assert!(allowed(&[], &presented(&[], &[])), "no patterns: any certificate the CA issued");
    }

    #[test]
    fn bad_subject_patterns_say_what_to_write() {
        let err = |t: &str| SubjectPattern::parse(t).unwrap_err().to_string();
        assert!(err("bridges01").contains("write each part as ATTR=value"));
        assert!(err("SERIAL=1").contains("`SERIAL` isn't one of CN, O"));
        assert!(err("CN=").contains("needs a value"));
        assert!(err(" , ").contains("can't be empty"));
    }

    #[test]
    fn checks_what_each_listener_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("resources.yaml"),
            "certificates:\n  mllp: { certificate_pem: CERT, key_pem: KEY }\n  hospital-ca: { ca_pem: CA }\n",
        )
        .unwrap();
        let resources = Resources::load(dir.path(), &crate::Environment::with_variables("dev", &[])).unwrap();
        let tls = |certificate: &str, ca: Option<&str>, subjects: &[&str]| ListenTls {
            certificate: certificate.into(),
            clients: ca.map(|ca| Clients { ca: ca.into(), subjects: subjects.iter().map(|s| s.to_string()).collect() }),
        };
        let good = tls("mllp", Some("hospital-ca"), &["CN=x*"]);
        let swapped = tls("hospital-ca", Some("mllp"), &["nonsense"]);
        let unknown = tls("nope", Some("nope-ca"), &[]);
        let problems = check(
            &[("interface `a`".into(), good), ("interface `b`".into(), swapped), ("api (ductus.yaml)".into(), unknown)],
            &resources,
        );
        assert_eq!(
            problems,
            [
                "interface `b`: tls.certificate: `hospital-ca` is a CA; a listener needs a certificate with its key (`certificate_file` and `key_file`, or `certificate_pem` and `key_pem`)",
                "interface `b`: tls.clients.ca: `mllp` is a certificate with its key; name an entry with `ca_pem` or `ca_file`",
                "interface `b`: tls.clients.subjects: subject `nonsense`: write each part as ATTR=value, like CN=bridges*.hospital.org",
                "api (ductus.yaml): tls.certificate: no certificate named `nope` in resources.yaml (defined: hospital-ca, mllp)",
                "api (ductus.yaml): tls.clients.ca: no certificate named `nope-ca` in resources.yaml (defined: hospital-ca, mllp)",
            ]
        );
    }

    #[test]
    fn mllp_destinations_take_tls_true_or_names() {
        let destination = |tls: &str| -> std::result::Result<Destination, String> {
            let yaml = format!(
                "name: x\nsource: {{ mllp: {{ port: 1 }} }}\ndestinations: {{ receiver: {{ mllp: {{ host: h, port: 2{tls} }} }} }}\n"
            );
            serde_yaml_ng::from_str::<InterfaceConfig>(&yaml)
                .map(|c| c.destinations.into_values().next().unwrap().connector)
                .map_err(|e| e.to_string())
        };
        let tls = |d: Destination| match d {
            Destination::Mllp { tls, .. } => tls,
            _ => panic!("an MLLP destination"),
        };
        assert_eq!(tls(destination("").unwrap()), None);
        assert_eq!(tls(destination(", tls: false").unwrap()), None);
        assert_eq!(tls(destination(", tls: true").unwrap()), Some(ConnectTls::default()));
        assert_eq!(
            tls(destination(", tls: { ca: hie-ca, certificate: ours }").unwrap()),
            Some(ConnectTls { ca: Some("hie-ca".into()), certificate: Some("ours".into()) })
        );
        let err = destination(", tls: { ca: hie-ca, cert: ours }").unwrap_err();
        assert!(err.contains("tls: `true`, or { ca, certificate }") && err.contains("unknown field `cert`"), "{err}");
    }

    #[test]
    fn checks_what_each_connection_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("resources.yaml"),
            "certificates:\n  ours: { certificate_pem: CERT, key_pem: KEY }\n  hie-ca: { ca_pem: CA }\napis:\n  empi: { url: 'https://empi', ca: ours }\nldap:\n  corp: { url: 'ldaps://dc1', ca: hie-ca }\n",
        )
        .unwrap();
        let resources = Resources::load(dir.path(), &crate::Environment::with_variables("dev", &[])).unwrap();
        let config: InterfaceConfig = serde_yaml_ng::from_str(
            "name: adt\nsource: { mllp: { port: 1 } }\ndestinations:\n  hie: { mllp: { host: h, port: 2, tls: { ca: hie-ca, certificate: hie-ca } } }\n  plain: { mllp: { host: h, port: 3, tls: true } }\n  lab: { http: { url: 'https://lab/x', certificate: nope } }\n",
        )
        .unwrap();
        let alerts: AlertSettings = serde_yaml_ng::from_str(
            "smtp: { host: m, from: d@example.org, ca: hie-ca }\nchannels:\n  chat: { webhook: { url: 'https://chat/h', certificate: ours } }\n",
        )
        .unwrap();
        let otlp: crate::telemetry::Otlp =
            serde_yaml_ng::from_str("{ endpoint: 'https://otel:4318', ca: hie-ca, certificate: gone }").unwrap();
        let connections = outbound([&config], &resources, Some(&alerts), Some(&otlp));
        assert_eq!(
            connections.iter().map(|(place, _)| place.as_str()).collect::<Vec<_>>(),
            [
                "interface `adt` destination `hie`",
                "interface `adt` destination `lab`",
                "api `empi` (resources.yaml)",
                "ldap `corp` (resources.yaml)",
                "alerts.smtp",
                "alerts.channels.chat.webhook",
                "telemetry.otlp",
            ],
            "`tls: true` names nothing to check"
        );
        assert_eq!(
            check_outbound(&connections, &resources),
            [
                "interface `adt` destination `hie`: certificate: `hie-ca` is a CA; a client certificate needs its key (`certificate_file` and `key_file`, or `certificate_pem` and `key_pem`)",
                "interface `adt` destination `lab`: certificate: no certificate named `nope` in resources.yaml (defined: hie-ca, ours)",
                "api `empi` (resources.yaml): ca: `ours` is a certificate with its key; name an entry with `ca_pem` or `ca_file` (the CA that issued the server's certificate)",
                "telemetry.otlp: certificate: no certificate named `gone` in resources.yaml (defined: hie-ca, ours)",
            ]
        );
    }

    #[test]
    fn lists_where_each_pair_is_presented() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("resources.yaml"),
            "certificates:\n  mllp: { certificate_pem: C, key_pem: K }\n  client: { certificate_pem: C, key_pem: K }\n  ca: { ca_pem: CA }\napis:\n  empi: { url: 'https://empi/x', certificate: client }\n  plain: { url: 'https://p/x' }\n",
        )
        .unwrap();
        let resources = Resources::load(dir.path(), &crate::Environment::with_variables("dev", &[])).unwrap();
        let config = |yaml: &str| serde_yaml_ng::from_str::<InterfaceConfig>(yaml).unwrap();
        let configs = [
            config(
                "name: adt\nsource: { mllp: { port: 6661, tls: { certificate: mllp, clients: { ca: ca } } } }\ndestinations:\n  hie: { mllp: { host: hie.org, port: 7443, tls: { certificate: client } } }\n  lab: { mllp: { host: lab, port: 1, tls: true } }\n",
            ),
            config(
                "name: orders\nsource: { http: { port: 8443, path: /o, tls: { certificate: mllp } } }\ndestinations: { files: { file: { dir: o } } }",
            ),
            config(
                "name: results\nsource: { http: { port: 8443, path: /r, tls: { certificate: mllp } } }\ndestinations: { files: { file: { dir: o } } }",
            ),
            config("name: plain\nsource: { mllp: { port: 6662 } }\ndestinations: { files: { file: { dir: o } } }"),
        ];
        let alerts: AlertSettings = serde_yaml_ng::from_str(
            "smtp: { host: m, from: d@example.org, certificate: client }\nheartbeat: { url: 'https://hb/x', every: 1m }\n",
        )
        .unwrap();
        let api = ListenTls { certificate: "mllp".into(), clients: None };
        let shown: Vec<_> = super::presented(&configs, Some(("0.0.0.0", 7700, &api)), &resources, Some(&alerts))
            .into_iter()
            .map(|p| (p.certificate, p.place, p.interface))
            .collect();
        let row = |c: &str, place: &str, i: Option<&str>| (c.to_string(), place.to_string(), i.map(str::to_string));
        assert_eq!(
            shown,
            [
                row("client", "client certificate to api empi", None),
                row("client", "client certificate to hie.org:7443 (adt → hie)", Some("adt")),
                row("client", "client certificate to the alerts' mail server", None),
                row("mllp", "0.0.0.0:6661 MLLP over TLS (adt)", Some("adt")),
                row("mllp", "0.0.0.0:7700 HTTPS (the REST API and web UI)", None),
                row("mllp", "0.0.0.0:8443 HTTPS (orders, results)", None),
            ],
            "one place per shared HTTP port; nothing for plain listeners or `tls: true`"
        );
    }
}
