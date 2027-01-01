//! `ductus assets`: every shared thing a project has (resources.yaml's entries and shared code),
//! what uses each and how, and what those feed. `impact` starts from a vendor or a host; this
//! starts from the thing itself, and lists what nothing uses.
//!
//! It reads what's configured and what code names (`db("...")`, `api("...")`, imports), passed in
//! by the caller: nothing is run or connected to.

use crate::InterfaceConfig;
use crate::about::{System, given};
use crate::config::{Destination, Source};
use crate::resources::{Database, Kind, Resources};
use crate::settings::Settings;
use crate::tls::ConnectTls;
use std::collections::{BTreeMap, BTreeSet};

/// What an asset is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AssetKind {
    /// A resources.yaml entry.
    Resource(Kind),
    /// A shared TypeScript file: outside every interface's folder.
    Code,
}

impl AssetKind {
    /// Every kind, in the order reports list them.
    pub const ALL: [AssetKind; 7] = [
        AssetKind::Resource(Kind::Database),
        AssetKind::Resource(Kind::Api),
        AssetKind::Resource(Kind::Sftp),
        AssetKind::Resource(Kind::Ldap),
        AssetKind::Resource(Kind::Certificate),
        AssetKind::Resource(Kind::Pgp),
        AssetKind::Code,
    ];

    /// The word the API and the command take: `database`, `api`, `sftp`, `ldap`, `certificate`,
    /// `pgp`, `code`.
    pub fn slug(self) -> &'static str {
        match self {
            AssetKind::Resource(Kind::Database) => "database",
            AssetKind::Resource(Kind::Api) => "api",
            AssetKind::Resource(Kind::Sftp) => "sftp",
            AssetKind::Resource(Kind::Ldap) => "ldap",
            AssetKind::Resource(Kind::Certificate) => "certificate",
            AssetKind::Resource(Kind::Pgp) => "pgp",
            AssetKind::Code => "code",
        }
    }

    /// From its slug, or as reports name it (`sftp server`).
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.slug() == text || k.label() == text)
    }

    /// How a report names one: `database`, `sftp server`, `shared code`.
    pub fn label(self) -> &'static str {
        match self {
            AssetKind::Resource(kind) => kind.label(),
            AssetKind::Code => "shared code",
        }
    }
}

/// What a project's code uses, by interface: found without running it (`ductus_runtime::project`).
#[derive(Debug, Clone, Default)]
pub struct Code {
    /// Each `db("...")`/`api("...")` an interface's code reaches, with the first place it's
    /// written (`lib/patients.ts:12`, relative to the project).
    pub references: BTreeMap<String, Vec<(Kind, String, String)>>,
    /// Every shared file by its path in the project (`lib/codes.ts`), with the interfaces that load
    /// it: each one's shared file it comes through, or None when the interface's own code imports it.
    pub shared: BTreeMap<String, BTreeMap<String, Option<String>>>,
    /// What each shared file exports (values; types aren't listed), in the file's order.
    pub exports: BTreeMap<String, Vec<Export>>,
}

/// Something a shared file exports, and who imports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Export {
    pub name: String,
    pub line: u32,
    /// What its `@deprecated` comment says (empty when it says only that).
    pub deprecated: Option<String>,
    /// Its parameters and result, or its type, as written.
    pub shape: Option<String>,
    /// The interfaces whose code, or a shared file they load, imports it.
    pub users: BTreeSet<String>,
    /// Files that import it and that no interface loads: its tests, unused code.
    pub others: BTreeSet<String>,
    /// The rest of its own file uses it.
    pub inside: bool,
}

impl Export {
    /// No interface's code imports it, and neither does the file itself.
    pub fn is_unused(&self) -> bool {
        self.users.is_empty() && !self.inside
    }
}

/// One way an interface uses an asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub interface: String,
    /// Who to ask: the destination's own owner where it names one, else the interface's. Or empty.
    pub owner: String,
    /// `source`, `destination lab`, `code (lib/patients.ts:12)`, `certificate its listener presents`.
    pub how: String,
}

/// An interface fed by a user through routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fed {
    pub interface: String,
    pub owner: String,
    /// The route to it, from the user: `adt → billing`.
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub kind: AssetKind,
    pub name: String,
    pub system: System,
    /// Its own `owner:`, or empty (shared code has none).
    pub owner: String,
    /// Hosts and ports it connects to.
    pub endpoints: Vec<String>,
    /// By interface, in the interfaces' order; each interface's ways together.
    pub uses: Vec<Use>,
    /// What uses it that isn't an interface: `sign-in (auth.ldap)`, `the API's listener`.
    pub engine: Vec<String>,
    /// Interfaces its users feed through routes and that don't use it themselves.
    pub fed: Vec<Fed>,
    /// Shared code: what the file exports.
    pub exports: Vec<Export>,
}

