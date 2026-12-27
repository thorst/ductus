//! How long the archive keeps what it holds (1.3.3): `archive:` in interface.yaml and ductus.yaml.
//!
//! The archive keeps two things apart, each with its own window: the **payloads** (the messages as
//! received, in compressed segments) and the **index** (a small row per message: when, which
//! interface, MRN, control id, status, type). An index row outliving its payload still answers
//! "did we get it, when, what happened to it". Rules by message type and status give some messages
//! other windows (a test feed's `ADT^A08` payloads for 90 days, filtered messages' never).
//!
//! The hot store's windows are fixed tiers (`retention`), because its partitions go whole; the
//! archive's are any length: it deletes what passed its window once a day, and an archive month
//! whose every row is past its window goes whole.

use anyhow::{Result, bail};
use serde::Deserialize;

/// How long the archive keeps payloads or index rows: a number of days, or forever. Written `90d`,
/// `12w`, `18mo`, `7y` or `forever`; `0` (payloads only) keeps none.
///
/// A year is 365.25 days rounded up (366 for one, 2,557 for seven) and a month 31: a window is a
/// promise not to delete sooner, so it errs a day long, never short.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeepFor(Option<u32>);

impl KeepFor {
    pub const FOREVER: KeepFor = KeepFor(None);
    /// Longer than anyone keeps anything; a number past it is a typo.
    const MAX_DAYS: u32 = 100 * 366;

    /// Days, or `None` for forever.
    pub fn days(self) -> Option<u32> {
        self.0
    }

    pub fn from_days(days: Option<u32>) -> Self {
        Self(days)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let t = text.trim().to_ascii_lowercase();
        if t == "forever" {
            return Ok(Self::FOREVER);
        }
        let (number, per): (&str, f64) = if let Some(n) = t.strip_suffix("mo") {
            (n, 31.0)
        } else if let Some(n) = t.strip_suffix('y') {
            (n, 365.25)
        } else if let Some(n) = t.strip_suffix('w') {
            (n, 7.0)
        } else if let Some(n) = t.strip_suffix('d') {
            (n, 1.0)
        } else {
            (t.as_str(), 1.0)
        };
        let days = match number.trim().parse::<u32>() {
            Ok(n) if per == 365.25 => Some((n as f64 * per).ceil() as u32),
            Ok(n) => n.checked_mul(per as u32),
            Err(_) => None,
        };
        match days {
            Some(d) if d <= Self::MAX_DAYS => Ok(Self(Some(d))),
            _ => bail!(
                "archive window `{}`: write a length in days, weeks, months or years (`90d`, `12w`, `18mo`, `7y`, at most \
                 100y), `forever`, or `0` for payloads not kept",
                text.trim()
            ),
        }
    }

    /// At least as long as `other`.
    pub fn at_least(self, other: KeepFor) -> bool {
        match (self.0, other.0) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(a), Some(b)) => a >= b,
        }
    }
}

impl std::fmt::Display for KeepFor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(d) = self.0 else { return f.write_str("forever") };
        if d == 0 {
            return f.write_str("0");
        }
        if let Some(y) = (1..=100).find(|&y| Self::parse(&format!("{y}y")).ok() == Some(*self)) {
            return write!(f, "{y}y");
        }
        if d % 31 == 0 {
            return write!(f, "{}mo", d / 31);
        }
        if d % 7 == 0 {
            return write!(f, "{}w", d / 7);
        }
        write!(f, "{d}d")
    }
}

impl<'de> Deserialize<'de> for KeepFor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        // `7y` is a string in YAML; a bare `0` or `90` (days) is a number.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Text {
            Number(u64),
            Text(String),
        }
        let text = match Text::deserialize(d)? {
            Text::Number(n) => n.to_string(),
            Text::Text(t) => t,
        };
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// A finished message's status, as the archive's rules name it (a pending message isn't archived
/// until it finishes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ArchiveStatus {
    Sent,
    Filtered,
    Quarantined,
    Duplicate,
}

