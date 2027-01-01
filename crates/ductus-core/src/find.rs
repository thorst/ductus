//! Search everything a project says (1.4.2, `ductus find`, `GET /find`): names (interfaces,
//! destinations, assets, owners, applications, vendors), variables and secrets by name, settings by
//! line with their key, and code by line. Never a message, and never a secret: a value written out
//! where a secret can be is blanked **before** it's searched, so a search can't even confirm a guess.
//!
//! Pure: callers read the files (`ductus_runtime::project::searched_files`).

use crate::InterfaceConfig;
use crate::assets::{Asset, AssetKind};
use crate::yaml::{self, Entry};
use std::collections::BTreeMap;

/// What a hit is, in the order answers list them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Interface,
    Destination,
    Asset,
    Owner,
    Application,
    Vendor,
    Variable,
    Secret,
    Setting,
    Code,
}

impl Group {
    pub const ALL: [Self; 10] = [
        Group::Interface,
        Group::Destination,
        Group::Asset,
        Group::Owner,
        Group::Application,
        Group::Vendor,
        Group::Variable,
        Group::Secret,
        Group::Setting,
        Group::Code,
    ];

    /// In the API and `--in`.
    pub fn slug(self) -> &'static str {
        match self {
            Group::Interface => "interface",
            Group::Destination => "destination",
            Group::Asset => "asset",
            Group::Owner => "owner",
            Group::Application => "application",
            Group::Vendor => "vendor",
            Group::Variable => "variable",
            Group::Secret => "secret",
            Group::Setting => "setting",
            Group::Code => "code",
        }
    }

    /// As a heading.
    pub fn label(self) -> &'static str {
        match self {
            Group::Interface => "interfaces",
            Group::Destination => "destinations",
            Group::Asset => "assets",
            Group::Owner => "owners",
            Group::Application => "applications",
            Group::Vendor => "vendors",
            Group::Variable => "variables",
            Group::Secret => "secrets",
            Group::Setting => "settings",
            Group::Code => "lines of code",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.slug() == text)
    }

    /// Found in the text of the project's files, which not everyone who may see names may read.
    pub fn is_from_files(self) -> bool {
        matches!(self, Group::Variable | Group::Secret | Group::Setting | Group::Code)
    }
}

/// One thing found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub group: Group,
    /// Its name; a setting's key (`destinations.lab.mllp.host`); empty for a line of code or a comment.
    pub name: String,
    /// More about it: an interface's description, what an asset is, the line itself for settings and code.
    pub detail: String,
    /// The interface it belongs to.
    pub interface: Option<String>,
    /// An asset's kind.
    pub asset: Option<AssetKind>,
    /// The file it's in, relative to the project, and the line (from 1).
    pub place: Option<(String, u32)>,
}

/// What is searched for: every word must be there, ignoring case.
#[derive(Debug, Clone)]
pub struct Words(Vec<String>);

impl Words {
    /// None when there is no word in `text`.
    pub fn new(text: &str) -> Option<Self> {
        let words: Vec<String> = text.to_lowercase().split_whitespace().map(str::to_string).collect();
        (!words.is_empty()).then_some(Self(words))
    }

    fn all_in(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.0.iter().all(|w| text.contains(w))
    }

    fn any_in(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.0.iter().any(|w| text.contains(w))
    }

    /// How well `name` fits, best first: the whole name, its start, somewhere in it; then those
    /// found by their `detail`. None: not found.
    fn rank(&self, name: &str, detail: &str) -> Option<u8> {
        let lower = name.to_lowercase();
        if lower == self.0.join(" ") {
            Some(0)
        } else if self.all_in(name) {
            Some(if lower.starts_with(&self.0[0]) { 1 } else { 2 })
        } else {
            self.all_in(&format!("{name} {detail}")).then_some(3)
        }
    }
}