impl Asset {
    /// The interfaces that use it, each once.
    pub fn users(&self) -> BTreeSet<&str> {
        self.uses.iter().map(|u| u.interface.as_str()).collect()
    }

    /// Nothing found uses it: no interface and not the engine.
    pub fn is_unused(&self) -> bool {
        self.uses.is_empty() && self.engine.is_empty()
    }

    /// The exports nothing uses, of a file something does (one nothing loads is unused itself).
    pub fn unused_exports(&self) -> impl Iterator<Item = &Export> {
        let used = !self.is_unused();
        self.exports.iter().filter(move |e| used && e.is_unused())
    }
}

/// What ductus.yaml itself uses: an entry no interface may name, and what for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineUse {
    pub kind: Kind,
    pub name: String,
    /// `people sign in with it (auth.ldap)`.
    pub how: String,
}

/// What `settings` use of resources.yaml: the sign-in directory, and the certificates of the API's
/// and the link's listeners, alerts and telemetry (the last two read for the environment).
pub fn engine_uses(
    settings: &Settings,
    alerts: Option<&crate::alerts::AlertSettings>,
    otlp: Option<&crate::telemetry::Otlp>,
) -> Vec<EngineUse> {
    let mut out = Vec::new();
    let mut add = |kind: Kind, name: &str, how: String| out.push(EngineUse { kind, name: name.to_string(), how });
    if let Some(l) = &settings.auth.ldap {
        add(Kind::Ldap, &l.resource, "people sign in with it (auth.ldap)".into());
    }
    let listeners = [
        (settings.api.tls.as_ref(), "the API and web UI", "api.tls"),
        (settings.link.as_ref().map(|l| &l.tls), "the Ductus link's listener", "link.tls"),
    ];
    for (tls, what, setting) in listeners {
        let Some(tls) = tls else { continue };
        add(Kind::Certificate, &tls.certificate, format!("presented by {what} ({setting})"));
        if let Some(clients) = &tls.clients {
            add(Kind::Certificate, &clients.ca, format!("checks who connects to {what} ({setting})"));
        }
    }
    for (place, tls) in crate::tls::outbound([], &Resources::default(), alerts, otlp) {
        if let Some(ca) = &tls.ca {
            add(Kind::Certificate, ca, format!("trusted by {place}"));
        }
        if let Some(certificate) = &tls.certificate {
            add(Kind::Certificate, certificate, format!("presented by {place}"));
        }
    }
    out
}

type Key = (AssetKind, String);

/// Every asset of the project, by kind and then name. A name an interface uses that nothing defines
/// isn't one (`ductus validate` says so).
pub fn assets<'a>(
    configs: impl IntoIterator<Item = &'a InterfaceConfig>,
    resources: &Resources,
    code: &Code,
    engine: &[EngineUse],
) -> Vec<Asset> {
    let configs: Vec<&InterfaceConfig> = configs.into_iter().collect();
    let mut uses: BTreeMap<Key, Vec<Use>> = BTreeMap::new();
    for c in &configs {
        for (key, owner, how) in interface_uses(c, code) {
            let list = uses.entry(key).or_default();
            let u = Use { interface: c.name.clone(), owner: owner.to_string(), how };
            if !list.contains(&u) {
                list.push(u);
            }
        }
    }
    let mut own: BTreeMap<Key, Vec<String>> = BTreeMap::new();
    for u in engine {
        own.entry((AssetKind::Resource(u.kind), u.name.clone())).or_default().push(u.how.clone());
    }

    // A connection's CA and client certificate are used by whatever uses the connection.
    for (kind, holder, tls) in connections(resources) {
        let of = (AssetKind::Resource(kind), holder.to_string());
        let named = [(tls.ca, "trusted by"), (tls.certificate, "presented by")];
        for (certificate, what) in named.into_iter().filter_map(|(c, what)| Some((c?, what))) {
            let what = format!("{what} {} {holder}", kind.label());
            let users = uses.get(&of).cloned().unwrap_or_default();
            let engine = own.get(&of).cloned().unwrap_or_default();
            let to = (AssetKind::Resource(Kind::Certificate), certificate);
            let own = own.entry(to.clone()).or_default();
            if users.is_empty() && engine.is_empty() {
                own.push(format!("{what}, which nothing uses"));
            }
            own.extend(engine.into_iter().map(|how| format!("{what}: {how}")));
            let list = uses.entry(to).or_default();
            for u in users {
                let u = Use { how: what.clone(), ..u };
                if !list.contains(&u) {
                    list.push(u);
                }
            }
        }
    }

    let order: BTreeMap<&str, usize> = configs.iter().enumerate().map(|(n, c)| (c.name.as_str(), n)).collect();
    let mut all = Vec::new();
    let mut add = |kind: AssetKind, name: &str, system: System, owner: &str, endpoints: Vec<String>| {
        let key = (kind, name.to_string());
        let mut uses = uses.remove(&key).unwrap_or_default();
        uses.sort_by_key(|u| order.get(u.interface.as_str()).copied());
        let fed = fed(&configs, uses.iter().map(|u| u.interface.as_str()).collect());
        all.push(Asset {
            kind,
            name: name.to_string(),
            system,
            owner: owner.to_string(),
            endpoints,
            uses,
            engine: own.remove(&key).unwrap_or_default(),
            fed,
            exports: match kind {
                AssetKind::Code => code.exports.get(name).cloned().unwrap_or_default(),
                AssetKind::Resource(_) => Vec::new(),
            },
        });
    };
    for (kind, name, _) in resources.customs() {
        let endpoints = resources.endpoints(kind, name).iter().map(ToString::to_string).collect();
        let owner = resources.owner_of(kind, name).unwrap_or("");
        add(AssetKind::Resource(kind), name, resources.system(kind, name), owner, endpoints);
    }
    for path in code.shared.keys() {
        add(AssetKind::Code, path, System::default(), "", Vec::new());
    }
    all.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    all
}