impl ArchiveStatus {
    /// `messages.status` (ductus_store::Status).
    pub fn code(self) -> i16 {
        match self {
            ArchiveStatus::Sent => 1,
            ArchiveStatus::Filtered => 2,
            ArchiveStatus::Quarantined => 3,
            ArchiveStatus::Duplicate => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ArchiveStatus::Sent => "sent",
            ArchiveStatus::Filtered => "filtered",
            ArchiveStatus::Quarantined => "quarantined",
            ArchiveStatus::Duplicate => "duplicate",
        }
    }
}

/// Other windows for some of an interface's messages: those of a message type, a status, or both.
/// The first rule a message matches decides; what a rule doesn't say comes from the interface's
/// windows. Example: `{ type: ADT^A08, payloads: 90d }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ArchiveRule {
    /// The message type it's for, as MSH-9 has it (message code and trigger event): `ADT^A08`, or
    /// with `*` for any part: `ADT^*`, `*^A08`. A message that isn't HL7 v2 has no type, so only a
    /// rule without `type` matches it. Example: `type: ORU^R01`.
    #[serde(default, rename = "type")]
    pub message_type: Option<String>,
    /// The status it's for: `sent`, `filtered`, `quarantined` or `duplicate`, as it was when the
    /// message was archived (a quarantined message resolved later keeps it). Example: `status:
    /// filtered`.
    #[serde(default)]
    pub status: Option<ArchiveStatus>,
    /// How long these messages' payloads are kept; `0` keeps none (only their index rows).
    /// Default: the interface's `payloads`. Example: `payloads: 90d`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::KeepFor>"))]
    pub payloads: Option<KeepFor>,
    /// How long these messages' index rows are kept: at least as long as their payloads.
    /// Default: the interface's `index`. Example: `index: 1y`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::KeepFor>"))]
    pub index: Option<KeepFor>,
}

/// The archive's windows: `archive:` as an object in interface.yaml, and its defaults in
/// ductus.yaml.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ArchivePolicy {
    /// How long messages' payloads (as received) stay in the archive. Default: `forever` (or
    /// ductus.yaml's `archive.payloads`). Example: `payloads: 1y`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::KeepFor>"))]
    pub payloads: Option<KeepFor>,
    /// How long their index rows stay (when, MRN, control id, status, type: about 160 bytes each),
    /// at least as long as the payloads. Default: `forever` (or ductus.yaml's `archive.index`).
    /// Example: `index: 7y`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::KeepFor>"))]
    pub index: Option<KeepFor>,
    /// Other windows by message type and status, the first match deciding. Given here, they
    /// replace ductus.yaml's `archive.rules`. Default: none. Example: `rules: [{ status:
    /// filtered, payloads: 0 }]`.
    #[serde(default)]
    pub rules: Option<Vec<ArchiveRule>>,
    /// Move segments older than `after` to an object store named in ductus.yaml's `cold_stores`
    /// (1.3.6, the official build; the community edition keeps them in Postgres and says so).
    /// The index stays in Postgres, so searches still find everything; reading a cold message
    /// fetches its segment's object. Given here, it replaces ductus.yaml's `archive.cold`.
    /// Default: none (everything stays in Postgres). Example: `cold: { after: 90d, store:
    /// offsite }`.
    #[serde(default)]
    pub cold: Option<crate::cold::ColdPolicy>,
}

impl ArchivePolicy {
    /// `interface`'s cold tier (`None`: `archive: true`), ductus.yaml's `defaults` where it doesn't
    /// say.
    pub fn cold_of<'a>(
        interface: Option<&'a ArchivePolicy>,
        defaults: &'a ArchivePolicy,
    ) -> Option<&'a crate::cold::ColdPolicy> {
        interface.and_then(|p| p.cold.as_ref()).or(defaults.cold.as_ref())
    }
}

/// `archive:` in interface.yaml: `true`, `false`, or the windows (which turn it on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Archive {
    On(bool),
    Policy(ArchivePolicy),
}

impl Default for Archive {
    fn default() -> Self {
        Archive::On(false)
    }
}

impl Archive {
    pub fn enabled(&self) -> bool {
        !matches!(self, Archive::On(false))
    }

    /// The windows it says (none for `true`: ductus.yaml's apply).
    pub fn policy(&self) -> Option<&ArchivePolicy> {
        match self {
            Archive::Policy(p) => Some(p),
            Archive::On(_) => None,
        }
    }
}

