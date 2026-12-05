//! Environments: per-environment variables and secrets, substituted into project config.
//!
//! ```text
//! environments/dev.yaml     variables for `--env dev`
//! environments/prod.yaml    variables for `--env prod`
//! secrets/prod.json         encrypted secrets for `--env prod` (see `ductus secret`)
//! ```
//!
//! Config files reference them as `${NAME}` and `${secret:NAME}`. Substitution happens on
//! the parsed YAML, so values with `:`, `#` or quotes can't break the file. A scalar that is
//! exactly `${NAME}` takes the variable's type (so `port: ${EPIC_PORT}` is a number);
//! secrets are always strings.

use crate::secrets::SecretStore;
use anyhow::{Context, Result, bail};
use serde_yaml_ng::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Variables and secrets for one environment.
#[derive(Default)]
pub struct Environment {
    pub name: String,
    variables: BTreeMap<String, Value>,
    secrets: Option<SecretStore>,
    /// `console:` as the file has it (None: not written, so `info`).
    console: Option<ConsoleLevel>,
}

/// `environments/<name>.yaml`: one environment's values (`dev.yaml`, `test.yaml`,
/// `prod.yaml`). The engine reads the one it's started with (`--env prod`, or `DUCTUS_ENV`), and
/// every `${NAME}` in interface.yaml, resources.yaml and ductus.yaml's `alerts:` takes its value
/// from here. The same project then runs anywhere, with only this file differing.
///
/// Secrets (passwords, tokens, keys) don't go here: they're in `secrets/<name>.json`,
/// encrypted (`ductus secret set NAME`), and written `${secret:NAME}`. `ductus validate --env
/// <name>` checks one environment: run it for each before deploying there, and a variable
/// missing from it is found then, not at the engine's start.
#[derive(serde::Deserialize, Default)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvironmentFile {
    /// The environment's values by name, used as `${NAME}` in the configuration. A value that
    /// stands alone keeps its type (`port: ${EPIC_PORT}` is a number when `EPIC_PORT: 6661`);
    /// inside text it's text (`url: "https://${EMPI_HOST}/api"`). Give every environment the same
    /// names. Default: none. Example: `variables: { PATIENT_DB_HOST: db1.hospital.local,
    /// EPIC_PORT: 6661 }`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "BTreeMap<String, serde_json::Value>"))]
    pub(crate) variables: BTreeMap<String, Value>,
    /// Which of interface code's `console` lines reach the engine's log in this environment:
    /// `debug` (all of them), `info` (`console.log`, `info`, `warn` and `error`), `warn` (only
    /// `console.warn` and `console.error`) or `off` (none). Code can then log freely and each
    /// environment decides, instead of `if (notProd) console.log(...)` in the code: `debug` in
    /// development and test environments, `warn` or `off` in prod. A line in code is written for
    /// every message the code runs for (a log line each, kept with the engine's own), so in prod
    /// turn it on to look into something, and back off after: `ductus validate` warns about each
    /// `console` call an environment lets through, except one that says `debug` (where logging
    /// everything is the point). `ductus test` shows every line whatever this says. Default:
    /// `info`. Example: `console: warn`.
    #[serde(default)]
    pub(crate) console: Option<ConsoleLevel>,
}

/// The lowest `console` level written to the engine's log (`console:` in an environment file).
#[derive(serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ConsoleLevel {
    /// Every line, `console.debug` and `console.trace` included.
    Debug,
    /// `console.log`, `info`, `warn` and `error`.
    #[default]
    Info,
    /// Only `console.warn` and `console.error`.
    Warn,
    /// None.
    Off,
}

impl ConsoleLevel {
    /// As written in an environment file.
    pub fn as_str(self) -> &'static str {
        match self {
            ConsoleLevel::Debug => "debug",
            ConsoleLevel::Info => "info",
            ConsoleLevel::Warn => "warn",
            ConsoleLevel::Off => "off",
        }
    }

    /// The level a `console` method writes at (`log` → info, `error` → warn, ...).
    pub fn of_method(method: &str) -> Self {
        match method {
            "debug" | "trace" => ConsoleLevel::Debug,
            "warn" | "error" | "assert" => ConsoleLevel::Warn,
            _ => ConsoleLevel::Info,
        }
    }

    /// Whether a line written at `level` reaches the log.
    pub fn lets_through(self, level: ConsoleLevel) -> bool {
        self != ConsoleLevel::Off && level >= self
    }
}