/// The names that match: interfaces, destinations, assets, owners, applications and vendors, in the
/// groups' order, the best fit first in each.
pub fn names<'a>(words: &Words, configs: impl IntoIterator<Item = &'a InterfaceConfig>, assets: &[Asset]) -> Vec<Hit> {
    let hit = |group, name: &str, detail: String, interface: Option<&str>| Hit {
        group,
        name: name.to_string(),
        detail,
        interface: interface.map(str::to_string),
        asset: None,
        place: None,
    };
    let mut all: Vec<Hit> = Vec::new();
    // Owners and systems: each once, however many times it's written, with how many say it.
    let mut shared: BTreeMap<(Group, String), usize> = BTreeMap::new();
    let mut say = |group: Group, name: &Option<String>| {
        if let Some(name) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            *shared.entry((group, name.to_string())).or_default() += 1;
        }
    };
    for c in configs {
        all.push(hit(Group::Interface, &c.name, c.about.description.clone().unwrap_or_default(), Some(&c.name)));
        say(Group::Owner, &c.about.owner);
        let from = c.about.from.system();
        for s in [&from, &c.about.to] {
            say(Group::Application, &s.application);
            say(Group::Vendor, &s.vendor);
        }
        for (name, d) in &c.destinations {
            let s = d.system();
            let detail = [s.application.as_deref(), s.vendor.as_deref()].into_iter().flatten().collect::<Vec<_>>();
            all.push(hit(Group::Destination, name, detail.join(", "), Some(&c.name)));
            say(Group::Owner, &d.owner);
            say(Group::Application, &s.application);
            say(Group::Vendor, &s.vendor);
        }
    }
    for a in assets {
        let mut detail = vec![a.kind.label().to_string()];
        detail.extend([&a.system.application, &a.system.vendor].into_iter().flatten().cloned());
        detail.extend(a.endpoints.iter().cloned());
        all.push(Hit { asset: Some(a.kind), ..hit(Group::Asset, &a.name, detail.join(", "), None) });
        say(Group::Owner, &Some(a.owner.clone()));
        say(Group::Application, &a.system.application);
        say(Group::Vendor, &a.system.vendor);
    }
    all.extend(shared.into_iter().map(|((group, name), n)| {
        let places = if n == 1 { "place" } else { "places" };
        hit(group, &name, format!("named in {n} {places}"), None)
    }));
    let mut ranked: Vec<(Group, u8, Hit)> =
        all.into_iter().filter_map(|h| Some((h.group, words.rank(&h.name, &h.detail)?, h))).collect();
    ranked.sort_by(|a, b| (a.0, a.1, &a.2.name, &a.2.interface).cmp(&(b.0, b.1, &b.2.name, &b.2.interface)));
    ranked.into_iter().map(|(_, _, h)| h).collect()
}

/// Variables or secrets (`group`) whose names match; `path` is the file that has them. Never a value.
pub fn named_in(words: &Words, group: Group, path: &str, text: &str, names: &[String]) -> Vec<Hit> {
    let mut found: Vec<(u8, &String)> = names.iter().filter_map(|n| Some((words.rank(n, "")?, n))).collect();
    found.sort();
    let line = |name: &str| {
        // `NAME:` in the YAML, `"NAME":` in the JSON.
        let is = |l: &str| {
            l.trim_start().trim_start_matches('"').strip_prefix(name).is_some_and(|r| r.starts_with([':', '"']))
        };
        text.lines().position(is).map_or(1, |n| n as u32 + 1)
    };
    found
        .into_iter()
        .map(|(_, name)| Hit {
            group,
            name: name.clone(),
            detail: String::new(),
            interface: None,
            asset: None,
            place: Some((path.to_string(), line(name))),
        })
        .collect()
}

/// A file whose text is searched.
#[derive(Debug, Clone)]
pub struct File {
    /// Relative to the project, with `/`.
    pub path: String,
    pub text: String,
    /// The interface it belongs to; None for the project's own and shared code.
    pub interface: Option<String>,
    /// A YAML file of settings; otherwise code.
    pub settings: bool,
}