impl<'de> Deserialize<'de> for Archive {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = Archive;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("true, false, or { payloads, index, rules, cold }")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Archive, E> {
                Ok(Archive::On(v))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> std::result::Result<Archive, A::Error> {
                ArchivePolicy::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Archive::Policy)
            }
        }
        d.deserialize_any(Visit)
    }
}

/// An interface's windows with ductus.yaml's filled in, in days (`None`: forever).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Windows {
    pub payloads: KeepFor,
    pub index: KeepFor,
    pub rules: Vec<Rule>,
}

/// A rule with what it doesn't say filled in from its interface's windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub message_type: Option<String>,
    pub status: Option<ArchiveStatus>,
    pub payloads: KeepFor,
    pub index: KeepFor,
}

impl Windows {
    /// `interface`'s windows (`None`: `archive: true`), ductus.yaml's `defaults` where it doesn't
    /// say.
    pub fn resolve(interface: Option<&ArchivePolicy>, defaults: &ArchivePolicy) -> Self {
        let payloads = interface.and_then(|p| p.payloads).or(defaults.payloads).unwrap_or(KeepFor::FOREVER);
        let index = interface.and_then(|p| p.index).or(defaults.index).unwrap_or(KeepFor::FOREVER);
        let rules = interface.and_then(|p| p.rules.as_ref()).or(defaults.rules.as_ref()).cloned().unwrap_or_default();
        let rules = rules
            .into_iter()
            .map(|r| Rule {
                message_type: r.message_type,
                status: r.status,
                payloads: r.payloads.unwrap_or(payloads),
                index: r.index.unwrap_or(index),
            })
            .collect();
        Self { payloads, index, rules }
    }