impl Environment {
    /// Load `<root>/environments/<name>.yaml` and `<root>/secrets/<name>.json` (both optional).
    pub fn load(root: &Path, name: &str) -> Result<Self> {
        let file = root.join("environments").join(format!("{name}.yaml"));
        let text = match file.is_file() {
            true => Some(std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?),
            false => None,
        };
        let secrets = SecretStore::open(root, name)?;
        Self::from_texts(root, name, text.as_deref(), root.join("environments").is_dir(), secrets)
    }

    /// The environment `files` were read for (`ProjectFiles::read`), as `load` would load it.
    pub fn from_files(root: &Path, files: &crate::project_files::ProjectFiles) -> Result<Self> {
        let name = &files.environment;
        let secrets = match files.text(&crate::project_files::secrets_file(name)) {
            Some(text) => Some(SecretStore::from_text(root, name, text)?),
            None => None,
        };
        let text = files.text(&crate::project_files::environment_file(name));
        Self::from_texts(root, name, text, files.has_environments, secrets)
    }

    fn from_texts(
        root: &Path,
        name: &str,
        text: Option<&str>,
        has_environments: bool,
        secrets: Option<SecretStore>,
    ) -> Result<Self> {
        let file = root.join("environments").join(format!("{name}.yaml"));
        let (variables, console) = match text {
            Some(text) => read_file(text).with_context(|| format!("parsing {}", file.display()))?,
            None if has_environments => bail!("unknown environment `{name}`: {} doesn't exist", file.display()),
            None => (BTreeMap::new(), None),
        };
        Ok(Self { name: name.to_string(), variables, secrets, console })
    }

    /// Which `console` lines from interface code reach the log here (`console:`, default `info`).
    pub fn console(&self) -> ConsoleLevel {
        self.console.unwrap_or_default()
    }

    /// Whether the environment file says `console:` (else it's the default, `info`).
    pub fn console_written(&self) -> bool {
        self.console.is_some()
    }

    /// The environment file's variables by name, as written (secrets aren't among them).
    pub fn variables(&self) -> &BTreeMap<String, Value> {
        &self.variables
    }

    /// An environment with just these variables (for tests).
    pub fn with_variables(name: &str, variables: &[(&str, &str)]) -> Self {
        let variables = variables
            .iter()
            .map(|(k, v)| (k.to_string(), serde_yaml_ng::from_str(v).unwrap_or(Value::String(v.to_string()))))
            .collect();
        Self { name: name.to_string(), variables, secrets: None, console: None }
    }

    pub fn variable(&self, name: &str) -> Option<String> {
        self.variables.get(name).map(scalar_text)
    }

    pub fn secret(&self, name: &str) -> Result<Option<String>> {
        match &self.secrets {
            Some(store) => store.get(name),
            None => Ok(None),
        }
    }

    /// Replace `${NAME}` / `${secret:NAME}` throughout a parsed YAML document. Every missing
    /// reference is reported at once, so a deployment check lists all of them.
    pub fn substitute(&self, value: &mut Value) -> Result<()> {
        let mut missing = BTreeSet::new();
        self.walk(value, &mut missing)?;
        if !missing.is_empty() {
            let list: Vec<_> = missing.into_iter().collect();
            bail!("missing in environment `{}`: {}", self.name, list.join(", "));
        }
        Ok(())
    }

    fn walk(&self, value: &mut Value, missing: &mut BTreeSet<String>) -> Result<()> {
        match value {
            Value::String(s) => {
                if let Some(replacement) = self.expand(s, missing)? {
                    *value = replacement;
                }
            }
            Value::Sequence(items) => {
                for item in items {
                    self.walk(item, missing)?;
                }
            }
            Value::Mapping(map) => {
                for (_, v) in map.iter_mut() {
                    self.walk(v, missing)?;
                }
            }
            Value::Tagged(tagged) => self.walk(&mut tagged.value, missing)?,
            _ => {}
        }
        Ok(())
    }

