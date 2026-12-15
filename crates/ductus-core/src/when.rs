//! `when:` on a destination: which messages it gets, said without code (1.1.1).
//!
//! ```yaml
//! when:
//!   MSH-9.2: [A01, A03]        # one of these
//!   PID-3[.5=MR].1: { not: "" } # and not empty
//! ```
//!
//! Each key is a path in the interface's `format`, the same paths as `ordering.key` (filters
//! included, `crate::keys`); each value is what it must read: a value, a list of them (any one),
//! or `{ not: … }` (none of them). Every condition must hold. Checked in Rust before the
//! destination's code runs, so a message it filters costs no call into V8, and it's filtered with
//! the reason (`when: MSH-9.2 is "A08", not A01 or A03`), as `kill()` would.
//!
//! Nothing more on purpose: no "or" between conditions, no comparisons. What needs them is code.

use crate::document::Document;
use crate::format::Format;
use crate::keys::{self, KeyPart, KeyPath};
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer};
use serde_yaml_ng::Value;
use std::fmt;

/// A destination's `when:` as written: its conditions in the file's order.
#[derive(Debug, Clone, PartialEq)]
pub struct When(pub Vec<Condition>);

/// `PATH: values` or `PATH: { not: values }`.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub path: String,
    pub values: Vec<String>,
    /// `{ not: … }`: the path must read none of `values`.
    pub not: bool,
}

/// A value as written: text, or a number or true/false read as the text YAML wrote (`7` is "7").
fn text(value: &Value) -> std::result::Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Null => Ok(String::new()),
        _ => Err("a value is text, a number or a list of them".into()),
    }
}

fn values(value: &Value) -> std::result::Result<Vec<String>, String> {
    match value {
        Value::Sequence(items) if items.is_empty() => {
            Err("an empty list matches nothing: give the values, or leave the condition out".into())
        }
        Value::Sequence(items) => items.iter().map(text).collect(),
        one => Ok(vec![text(one)?]),
    }
}

impl When {
    fn from_yaml(value: &Value) -> std::result::Result<Self, String> {
        const SHAPE: &str = "`when` maps paths to what they must read: `when: { MSH-9.2: [A01, A03] }`";
        let Value::Mapping(map) = value else { return Err(SHAPE.into()) };
        if map.is_empty() {
            return Err(format!("an empty `when` would let everything through: leave it out. {SHAPE}"));
        }
        let mut conditions = Vec::with_capacity(map.len());
        for (path, wanted) in map {
            let path = text(path).map_err(|_| SHAPE.to_string())?;
            let (wanted, not) = match wanted {
                Value::Mapping(m) => match (m.len(), m.get("not")) {
                    (1, Some(v)) => (v, true),
                    _ => return Err(format!("`{path}`: a condition is values, or `{{ not: values }}`")),
                },
                v => (v, false),
            };
            let values = values(wanted).map_err(|e| format!("`{path}`: {e}"))?;
            conditions.push(Condition { path, values, not });
        }
        Ok(When(conditions))
    }

    /// Compile its paths for the interface's format (at startup and in `validate`). The error
    /// names the path.
    pub fn compile(&self, format: &Format) -> Result<Compiled> {
        let checks = self
            .0
            .iter()
            .map(|c| {
                let path = keys::compile(format, &KeyPart::Path(c.path.clone()))
                    .with_context(|| format!("`{}` (format {})", c.path, format.name()))?;
                Ok((c.clone(), path))
            })
            .collect::<Result<_>>()?;
        Ok(Compiled { checks })
    }
}