/// Every asset `c` names itself: which, who to ask, and how.
fn interface_uses<'c>(c: &'c InterfaceConfig, code: &Code) -> Vec<(Key, &'c str, String)> {
    let owner = given(&c.about.owner).unwrap_or("");
    let resource = |kind: Kind, name: &str| (AssetKind::Resource(kind), name.to_string());
    let mut out: Vec<(Key, &str, String)> = Vec::new();
    match &c.source {
        Source::Sftp(f) => {
            out.extend(f.server.iter().map(|s| (resource(Kind::Sftp, s), owner, "source".to_string())));
        }
        Source::Link(l) => out.extend(l.signed.iter().map(|s| {
            (resource(Kind::Certificate, &s.ca), owner, "checks who signed the messages its link brings".to_string())
        })),
        Source::Mllp { tls: Some(t), .. } | Source::Http { tls: Some(t), .. } => {
            out.push((resource(Kind::Certificate, &t.certificate), owner, "presented by its listener".into()));
            if let Some(clients) = &t.clients {
                let how = "checks who connects to its listener";
                out.push((resource(Kind::Certificate, &clients.ca), owner, how.into()));
            }
        }
        _ => {}
    }
    for d in c.connections() {
        let who = given(&d.destination.owner).unwrap_or(owner);
        let role = format!("destination {}", d.name());
        if let Some((kind, name)) = d.destination.resource() {
            out.push((resource(kind, name), who, role.clone()));
        }
        let tls = match d.connector() {
            Destination::Mllp { tls: Some(t), .. } => t.clone(),
            Destination::Http { ca, certificate, .. } => ConnectTls::new(ca, certificate),
            Destination::Ductus(l) => l.tls.clone(),
            _ => ConnectTls::default(),
        };
        out.extend(tls.ca.iter().map(|ca| (resource(Kind::Certificate, ca), who, format!("trusted by {role}"))));
        let presented = tls.certificate.iter();
        out.extend(presented.map(|p| (resource(Kind::Certificate, p), who, format!("presented by {role}"))));
    }
    for u in crate::pgp::uses([c]) {
        let place = u.place.replace('`', "");
        let who = c.connections().find(|d| place == format!("destination {}", d.name()));
        let who = who.and_then(|d| given(&d.destination.owner)).unwrap_or(owner);
        out.push((resource(Kind::Pgp, u.key), who, format!("{place} ({})", u.what.setting())));
    }
    for (kind, name, place) in code.references.get(&c.name).into_iter().flatten() {
        out.push((resource(*kind, name), owner, format!("code ({place})")));
    }
    for db in c.dedicated_pools.keys() {
        out.push((resource(Kind::Database, db), owner, "dedicated_pools".into()));
    }
    for (path, users) in &code.shared {
        if let Some(through) = users.get(&c.name) {
            let exports = code.exports.get(path).into_iter().flatten();
            let names: Vec<&str> = exports.filter(|e| e.users.contains(&c.name)).map(|e| e.name.as_str()).collect();
            let names = if names.is_empty() { String::new() } else { format!(": {}", names.join(", ")) };
            let how = match through {
                None => format!("imports it{names}"),
                Some(other) => format!("through {other}{names}"),
            };
            out.push(((AssetKind::Code, path.clone()), owner, how));
        }
    }
    out
}