/// The lines of `files` that match, in the files' order; then the settings files that couldn't be read
/// as YAML, which aren't searched: what in them is a secret can't be told.
pub fn in_files(words: &Words, files: &[File]) -> (Vec<Hit>, Vec<String>) {
    let (mut hits, mut skipped) = (Vec::new(), Vec::new());
    for f in files {
        // Most files have nothing: don't parse those. (Blanking only takes text away.)
        if !f.text.lines().any(|l| words.all_in(l)) {
            continue;
        }
        let hit = |group, name: String, line: usize, text: &str| Hit {
            group,
            name,
            detail: shown(text),
            interface: f.interface.clone(),
            asset: None,
            place: Some((f.path.clone(), line as u32 + 1)),
        };
        if !f.settings {
            let lines = f.text.lines().enumerate().filter(|(_, l)| words.all_in(l));
            hits.extend(lines.map(|(n, l)| hit(Group::Code, String::new(), n, l)));
            continue;
        }
        let Some(entries) = yaml::entries(&f.text) else {
            skipped.push(f.path.clone());
            continue;
        };
        for (n, line) in without_secrets(&f.text, &entries).iter().enumerate().filter(|(_, l)| words.all_in(l)) {
            hits.push(hit(Group::Setting, key_on(words, line, n as u32 + 1, &entries), n, line));
        }
    }
    hits.sort_by_key(|h| h.group); // Stable: settings first, each in the files' order.
    (hits, skipped)
}

/// The most of a line that is shown.
const SHOWN: usize = 200;