    /// Expand references in one string scalar. Returns the new value, or None if unchanged.
    fn expand(&self, text: &str, missing: &mut BTreeSet<String>) -> Result<Option<Value>> {
        if !text.contains([OPEN, LITERAL]) {
            return Ok(None);
        }
        let refs = references(text);
        // Exactly one variable reference and nothing else: keep the variable's own type.
        if let [(start, end, Ref::Variable(name))] = refs.as_slice()
            && *start == 0
            && *end == text.len()
        {
            return Ok(Some(match self.variables.get(name) {
                Some(v) => v.clone(),
                None => {
                    missing.insert(name.clone());
                    Value::Null
                }
            }));
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (start, end, r) in &refs {
            out.push_str(&text[last..*start]);
            match r {
                Ref::Variable(name) => match self.variable(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        missing.insert(name.clone());
                    }
                },
                Ref::Secret(name) => match self.secret(name)? {
                    Some(v) => out.push_str(&v),
                    None => {
                        missing.insert(format!("secret:{name}"));
                    }
                },
                Ref::Literal => out.push_str("${"),
            }
            last = *end;
        }
        out.push_str(&text[last..]);
        Ok(Some(Value::String(out)))
    }
}

/// An environment file's text read as the engine reads it (`Environment::load`): its variables and
/// its `console:` (None: not written). Empty text is an empty file. For a deploy's plan, which
/// compares the file of two releases without loading either.
pub fn read_file(text: &str) -> Result<(BTreeMap<String, Value>, Option<ConsoleLevel>)> {
    let parsed = match serde_yaml_ng::from_str::<Value>(text) {
        Ok(Value::Null) => Ok(EnvironmentFile::default()),
        Ok(value) => crate::yaml::from_value::<EnvironmentFile>(value),
        Err(e) => Err(e.into()),
    }
    .map_err(|e| crate::yaml::syntax(e, text))?;
    Ok((parsed.variables, parsed.console))
}

/// Fill in `${NAME}` throughout a parsed document (`parse_yaml`) from `variables` alone, as
/// `Environment::substitute` would, leaving `${secret:NAME}` and names `variables` doesn't have as
/// written: what a deploy's plan compares, two releases' settings each filled in with its own
/// environment file, without decrypting anything and without failing over a missing name (the
/// gate and the apply report those).
pub fn fill_variables(value: &mut Value, variables: &BTreeMap<String, Value>) {
    match value {
        Value::String(s) => {
            if let Some(filled) = fill(s, variables) {
                *value = filled;
            }
        }
        Value::Sequence(items) => items.iter_mut().for_each(|item| fill_variables(item, variables)),
        Value::Mapping(map) => map.iter_mut().for_each(|(_, v)| fill_variables(v, variables)),
        Value::Tagged(tagged) => fill_variables(&mut tagged.value, variables),
        _ => {}
    }
}

/// One scalar of `fill_variables`; None when it names no variable `variables` has.
fn fill(text: &str, variables: &BTreeMap<String, Value>) -> Option<Value> {
    if !text.contains(OPEN) {
        return None;
    }
    let refs = references(text);
    let known = |r: &Ref| matches!(r, Ref::Variable(name) if variables.contains_key(name));
    if !refs.iter().any(|(_, _, r)| known(r)) {
        return None;
    }
    if let [(0, end, Ref::Variable(name))] = refs.as_slice()
        && *end == text.len()
    {
        return variables.get(name).cloned();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end, r) in &refs {
        out.push_str(&text[last..*start]);
        match r {
            Ref::Variable(name) if variables.contains_key(name) => out.push_str(&scalar_text(&variables[name])),
            _ => out.push_str(&text[*start..*end]),
        }
        last = *end;
    }
    out.push_str(&text[last..]);
    Some(Value::String(out))
}