    /// What's wrong with them, as a sentence each (`validate`'s findings).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.index.at_least(self.payloads) {
            out.push(format!(
                "the archive keeps payloads {} but index rows only {}: an index row must outlive its payload (it's how the \
                 payload is found); make `index` at least `payloads`",
                self.payloads, self.index
            ));
        }
        for (n, r) in self.rules.iter().enumerate() {
            let which = format!("archive rule {}", n + 1);
            if r.message_type.is_none() && r.status.is_none() {
                out.push(format!("{which} names no `type` or `status`, so it would match every message: put its windows in `payloads` and `index` instead"));
            }
            if let Some(t) = &r.message_type
                && (t.trim().is_empty() || t.chars().any(|c| c.is_whitespace()))
            {
                out.push(format!("{which}: type `{t}` should be MSH-9 as written, like `ADT^A08` or `ADT^*`"));
            }
            if !r.index.at_least(r.payloads) {
                out.push(format!(
                    "{which} keeps payloads {} but index rows only {}: make its `index` at least its `payloads`",
                    r.payloads, r.index
                ));
            }
        }
        out
    }

    /// In a line: `payloads 1y, index 7y; ADT^A08: payloads 90d; filtered: payloads 0`.
    pub fn describe(&self) -> String {
        let mut s = format!("payloads {}, index {}", self.payloads, self.index);
        for r in &self.rules {
            let who: Vec<&str> =
                [r.message_type.as_deref(), r.status.map(ArchiveStatus::label)].into_iter().flatten().collect();
            let mut what = Vec::new();
            if r.payloads != self.payloads {
                what.push(format!("payloads {}", r.payloads));
            }
            if r.index != self.index {
                what.push(format!("index {}", r.index));
            }
            if what.is_empty() {
                what.push("the same".into());
            }
            s.push_str(&format!("; {}: {}", who.join(" "), what.join(", ")));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_in_days_weeks_months_years() {
        let days = |t: &str| KeepFor::parse(t).unwrap().days();
        assert_eq!(days("90d"), Some(90));
        assert_eq!(days("90"), Some(90));
        assert_eq!(days("12w"), Some(84));
        assert_eq!(days("18mo"), Some(558));
        assert_eq!(days("1y"), Some(366), "a year errs long (365.25, rounded up)");
        assert_eq!(days("7y"), Some(2557), "7 × 365.25, rounded up: the leap days counted");
        assert_eq!(days("4y"), Some(1461), "four years hold one leap day");
        assert_eq!(days("0"), Some(0));
        assert_eq!(days(" Forever "), None);
        for bad in ["", "1x", "-1y", "1.5y", "101y", "seven years"] {
            let e = KeepFor::parse(bad).unwrap_err().to_string();
            assert!(e.contains("`7y`"), "{bad}: {e}");
        }
        for t in ["90d", "12w", "18mo", "1y", "7y", "forever", "0"] {
            assert_eq!(KeepFor::parse(t).unwrap().to_string(), t, "said back as written");
        }
        assert!(KeepFor::FOREVER.at_least(KeepFor::parse("7y").unwrap()));
        assert!(!KeepFor::parse("1y").unwrap().at_least(KeepFor::FOREVER));
    }

    #[test]
    fn reads_true_false_and_the_windows() {
        let read = |y: &str| serde_yaml_ng::from_str::<Archive>(y);
        assert_eq!(read("true").unwrap(), Archive::On(true));
        assert!(!read("false").unwrap().enabled());
        let a = read(
            "{ payloads: 1y, index: 7y, rules: [{ type: ADT^A08, payloads: 90d }, { status: filtered, payloads: 0 }] }",
        )
        .unwrap();
        assert!(a.enabled());
        let p = a.policy().unwrap();
        assert_eq!(p.payloads.unwrap().to_string(), "1y");
        assert_eq!(p.rules.as_ref().unwrap()[1].status, Some(ArchiveStatus::Filtered));
        let e = read("{ payload: 1y }").unwrap_err().to_string();
        assert!(e.contains("unknown field `payload`"), "{e}");
        let e = read("{ payloads: 1 year }").unwrap_err().to_string();
        assert!(e.contains("archive window"), "{e}");
    }

    #[test]
    fn the_interface_s_windows_fill_in_from_ductus_yaml_s() {
        let defaults = ArchivePolicy {
            payloads: Some(KeepFor::parse("1y").unwrap()),
            index: Some(KeepFor::parse("7y").unwrap()),
            rules: Some(vec![ArchiveRule {
                message_type: None,
                status: Some(ArchiveStatus::Filtered),
                payloads: Some(KeepFor::parse("0").unwrap()),
                index: None,
            }]),
            cold: None,
        };
        let all = Windows::resolve(None, &defaults);
        assert_eq!(all.describe(), "payloads 1y, index 7y; filtered: payloads 0");
        assert_eq!(all.rules[0].index.to_string(), "7y", "a rule's missing window is the interface's");
        let own = ArchivePolicy {
            payloads: Some(KeepFor::parse("90d").unwrap()),
            index: None,
            rules: Some(vec![]),
            cold: None,
        };
        let w = Windows::resolve(Some(&own), &defaults);
        assert_eq!(w.describe(), "payloads 90d, index 7y", "its own rules (none) replace the defaults'");
        assert!(w.problems().is_empty());
        assert_eq!(Windows::resolve(None, &ArchivePolicy::default()).describe(), "payloads forever, index forever");
    }

    #[test]
    fn an_index_row_outlives_its_payload() {
        let p = ArchivePolicy {
            payloads: Some(KeepFor::parse("7y").unwrap()),
            index: Some(KeepFor::parse("1y").unwrap()),
            rules: Some(vec![
                ArchiveRule { message_type: None, status: None, payloads: None, index: None },
                ArchiveRule {
                    message_type: Some("ADT^A08".into()),
                    status: None,
                    payloads: Some(KeepFor::FOREVER),
                    index: Some(KeepFor::parse("2y").unwrap()),
                },
            ]),
            cold: None,
        };
        let problems = Windows::resolve(Some(&p), &ArchivePolicy::default()).problems();
        assert_eq!(problems.len(), 4, "{problems:#?}");
        assert!(problems[0].contains("payloads 7y but index rows only 1y"), "{problems:#?}");
        assert!(problems[1].contains("rule 1 names no `type` or `status`"), "{problems:#?}");
        assert!(problems[2].contains("rule 1 keeps payloads 7y"), "what it takes from the interface: {problems:#?}");
        assert!(problems[3].contains("rule 2 keeps payloads forever but index rows only 2y"), "{problems:#?}");
    }
}