fn shown(line: &str) -> String {
    let line = line.trim();
    match line.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

/// The setting a line is about: of those written on it, the first whose key or value has one of the
/// words, else the first. Empty for a comment.
fn key_on(words: &Words, line: &str, number: u32, entries: &[Entry]) -> String {
    let chars: Vec<char> = line.chars().collect();
    let on: Vec<&Entry> = entries.iter().filter(|e| e.at.line == number).collect();
    let text = |n: usize| -> String {
        let from = on[n].at.column as usize - 1;
        let to = on.get(n + 1).map_or(chars.len(), |next| next.at.column as usize - 1);
        chars.get(from..to.min(chars.len())).unwrap_or_default().iter().collect()
    };
    let best = (0..on.len()).find(|n| words.any_in(&text(*n))).unwrap_or(0);
    on.get(best).map(|e| e.key.join(".")).unwrap_or_default()
}

/// Settings whose value can be a secret, by their last name.
const SECRET: &[&str] = &[
    "password",
    "passphrase",
    "bind_password",
    "client_secret",
    "secret_key",
    "access_key",
    "session_token",
    "token",
    "routing_key",
    "private_key",
    "key_pem",
];

/// Whether the value at `key` may be a secret written out (it should be `${secret:NAME}`, and isn't always).
fn may_be_secret(key: &[String], value: &str) -> bool {
    let name = |back: usize| key.len().checked_sub(back + 1).map_or("", |n| key[n].as_str());
    let last = name(0);
    SECRET.contains(&last)
        || name(1) == "headers"
        || (name(1) == "keys" && name(2) == "auth")
        || (last == "key" && name(1) == "azure")
        // A chat webhook's address is its password; any other may carry one (`user:pass@`, `?code=`).
        || (last == "url" && key.first().is_some_and(|k| k == "alerts"))
        || (value.contains("://") && value.contains(['@', '?']))
}

/// `text`'s lines with every value that may be a secret blanked; its `${...}` references stay.
fn without_secrets(text: &str, entries: &[Entry]) -> Vec<String> {
    let mut lines: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
    // From the last back, so what is blanked doesn't move what is before it on the line.
    for e in entries.iter().rev() {
        let Some(span) = e.value else { continue };
        let (first, last) = (span.start.line as usize, span.end.line as usize);
        let range = |n: usize, len: usize| {
            let from = if n == first { span.start.column as usize - 1 } else { 0 };
            let to = if n == last { span.end.column as usize - 1 } else { len };
            (from.min(len), to.min(len))
        };
        let in_lines = first..=last.min(lines.len());
        let value: String = in_lines
            .clone()
            .flat_map(|n| {
                let (from, to) = range(n, lines[n - 1].len());
                lines[n - 1].get(from..to).unwrap_or_default().to_vec()
            })
            .collect();
        if !may_be_secret(&e.key, &value) {
            continue;
        }
        for n in in_lines {
            let (from, to) = range(n, lines[n - 1].len());
            if from < to {
                let kept: Vec<char> = references_only(&lines[n - 1][from..to]);
                lines[n - 1].splice(from..to, kept);
            }
        }
    }
    lines.into_iter().map(|l| commented(l.into_iter().collect())).collect()
}

/// `Bearer ${secret:TOKEN}` as `…${secret:TOKEN}`.
fn references_only(value: &[char]) -> Vec<char> {
    // Space before a closing brace (`{ token: x }`) is the line's, not the value's.
    let end = value.iter().rposition(|c| !c.is_whitespace()).map_or(0, |n| n + 1);
    let (value, space) = value.split_at(end);
    let mut out = Vec::new();
    let mut n = 0;
    while n < value.len() {
        let end = value[n..].starts_with(&['$', '{']).then(|| value[n..].iter().position(|c| *c == '}')).flatten();
        match end {
            Some(end) => {
                out.extend(&value[n..=n + end]);
                n += end + 1;
            }
            None => {
                if out.last() != Some(&'…') {
                    out.push('…');
                }
                n += 1;
            }
        }
    }
    out.extend(space);
    out
}

/// A setting commented out (`# password: x`) is blanked from its value on.
fn commented(line: String) -> String {
    let Some(comment) = line.find('#') else { return line };
    let after = &line[comment..];
    let at = SECRET
        .iter()
        .chain(&["Authorization", "url"])
        .filter_map(|k| after.find(&format!("{k}:")).map(|n| comment + n + k.len() + 1))
        .min();
    match at {
        Some(at) if !line[at..].trim().is_empty() => format!("{} …", &line[..at]),
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Words {
        Words::new(text).unwrap()
    }

    fn settings(text: &str) -> File {
        File { path: "resources.yaml".into(), text: text.into(), interface: None, settings: true }
    }

    /// (key, line number, line) of each hit.
    fn found(text: &str, q: &str) -> Vec<(String, u32, String)> {
        let (hits, skipped) = in_files(&words(q), &[settings(text)]);
        assert!(skipped.is_empty());
        hits.into_iter().map(|h| (h.name, h.place.unwrap().1, h.detail)).collect()
    }

    const YAML: &str = "\
databases:
  patients:   # the EMPI's copy
    postgres: { host: 10.20.30.9, password: hunter2, user: ductus }
apis:
  empi:
    url: https://empi.example.org/v1
    headers: { Authorization: \"Bearer ${secret:EMPI_TOKEN}\", X-Key: abc123 }
  old:
    url: https://bob:hunter2@old.example.org/
pgp:
  ours:
    private_key: |
      -----BEGIN hunter2-----
      hunter2
    # passphrase: hunter2
    passphrase: ${secret:PGP}
";

    #[test]
    fn a_setting_is_found_with_its_key_and_line() {
        assert_eq!(
            found(YAML, "10.20.30.9"),
            [(
                "databases.patients.postgres.host".into(),
                3,
                "postgres: { host: 10.20.30.9, password: …, user: ductus }".into()
            )]
        );
        // Every word, ignoring case; a comment belongs to its line's setting.
        assert_eq!(found(YAML, "Copy empi")[0].0, "databases.patients");
        assert_eq!(found(YAML, "nowhere"), []);
    }

    #[test]
    fn a_secret_written_out_is_neither_shown_nor_found() {
        assert_eq!(found(YAML, "hunter2"), [], "in a value, a URL, a block of text and a comment");
        assert_eq!(found(YAML, "abc123"), []);
        let all: String = found(YAML, "e").into_iter().map(|(_, _, line)| line + "\n").collect();
        assert!(!all.contains("hunter2") && !all.contains("abc123") && !all.contains("bob"), "{all}");
        // What refers to a secret is found by its name.
        assert_eq!(
            found(YAML, "EMPI_TOKEN"),
            [(
                "apis.empi.headers.Authorization".into(),
                7,
                "headers: { Authorization: …${secret:EMPI_TOKEN}…, X-Key: … }".into()
            )]
        );
        assert_eq!(found(YAML, "secret:PGP")[0].0, "pgp.ours.passphrase");
        // Text that isn't YAML: what is secret in it can't be told, so it isn't searched.
        let (hits, skipped) = in_files(&words("hunter2"), &[settings("a: [hunter2\nb: }")]);
        assert_eq!((hits.len(), skipped), (0, vec!["resources.yaml".to_string()]));
    }

    /// Every setting there is (`surface/config.txt`, which a test keeps current) whose name says it holds
    /// a secret is blanked: a new one can't be forgotten.
    #[test]
    fn every_setting_that_can_hold_a_secret_is_blanked() {
        let surface =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../surface/config.txt")).unwrap();
        let mut seen = 0;
        for line in surface.lines() {
            let Some((_, key, kind)) =
                line.split_once(".yaml ").and_then(|(f, rest)| rest.split_once(": ").map(|(k, t)| (f, k, t)))
            else {
                continue;
            };
            let key: Vec<String> = key.split('.').map(str::to_string).collect();
            let last = key.last().unwrap();
            let says =
                ["password", "passphrase", "secret", "token", "private_key", "access_key", "routing_key", "_pem"];
            let is_named = ["_file", "_url", "_id", "user_tokens"].iter().any(|s| last.ends_with(s));
            if kind.trim() == "text"
                && !is_named
                && says.iter().any(|s| last.contains(s))
                && last != "ca_pem"
                && last != "certificate_pem"
            {
                assert!(may_be_secret(&key, ""), "{line}: add it to SECRET");
                seen += 1;
            }
        }
        assert!(seen > 10, "{seen}");
        let key = |k: &str| k.split('.').map(str::to_string).collect::<Vec<_>>();
        for k in [
            "source.http.auth.keys.lab",
            "cold_stores.nas.azure.key",
            "telemetry.otlp.headers.x",
            "alerts.heartbeat.url",
        ] {
            assert!(may_be_secret(&key(k), "x"), "{k}");
        }
        for k in ["dedupe.keys", "ordering.key", "apis.empi.url"] {
            assert!(!may_be_secret(&key(k), "https://empi.example.org/v1"), "{k}");
        }
    }

    #[test]
    fn code_is_found_by_line_and_variables_by_name() {
        let code = File {
            path: "lib/codes.ts".into(),
            text: "const a = 1;\n  return env(\"MRN_PREFIX\");\n".into(),
            interface: None,
            settings: false,
        };
        let (hits, _) = in_files(&words("mrn_prefix"), &[code]);
        assert_eq!(
            (hits[0].detail.as_str(), &hits[0].place),
            ("return env(\"MRN_PREFIX\");", &Some(("lib/codes.ts".into(), 2)))
        );
        let text = "variables:\n  MRN_PREFIX: E\n  MRN: x\n";
        let names = ["MRN_PREFIX".to_string(), "MRN".to_string(), "PORT".to_string()];
        let hits = named_in(&words("mrn"), Group::Variable, "environments/dev.yaml", text, &names);
        let got: Vec<_> =
            hits.iter().map(|h| (h.name.as_str(), h.place.as_ref().unwrap().1, h.detail.as_str())).collect();
        assert_eq!(got, [("MRN", 3, ""), ("MRN_PREFIX", 2, "")]);
    }

    #[test]
    fn the_best_fitting_name_comes_first() {
        let config = |text: &str| -> InterfaceConfig { yaml::from_value(yaml::parse(text).unwrap()).unwrap() };
        let of = |name: &str, about: &str| {
            config(&format!(
                "name: {name}\nsource: {{ mllp: {{ port: 1 }} }}\nabout: {{ {about} }}\ndestinations: {{ lab: {{ file: {{ dir: out }} }} }}\n"
            ))
        };
        let all = [
            of("my-lab", "owner: Ana"),
            of("lab-in", "owner: Ana, description: results"),
            of("lab", "from: { vendor: Lab Co }"),
            of("adt", "description: to the lab"),
        ];
        let got: Vec<_> = names(&words("lab"), &all, &[]).into_iter().map(|h| (h.group, h.name)).collect();
        let interfaces: Vec<_> = got.iter().filter(|(g, _)| *g == Group::Interface).map(|(_, n)| n.as_str()).collect();
        assert_eq!(interfaces, ["lab", "lab-in", "my-lab", "adt"]);
        assert_eq!(got.iter().filter(|(g, _)| *g == Group::Destination).count(), 4);
        assert_eq!(got.last().unwrap(), &(Group::Vendor, "Lab Co".to_string()));
        let owner = names(&words("ana"), &all, &[]);
        assert_eq!((owner.len(), owner[0].detail.as_str()), (1, "named in 2 places"));
    }
}