/// Every variable a parsed document (`parse_yaml`) names as `${NAME}` (secrets not counted).
pub fn variable_names(value: &Value, names: &mut BTreeSet<String>) {
    match value {
        Value::String(s) if s.contains(OPEN) => {
            names.extend(references(s).into_iter().filter_map(|(_, _, r)| match r {
                Ref::Variable(name) => Some(name),
                _ => None,
            }))
        }
        Value::Sequence(items) => items.iter().for_each(|item| variable_names(item, names)),
        Value::Mapping(map) => map.iter().for_each(|(k, v)| {
            variable_names(k, names);
            variable_names(v, names)
        }),
        Value::Tagged(tagged) => variable_names(&tagged.value, names),
        _ => {}
    }
}

/// A variable's value as text (how it reads inside text, and how `env()` gives it to code).
pub fn value_text(value: &Value) -> String {
    scalar_text(value)
}

enum Ref {
    Variable(String),
    Secret(String),
    /// `$${` escapes a literal `${`.
    Literal,
}

// `${` and `}` are YAML flow syntax (`{ port: ${PORT} }` wouldn't parse), so before parsing,
// references are rewritten with private-use characters that YAML treats as plain text.
pub(crate) const OPEN: char = '\u{E000}';
pub(crate) const CLOSE: char = '\u{E001}';
const LITERAL: char = '\u{E002}';

/// Parse YAML text that may contain `${...}` references (in any position, quoted or not).
pub fn parse_yaml(text: &str) -> Result<Value> {
    Ok(serde_yaml_ng::from_str(&protect(text)?)?)
}