impl<'de> Deserialize<'de> for When {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        When::from_yaml(&Value::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Condition {
    /// What it wants, in words: `MSH-9.2 is A01 or A03`, `PID-3.1 isn't empty`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = if self.not { "isn't" } else { "is" };
        write!(f, "{} {verb} {}", self.path, either(&self.values))
    }
}

/// `A01`, `A01 or A03`, `A01, A03 or A04`; "" as `empty`.
fn either(values: &[String]) -> String {
    let shown: Vec<String> = values.iter().map(|v| if v.is_empty() { "empty".into() } else { v.clone() }).collect();
    match shown.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// A `when:` ready to check messages.
#[derive(Debug, Clone)]
pub struct Compiled {
    checks: Vec<(Condition, KeyPath)>,
}

impl Compiled {
    /// `None` when the message goes to the destination; else why not, for the delivery's record:
    /// the first condition that failed, what the message read there, and what was wanted.
    pub fn refuses(&self, document: &Document) -> Option<String> {
        for (condition, path) in &self.checks {
            // A message that isn't of the format reads empty everywhere, as the key does.
            let found = document.read(path).unwrap_or_default();
            if condition.values.contains(&found) == condition.not {
                let read = if found.is_empty() { "empty".to_string() } else { format!("{found:?}") };
                return Some(if condition.not {
                    format!("when: {} is {read}, which it mustn't be", condition.path)
                } else {
                    format!("when: {} is {read}, not {}", condition.path, either(&condition.values))
                });
            }
        }
        None
    }

    /// `refuses` on a message of its own.
    pub fn refuses_text(&self, format: &Format, text: &str) -> Option<String> {
        self.refuses(&Document::new(format, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn when(yaml: &str) -> std::result::Result<When, String> {
        serde_yaml_ng::from_str(yaml).map_err(|e| e.to_string())
    }

    const A01: &str = "MSH|^~\\&|EPIC|HOSP|LAB|HOSP|20261214||ADT^A01|1|P|2.5\rPID|1||100003^^^HOSP^MR||DOE^JANE\r";
    const A08: &str = "MSH|^~\\&|EPIC|HOSP|LAB|HOSP|20261214||ADT^A08|2|P|2.5\rPID|1||\r";

    #[test]
    fn is_written_as_paths_to_values() {
        let w = when("{ MSH-9.2: [A01, A03], 'PID-3[.5=MR].1': { not: '' }, PV1-2: I, MSH-12: 2.5 }").unwrap();
        assert_eq!(w.0.len(), 4);
        assert_eq!(w.0[0], Condition { path: "MSH-9.2".into(), values: vec!["A01".into(), "A03".into()], not: false });
        assert_eq!(w.0[1], Condition { path: "PID-3[.5=MR].1".into(), values: vec!["".into()], not: true });
        assert_eq!(w.0[3].values, ["2.5"], "a number is the text YAML wrote");
        assert_eq!(w.0[0].to_string(), "MSH-9.2 is A01 or A03");
        assert_eq!(w.0[1].to_string(), "PID-3[.5=MR].1 isn't empty");
        for (bad, says) in [
            ("{}", "leave it out"),
            ("[MSH-9.2]", "maps paths"),
            ("{ MSH-9.2: [] }", "an empty list"),
            ("{ MSH-9.2: { nor: A01 } }", "`{ not: values }`"),
            ("{ MSH-9.2: { not: A01, also: x } }", "`{ not: values }`"),
            ("{ MSH-9.2: [[A01]] }", "a value is text"),
        ] {
            let e = when(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn lets_through_what_every_condition_allows_and_says_why_not() {
        let w = when("{ MSH-9.2: [A01, A03], PID-3.1: { not: '' } }").unwrap().compile(&Format::Hl7).unwrap();
        assert_eq!(w.refuses_text(&Format::Hl7, A01), None);
        let why = w.refuses_text(&Format::Hl7, A08).unwrap();
        assert_eq!(why, "when: MSH-9.2 is \"A08\", not A01 or A03");
        let a01_without_mrn = A01.replace("100003^^^HOSP^MR", "");
        let why = w.refuses_text(&Format::Hl7, &a01_without_mrn).unwrap();
        assert_eq!(why, "when: PID-3.1 is empty, which it mustn't be");
        // Not HL7 at all: every path reads empty.
        assert!(w.refuses_text(&Format::Hl7, "not a message").is_some());
    }

    #[test]
    fn paths_are_the_keys_paths_in_every_format() {
        let json = when("{ 'identifier[system=mrn].value': { not: '' }, resourceType: Patient }").unwrap();
        let compiled = json.compile(&Format::Json).unwrap();
        let patient = r#"{"resourceType":"Patient","identifier":[{"system":"mrn","value":"7"}]}"#;
        assert_eq!(compiled.refuses_text(&Format::Json, patient), None);
        assert!(compiled.refuses_text(&Format::Json, r#"{"resourceType":"Observation"}"#).is_some());
        let bad = when("{ 'PID-3[.5]': x }").unwrap().compile(&Format::Hl7).unwrap_err();
        assert!(format!("{bad:#}").starts_with("`PID-3[.5]` (format hl7)"), "{bad:#}");
        let text = when("{ a: x }").unwrap().compile(&Format::Text).unwrap_err();
        assert!(format!("{text:#}").contains("regex"), "text has no fields: {text:#}");
    }
}