/// Each resources.yaml entry that names a CA or a client certificate for its connections.
fn connections(resources: &Resources) -> Vec<(Kind, &str, ConnectTls)> {
    let mut all: Vec<(Kind, &str, ConnectTls)> = Vec::new();
    all.extend(resources.databases.iter().map(|(n, d)| {
        let tls = match d {
            Database::Postgres(c) => c.connect_tls(),
            Database::Sqlserver(c) => c.connect_tls(),
        };
        (Kind::Database, n.as_str(), tls)
    }));
    all.extend(resources.apis.iter().map(|(n, a)| (Kind::Api, n.as_str(), a.tls())));
    all.extend(resources.ldap.iter().map(|(n, l)| (Kind::Ldap, n.as_str(), ConnectTls::new(&l.ca, &None))));
    all.retain(|(_, _, tls)| tls.is_set());
    all
}

/// The interfaces `users` feed through routes, that aren't users themselves: nearest first.
fn fed(configs: &[&InterfaceConfig], users: BTreeSet<&str>) -> Vec<Fed> {
    let by_name: BTreeMap<&str, &InterfaceConfig> = configs.iter().map(|c| (c.name.as_str(), *c)).collect();
    let mut seen = users.clone();
    let mut queue: std::collections::VecDeque<(&str, String)> = users.into_iter().map(|u| (u, u.to_string())).collect();
    let mut out = Vec::new();
    while let Some((from, path)) = queue.pop_front() {
        let Some(c) = by_name.get(from) else { continue };
        for target in c.destinations().filter_map(|(_, d)| d.route()) {
            let Some(t) = by_name.get(target) else { continue };
            if !seen.insert(&t.name) {
                continue;
            }
            let path = format!("{path} → {target}");
            out.push(Fed {
                interface: target.to_string(),
                owner: given(&t.about.owner).unwrap_or("").to_string(),
                path: path.clone(),
            });
            queue.push_back((&t.name, path));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(yaml: &str) -> InterfaceConfig {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    fn project() -> (Vec<InterfaceConfig>, Resources, Code) {
        let configs = vec![
            config(
                r#"
name: adt-in
source: { mllp: { port: 6661, tls: { certificate: ductus-mllp, clients: { ca: hospital-ca } } } }
about: { owner: Integration team }
destinations:
  billing: { interface: billing }
  hie: { http: { api: hie }, owner: HIE team }
"#,
            ),
            config(
                r#"
name: billing
source: internal
about: { owner: Billing team }
destinations: { claims: { interface: claims } }
"#,
            ),
            config(
                r#"
name: claims
source: internal
destinations:
  payer: { sftp: { server: payer, dir: /in, pgp: { encrypt: payer-key } } }
"#,
            ),
        ];
        let resources: Resources = serde_yaml_ng::from_str(
            r#"
databases:
  patients: { postgres: { host: db1, database: p, user: u, password: p, ca: hospital-ca, owner: dba@x.org, application: Index } }
  old: { postgres: { host: db2, database: p, user: u, password: p } }
apis:
  hie: { url: "https://hie.example.org/v1", certificate: client }
  unused: { url: "https://x.example.org", ca: old-ca }
sftp: { payer: { host: sftp.payer.com, user: u, password: p } }
ldap: { corp: { url: "ldaps://dc1:636", ca: hospital-ca } }
certificates:
  ductus-mllp: { certificate_file: a, key_file: b }
  client: { certificate_file: a, key_file: b }
  hospital-ca: { ca_file: c }
  old-ca: { ca_file: c }
pgp: { payer-key: { public_key: k } }
"#,
        )
        .unwrap();
        let place = |s: &str| s.to_string();
        let code = Code {
            references: [("adt-in".into(), vec![(Kind::Database, place("patients"), place("lib/patients.ts:12"))])]
                .into(),
            shared: [
                ("lib/patients.ts".into(), [("adt-in".into(), None)].into()),
                ("lib/dates.ts".into(), [("adt-in".into(), Some("lib/patients.ts".into()))].into()),
                ("lib/orphan.ts".into(), BTreeMap::new()),
            ]
            .into(),
            exports: [(
                "lib/patients.ts".into(),
                vec![
                    Export { name: "mrn".into(), users: ["adt-in".to_string()].into(), ..Export::default() },
                    Export { name: "old".into(), others: ["lib/a.test.ts".to_string()].into(), ..Export::default() },
                    Export { name: "pad".into(), inside: true, ..Export::default() },
                ],
            )]
            .into(),
        };
        (configs, resources, code)
    }

    fn all() -> Vec<Asset> {
        let (configs, resources, code) = project();
        let signs_in = EngineUse { kind: Kind::Ldap, name: "corp".into(), how: "sign-in".into() };
        assets(&configs, &resources, &code, &[signs_in])
    }

    fn one(slug: &str, name: &str) -> Asset {
        let kind = AssetKind::parse(slug).unwrap();
        all().into_iter().find(|a| a.kind == kind && a.name == name).unwrap_or_else(|| panic!("no {slug} {name}"))
    }

    fn hows(a: &Asset) -> Vec<String> {
        a.uses.iter().map(|u| format!("{}: {}", u.interface, u.how)).collect()
    }

    #[test]
    fn a_database_shows_who_uses_it_where_and_what_they_feed() {
        let db = one("database", "patients");
        assert_eq!(hows(&db), ["adt-in: code (lib/patients.ts:12)"]);
        assert_eq!((db.owner.as_str(), db.system.application.as_deref()), ("dba@x.org", Some("Index")));
        assert_eq!(db.endpoints, ["db1:5432 Postgres"]);
        let fed: Vec<_> = db.fed.iter().map(|f| (f.path.as_str(), f.owner.as_str())).collect();
        assert_eq!(fed, [("adt-in → billing", "Billing team"), ("adt-in → billing → claims", "")]);
        assert!(!db.is_unused());
    }

    #[test]
    fn a_destination_s_own_owner_is_who_to_ask() {
        let api = one("api", "hie");
        assert_eq!(hows(&api), ["adt-in: destination hie"]);
        assert_eq!(api.uses[0].owner, "HIE team");
        assert_eq!(hows(&one("pgp", "payer-key")), ["claims: destination payer (encrypt)"]);
        assert_eq!(hows(&one("sftp", "payer")), ["claims: destination payer"]);
    }

    #[test]
    fn a_certificate_is_used_by_what_uses_the_connections_that_name_it() {
        let ca = one("certificate", "hospital-ca");
        assert_eq!(hows(&ca), ["adt-in: checks who connects to its listener", "adt-in: trusted by database patients"]);
        assert_eq!(ca.engine, ["trusted by directory corp: sign-in"]);
        assert_eq!(ca.users().len(), 1, "one interface, two ways");
        assert_eq!(hows(&one("certificate", "client")), ["adt-in: presented by api hie"]);
        assert_eq!(hows(&one("certificate", "ductus-mllp")), ["adt-in: presented by its listener"]);
    }

    #[test]
    fn what_nothing_uses_is_said_and_what_an_unused_entry_names_is_not_free_to_delete() {
        let unused: Vec<String> = all().iter().filter(|a| a.is_unused()).map(|a| a.name.clone()).collect();
        assert_eq!(unused, ["old", "unused", "lib/orphan.ts"]);
        assert_eq!(one("certificate", "old-ca").engine, ["trusted by api unused, which nothing uses"]);
    }

    #[test]
    fn shared_code_says_what_it_comes_through() {
        assert_eq!(hows(&one("code", "lib/patients.ts")), ["adt-in: imports it: mrn"]);
        assert_eq!(hows(&one("code", "lib/dates.ts")), ["adt-in: through lib/patients.ts"]);
        let exports = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        let file = one("code", "lib/patients.ts");
        let unused: Vec<String> = file.unused_exports().map(|e| e.name.clone()).collect();
        assert_eq!(unused, exports(&["old"]), "a test's import isn't a use, its own file's is");
    }

    #[test]
    fn routes_that_loop_end() {
        let configs = [
            config(
                "name: a\nsource: internal\ndestinations: { b: { interface: b }, f: { sftp: { server: s, dir: / } } }",
            ),
            config("name: b\nsource: internal\ndestinations: { a: { interface: a } }"),
        ];
        let resources = serde_yaml_ng::from_str("sftp: { s: { host: h, user: u, password: p } }").unwrap();
        let all = assets(&configs, &resources, &Code::default(), &[]);
        assert_eq!(all[0].fed.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a → b"]);
    }

    #[test]
    fn every_kind_s_word_reads_back() {
        for kind in AssetKind::ALL {
            assert_eq!(AssetKind::parse(kind.slug()), Some(kind));
        }
    }
}