// Text that already holds the markers is parsed as it is, not refused: the engine parses its own
// protected values again (a deploy's plan writes them as JSON for `history::parts`). Markers a
// file holds itself read as references; `references` keeps them from overlapping.
fn protect(text: &str) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("${") {
        if rest[..pos].ends_with('$') {
            out.push_str(&rest[..pos - 1]);
            out.push(LITERAL);
            rest = &rest[pos + 2..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let Some(close) = rest[pos..].find('}') else { bail!("unclosed `${{`") };
        let inner = &rest[pos + 2..pos + close];
        let valid = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !(valid(inner) || inner.strip_prefix("secret:").is_some_and(valid)) {
            bail!("invalid reference `${{{inner}}}` (use ${{NAME}} or ${{secret:NAME}})");
        }
        out.push(OPEN);
        out.push_str(inner);
        out.push(CLOSE);
        rest = &rest[pos + close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Find (protected) references in a scalar: (start, end, reference), as byte offsets.
fn references(text: &str) -> Vec<(usize, usize, Ref)> {
    let mut out = Vec::new();
    // Where the last reference ended: one never starts inside another (`protect` writes none
    // that would; this keeps a slice from running backwards if one ever did).
    let mut end = 0;
    for (start, c) in text.char_indices() {
        if start < end {
            continue;
        }
        match c {
            LITERAL => {
                end = start + LITERAL.len_utf8();
                out.push((start, end, Ref::Literal));
            }
            OPEN => {
                let inner_start = start + OPEN.len_utf8();
                let Some(len) = text[inner_start..].find(CLOSE) else { continue };
                let inner = &text[inner_start..inner_start + len];
                let r = match inner.strip_prefix("secret:") {
                    Some(name) => Ref::Secret(name.to_string()),
                    None => Ref::Variable(inner.to_string()),
                };
                end = inner_start + len + CLOSE.len_utf8();
                out.push((start, end, r));
            }
            _ => {}
        }
    }
    out
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => serde_yaml_ng::to_string(other).unwrap_or_default().trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(yaml: &str) -> Value {
        parse_yaml(yaml).unwrap()
    }

    fn plain(yaml: &str) -> Value {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    #[test]
    fn substitutes_and_keeps_types() {
        let env = Environment::with_variables("dev", &[("HOST", "10.1.1.5"), ("PORT", "6661"), ("TLS", "true")]);
        let mut v =
            doc("a: ${HOST}\nb: ${PORT}\nc: 'tcp://${HOST}:${PORT}/x'\nd: ${TLS}\ne: [${PORT}]\nf: 'cost $${5'");
        env.substitute(&mut v).unwrap();
        assert_eq!(v, plain("a: 10.1.1.5\nb: 6661\nc: 'tcp://10.1.1.5:6661/x'\nd: true\ne: [6661]\nf: 'cost ${5'"));
        assert!(v["b"].is_u64());
    }

    /// Found by the `interface_yaml` fuzz target (0.9.2): the private-use characters `protect`
    /// writes for `${`/`}`, already in a file, made overlapping references, and `expand` panicked
    /// slicing backwards. (A fuzz input cut down: a variable left unfilled, then text.)
    #[test]
    fn marker_characters_already_in_a_file_never_overlap_into_a_panic() {
        let refs = references("\u{E000}a\u{E000}b\u{E001}c\u{E001}");
        assert!(refs.windows(2).all(|w| w[1].0 >= w[0].1), "no reference starts inside another");
        let env = Environment::with_variables("dev", &[("PORT", "6661")]);
        let mut v = doc("b: \"n\u{E000}L\u{E000}PORT\u{E001} }x\"\n");
        let _ = env.substitute(&mut v); // a missing variable `L\u{E000}PORT` is an error, not a panic
    }

    #[test]
    fn works_inside_yaml_flow_style() {
        let env = Environment::with_variables("dev", &[("HOST", "10.1.1.5"), ("PORT", "6661")]);
        let mut v = doc("source: { mllp: { host: ${HOST}, port: ${PORT} } }");
        env.substitute(&mut v).unwrap();
        assert_eq!(v, plain("source: { mllp: { host: 10.1.1.5, port: 6661 } }"));
    }

    #[test]
    fn reports_every_missing_reference() {
        let env = Environment::with_variables("prod", &[("HOST", "h")]);
        let mut v = doc("a: ${HOST}\nb: ${PORT}\nc: 'x-${OTHER}'\nd: '${secret:DB_PASSWORD}'");
        let err = env.substitute(&mut v).unwrap_err().to_string();
        assert_eq!(err, "missing in environment `prod`: OTHER, PORT, secret:DB_PASSWORD");
    }

    #[test]
    fn values_with_yaml_syntax_cannot_break_the_document() {
        let env = Environment::with_variables("dev", &[("TRICKY", "'a: b # c'")]);
        let mut v = doc("x: 'pre ${TRICKY}'\ny: other");
        env.substitute(&mut v).unwrap();
        assert_eq!(v["x"], Value::String("pre a: b # c".into()));
        assert_eq!(v["y"], Value::String("other".into()));
    }

    #[test]
    fn variables_fill_in_alone_and_secrets_and_unknown_names_stay_as_written() {
        let variables = read_file("variables: { HOST: lab.local, PORT: 6661 }\nconsole: warn\n").unwrap().0;
        let mut v =
            doc("a: ${PORT}\nb: 'tcp://${HOST}:${PORT}/${OTHER}'\nc: '${secret:KEY}'\nd: ${OTHER}\ne: 'x$${y}'");
        let mut names = BTreeSet::new();
        variable_names(&v, &mut names);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["HOST", "OTHER", "PORT"]);
        fill_variables(&mut v, &variables);
        assert!(v["a"].is_u64());
        let b = v["b"].as_str().unwrap();
        assert!(b.starts_with("tcp://lab.local:6661/") && b.contains("OTHER"), "{b}");
        assert_eq!(v["c"], doc("c: '${secret:KEY}'")["c"]);
        assert_eq!(v["d"], doc("d: ${OTHER}")["d"]);
        assert_eq!(v["e"], doc("e: 'x$${y}'")["e"]);
        // The same document filled in with the same values is the same; another value isn't.
        let other = read_file("variables: { HOST: lab.local, PORT: 6666 }").unwrap().0;
        let (mut x, mut y) = (doc("p: ${PORT}"), doc("p: ${PORT}"));
        fill_variables(&mut x, &variables);
        fill_variables(&mut y, &other);
        assert_ne!(x, y);
        assert_eq!(read_file("").unwrap().1, None);
        assert_eq!(read_file("console: warn").unwrap().1, Some(ConsoleLevel::Warn));
        assert!(read_file("colsone: warn").is_err());
    }

    #[test]
    fn rejects_malformed_references() {
        assert!(parse_yaml("a: '${'").is_err());
        assert!(parse_yaml("a: '${not valid}'").is_err());
        assert!(parse_yaml("a: '${secret:}'").is_err());
    }
}
