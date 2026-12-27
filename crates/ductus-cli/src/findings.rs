//! What `ductus validate` finds, as text for people (the lines it always printed) or as one JSON
//! document for editors and CI (`--json`): each finding with its severity, a stable code, the file
//! and the place in it, and a fix where there's one to give; with `uses`, the functions interfaces
//! run and where they're named and declared. `CODES` is the list the reference page
//! (`docs/reference/validate.md`) is made from.

use ductus_core::yaml::{Located, Span, Stage};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Makes the project invalid (exit 1): the engine would refuse it, or it can't work.
    Error,
    /// Works, but probably not as meant, or less safely than it could.
    Warning,
    /// What wasn't checked, and why.
    Note,
}

/// Who found it: an editor's own TypeScript server already shows `typescript` findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Typescript,
    Ductus,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub severity: Severity,
    /// `DUC120`, `DX3`, `TS2322`: stable, so tools can match on it.
    pub code: String,
    pub source: Source,
    /// What `validate` prints for it (without the ✗ or ⚠).
    pub message: String,
    /// The file, relative to the project, with `/`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Where in it, from 1 (columns in characters); the end where known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_column: Option<u32>,
    /// The interface it's about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// What to do about it, when the message says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// How the text output writes it, when not `✗ message` / `⚠ message` / `note: message`.
    #[serde(skip)]
    text: Option<String>,
}

impl Finding {
    fn new(severity: Severity, code: &str, message: impl Into<String>) -> Self {
        debug_assert!(
            !code.starts_with("DUC") || CODES.iter().any(|c| c.code == code),
            "{code} isn't in findings::CODES"
        );
        Self {
            severity,
            code: code.into(),
            source: Source::Ductus,
            message: message.into(),
            file: None,
            line: None,
            column: None,
            end_line: None,
            end_column: None,
            interface: None,
            hint: None,
            text: None,
        }
    }

    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code, message)
    }

    pub fn warning(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code, message)
    }

    pub fn note(code: &str, message: impl Into<String>) -> Self {
        Self::new(Severity::Note, code, message)
    }

    /// A finding of the TypeScript checker or of our lints in it (`DX`), printed as it always was.
    pub fn diagnostic(d: &ductus_script::Diagnostic, root: &Path) -> Self {
        // Codes 90000+ are Ductus lints; 0 a line of tsc's that wasn't understood (shown as it is);
        // the rest TypeScript's own.
        let (code, source) = if d.code >= 90_000 {
            (format!("DX{}", d.code - 90_000), Source::Ductus)
        } else if d.code == 0 {
            ("DUC127".to_string(), Source::Ductus)
        } else {
            (format!("TS{}", d.code), Source::Typescript)
        };
        let severity = match d.category.as_str() {
            "error" => Severity::Error,
            "warning" => Severity::Warning,
            _ => Severity::Note,
        };
        let file = d.file.as_deref().map(|f| relative(root, f));
        let at = file.as_deref().map(|f| format!("{f}:{}:{} ", d.line, d.column)).unwrap_or_default();
        let mut finding = Self::new(severity, &code, d.message.clone());
        finding.source = source;
        finding.text = Some(format!("{at}{} {code}: {}", d.category, d.message));
        if file.is_some() {
            finding.line = Some(d.line);
            finding.column = Some(d.column);
        }
        finding.file = file;
        finding
    }

    pub fn file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    pub fn interface(mut self, name: &str) -> Self {
        self.interface = Some(name.into());
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn at(mut self, line: u32, column: u32) -> Self {
        (self.line, self.column) = (Some(line), Some(column));
        self
    }

    fn span(mut self, span: Option<Span>) -> Self {
        if let Some(s) = span {
            (self.line, self.column) = (Some(s.start.line), Some(s.start.column));
            if s.end != s.start {
                (self.end_line, self.end_column) = (Some(s.end.line), Some(s.end.column));
            }
        }
        self
    }

    /// How `validate` prints it.
    fn line_of_text(&self) -> String {
        match (&self.text, self.severity) {
            (Some(text), _) => text.clone(),
            (None, Severity::Error) => format!("✗ {}", self.message),
            (None, Severity::Warning) => format!("⚠ {}", self.message),
            (None, Severity::Note) => format!("note: {}", self.message),
        }
    }
}

/// A place in a project file, relative to the project with `/`; line and column from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub file: String,
    pub line: u32,
    pub column: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_column: Option<u32>,
}

impl Place {
    fn of(file: &str, span: Option<Span>) -> Self {
        let (line, column, end) = match span {
            Some(s) => (s.start.line, s.start.column, (s.end != s.start).then_some(s.end)),
            None => (1, 1, None), // not found in the file (it changed while validate ran): its top
        };
        Self { file: file.into(), line, column, end_line: end.map(|e| e.line), end_column: end.map(|e| e.column) }
    }
}

/// A function the engine calls, where interface.yaml names it and where its code declares it
/// (`validate --json`'s `uses`): what an editor's code lenses and go-to-definition read.
#[derive(Debug, Clone, Serialize)]
pub struct Use {
    pub interface: String,
    /// The destination that runs it; none for an interface that answers (respond mode).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    pub function: String,
    /// The `transform:` value that names it, else the `script:` value that holds it, else the
    /// destination's key (`transform` in its interface's `script`).
    pub yaml: Place,
    /// Where it's declared (through re-exports); none when its file doesn't export it (`DUC125`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Place>,
}

/// The path of an analysed file (absolute, `/`) relative to the project.
pub fn relative(root: &Path, file: &str) -> String {
    let root = ductus_runtime::project::key(root);
    file.strip_prefix(&root).map(|r| r.trim_start_matches('/').to_string()).unwrap_or_else(|| file.to_string())
}

/// Where validate's findings go: printed as they come (text), or kept for one JSON document.
pub struct Report {
    root: PathBuf,
    json: bool,
    findings: Vec<Finding>,
    uses: Vec<Use>,
    /// Files read to place findings in them, by path relative to the project.
    texts: RefCell<HashMap<String, Option<String>>>,
}

impl Report {
    pub fn new(root: &Path, json: bool) -> Self {
        let texts = RefCell::new(HashMap::new());
        Self { root: root.to_path_buf(), json, findings: Vec::new(), uses: Vec::new(), texts }
    }

    /// Whether the JSON document is being made (`uses` are only in it).
    pub fn json(&self) -> bool {
        self.json
    }

    /// Where `key` is in `file` (relative to the project): its scalar value, else the key itself
    /// (or the deepest part of it the file has).
    pub fn place(&self, file: &str, key: &[&str]) -> Place {
        let key: Vec<String> = key.iter().map(|k| k.to_string()).collect();
        let span = self
            .text(file)
            .and_then(|t| ductus_core::yaml::locate_value(&t, &key).or_else(|| ductus_core::yaml::locate(&t, &key)));
        Place::of(file, span)
    }

    pub fn add_use(&mut self, used: Use) {
        self.uses.push(used);
    }

    /// A line of text output that isn't a finding (`environment: dev`, `✓ ...`).
    pub fn say(&self, line: impl std::fmt::Display) {
        if !self.json {
            println!("{line}");
        }
    }

    pub fn ok(&self, line: impl std::fmt::Display) {
        self.say(format!("✓ {line}"));
    }

    pub fn add(&mut self, finding: Finding) {
        if !self.json {
            println!("{}", finding.line_of_text());
        }
        self.findings.push(finding);
    }

    /// The findings that make the project invalid.
    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Error).count()
    }

    /// `finding` placed at `key` in `file` (relative to the project), as deep as the file has it.
    pub fn at_key(&self, finding: Finding, file: &str, key: &[impl AsRef<str>]) -> Finding {
        let key: Vec<String> = key.iter().map(|k| k.as_ref().to_string()).collect();
        let span =
            if key.is_empty() { None } else { self.text(file).and_then(|t| ductus_core::yaml::locate(&t, &key)) };
        finding.file(file).span(span)
    }

    /// A file's load error placed where it says (a key, the parser's position, a missing
    /// reference), with the code for how far loading got: `base` + 0 syntax, 1 reference,
    /// 2 setting, 3 rule, 4 anything else (unreadable, unknown).
    pub fn load_error(
        &self,
        base: u32,
        severity: Severity,
        message: String,
        error: &anyhow::Error,
        file: &str,
    ) -> Finding {
        let located = Located::of(error);
        let stage = located.map_or(4, |l| match l.stage {
            Stage::Syntax => 0,
            Stage::Reference => 1,
            Stage::Setting => 2,
            Stage::Rule => 3,
        });
        let finding = Finding::new(severity, &format!("DUC{}", base + stage), message).file(file);
        match located {
            Some(l) => {
                let span = self.text(file).and_then(|t| l.span(&t));
                finding.span(span)
            }
            None => finding,
        }
    }

    fn text(&self, file: &str) -> Option<String> {
        self.texts
            .borrow_mut()
            .entry(file.to_string())
            .or_insert_with(|| std::fs::read_to_string(self.root.join(file)).ok())
            .clone()
    }

    /// The summary line (text), or the whole document (`--json`). True when valid.
    pub fn finish(self, environment: &str) -> anyhow::Result<bool> {
        let errors = self.errors();
        if self.json {
            let warnings = self.findings.iter().filter(|f| f.severity == Severity::Warning).count();
            let document = serde_json::json!({
                "environment": environment,
                "valid": errors == 0,
                "errors": errors,
                "warnings": warnings,
                "findings": self.findings,
                "uses": self.uses,
            });
            println!("{}", serde_json::to_string_pretty(&document)?);
        } else {
            println!("\n{}", if errors == 0 { "valid".to_string() } else { format!("{errors} problem(s)") });
        }
        Ok(errors == 0)
    }
}

/// One of `validate`'s own codes, for the reference page.
pub struct Code {
    pub code: &'static str,
    /// Its usual severity (`DUC205` is an error with `require_about: true`).
    pub severity: &'static str,
    pub title: &'static str,
    /// When it's reported and what to do.
    pub about: &'static str,
}

const fn code(code: &'static str, severity: &'static str, title: &'static str, about: &'static str) -> Code {
    Code { code, severity, title, about }
}

/// Every `DUC` code `validate` reports. A code keeps its meaning once released: a new check gets
/// a new code, and a retired one's number isn't reused.
pub const CODES: &[Code] = &[
    code(
        "DUC100",
        "error",
        "An environment file isn't YAML",
        "`environments/<env>.yaml` doesn't parse: the line and column are where the parser stopped. Usually an indentation or a missing quote.",
    ),
    code(
        "DUC102",
        "error",
        "An environment file has a setting it doesn't know",
        "`environments/<env>.yaml` has a key other than `variables` and `console`, or a value of the wrong kind (`console` is `debug`, `info`, `warn` or `off`). Put every value under `variables:`.",
    ),
    code(
        "DUC104",
        "error",
        "The environment can't be loaded",
        "`--env` names an environment with no file in `environments/`, or its secrets (`secrets/<env>.json`) can't be read. Check the name, or create the file.",
    ),
    code(
        "DUC110",
        "error",
        "resources.yaml isn't YAML",
        "It doesn't parse: the line and column are where the parser stopped.",
    ),
    code(
        "DUC111",
        "error",
        "resources.yaml uses a value the environment doesn't have",
        "A `${NAME}` or `${secret:NAME}` has no value in this environment: the place is the first one missing; the message lists them all. Add it to `environments/<env>.yaml`, or set the secret with `ductus secret set NAME --env <env>`.",
    ),
    code(
        "DUC112",
        "error",
        "resources.yaml has a setting it doesn't know, or a value of the wrong kind",
        "The place is the setting (an unknown key itself). The reference's resources.yaml page lists every setting.",
    ),
    code(
        "DUC113",
        "error",
        "A resources.yaml entry breaks a rule",
        "An entry that parses but can't work as written (an SFTP server without a password or key, an API `url` that isn't http(s), a certificate without its key): the place is the entry.",
    ),
    code("DUC114", "error", "resources.yaml can't be read", "The file exists but can't be read (permissions)."),
    code(
        "DUC115",
        "warning",
        "A certificate's path has no drive letter (Windows)",
        "Windows reads it from the project's drive. Write the whole path, or one relative to the project folder.",
    ),
    code(
        "DUC116",
        "warning",
        "A directory is reached with plain ldap://",
        "Passwords cross the network readable. Use ldaps:// or `starttls: true` outside a test directory.",
    ),
    code(
        "DUC117",
        "warning",
        "A Postgres database's certificate isn't checked",
        "Whoever answers at its address is believed. Set `tls: verify-full` (with `ca:` for a private CA).",
    ),
    code(
        "DUC118",
        "warning",
        "A SQL Server's certificate isn't checked",
        "`trust_server_certificate: true`: whoever answers at its address is believed. Remove it, with `ca:` for a private CA.",
    ),
    code(
        "DUC119",
        "warning",
        "A Windows login to SQL Server from Linux uses NTLM",
        "From Linux, nothing says where the account's domain is, so there's no Kerberos: Microsoft is retiring NTLM and some domains block it. Give `host` as the server's full name, or name the domain controllers in `kdc`.",
    ),
    code(
        "DUC120",
        "error",
        "An interface.yaml isn't YAML",
        "It doesn't parse: the line and column are where the parser stopped.",
    ),
    code(
        "DUC121",
        "error",
        "An interface.yaml uses a value the environment doesn't have",
        "A `${NAME}` or `${secret:NAME}` has no value in this environment: the place is the first one missing. Add it to `environments/<env>.yaml` (or the secret).",
    ),
    code(
        "DUC122",
        "error",
        "An interface.yaml has a setting it doesn't know, or a value of the wrong kind",
        "The place is the setting (an unknown key itself, a port of 70000).",
    ),
    code(
        "DUC123",
        "error",
        "An interface.yaml breaks a rule",
        "Settings that parse but don't go together, or a value out of range (`workers` without `isolation: dedicated`, a destination name with capitals, the singular `destination:` removed in 0.7.4: the message says what to write instead): the place is the setting the message names.",
    ),
    code("DUC124", "error", "An interface.yaml can't be read", "The file exists but can't be read (permissions)."),
    code(
        "DUC125",
        "error",
        "An interface's code doesn't load",
        "Its code (a destination's own `script`, or the interface's) doesn't load the way the engine loads it, or doesn't export the function a destination runs (`transform`, or the one `transform:` names): the place is the destination's `transform` or `script`, else the interface's `script`.",
    ),
    code(
        "DUC126",
        "error",
        "TypeScript's compiler isn't installed",
        "`validate` type-checks with TypeScript 7's `tsc`, which every package installs in a `typescript` folder beside the `ductus` program (`/usr/lib/ductus/typescript` for the .deb and .rpm); the message lists where it looked. Without it nothing is called valid: install the whole package (copying only the program leaves it behind), or set `DUCTUS_TSC` to a TypeScript 7 `tsc`. A build from source gets it with `bash scripts/dev/tsc.sh`.",
    ),
    code(
        "DUC127",
        "error",
        "TypeScript's compiler failed",
        "Its `tsc` was found but didn't run, crashed, or printed a line `validate` doesn't read (shown as it is, never dropped: an error when `tsc` failed, else a note). Run the `tsc` the message names with `--version` to see it work; a `tsc` given in `DUCTUS_TSC` must be TypeScript 7's.",
    ),
    code(
        "DUC128",
        "error",
        "An HTTP source's `schema` doesn't load",
        "The file `source.http.schema` names (in the interface's folder) is missing, isn't JSON, or isn't a JSON Schema (draft 2020-12, 2019-09, 7, 6 or 4, read from its `$schema`; 2020-12 without one). The engine wouldn't start the interface. A `$ref` to another file or a URL isn't followed: put the definitions in the file (`$defs`).",
    ),
    code(
        "DUC130",
        "error",
        "ductus.yaml isn't YAML",
        "It doesn't parse: the line and column are where the parser stopped.",
    ),
    code(
        "DUC131",
        "error",
        "ductus.yaml's alerts use a value the environment doesn't have",
        "A `${NAME}` or `${secret:NAME}` under `alerts:` has no value in this environment.",
    ),
    code(
        "DUC132",
        "error",
        "ductus.yaml has a setting it doesn't know, or a value of the wrong kind",
        "The place is the setting.",
    ),
    code(
        "DUC133",
        "error",
        "ductus.yaml breaks a rule",
        "A setting out of range (`audit.keep` under a year, `isolates.heap_mb` under 64) or alerts that can't work as written.",
    ),
    code("DUC134", "error", "ductus.yaml can't be read", "The file exists but can't be read (permissions)."),
    code(
        "DUC150",
        "warning",
        "The Windows service's account can't log in where the project needs it",
        "Shown on Windows only: the service's account and the SQL Server logins that use it (`ductus service account`).",
    ),
    code(
        "DUC200",
        "error",
        "Interfaces want the same port",
        "Two MLLP listeners on one port, MLLP and HTTP on one port, two interfaces handling the same HTTP method and path, or HTTP interfaces on one port with a different `tls` or `allow`. The place is the second interface's source.",
    ),
    code(
        "DUC201",
        "error",
        "A route between interfaces can't work",
        "A route (`destinations: { b: { interface: b } }`) to an interface that doesn't exist or doesn't have `source: internal`, in a format the target doesn't read, or in a loop.",
    ),
    code(
        "DUC202",
        "error",
        "An interface names a resource resources.yaml doesn't have",
        "An SFTP server, database or API named in interface.yaml: add it to resources.yaml, or fix the name (the message lists those defined).",
    ),
    code(
        "DUC203",
        "error",
        "Code names a resource resources.yaml doesn't have",
        "`db(\"name\")` or `api(\"name\")` in TypeScript: the place is the call.",
    ),
    code(
        "DUC204",
        "warning",
        "An internal interface gets nothing",
        "It has `source: internal` but no interface routes to it.",
    ),
    code(
        "DUC205",
        "warning",
        "An interface doesn't say which systems it connects",
        "Name the sending and receiving application or vendor (`about.from`, `about.to`, or on the destination), so `ductus impact` can find it. An error with `require_about: true` in ductus.yaml.",
    ),
    code(
        "DUC206",
        "warning",
        "Code writes to the log for every message in this environment",
        "A `console` call (not in a test) whose lines the environment's `console:` lets through (`info` when it isn't set): each message the code runs for adds a log line, kept with the engine's own. Fine while looking into something; then remove it, or set `console: warn` (or `off`) in `environments/<env>.yaml`. Not reported for an environment that says `console: debug` (development and test, where logging everything is the point).",
    ),
    code(
        "DUC207",
        "warning",
        "A key reads empty in every fixture",
        "`ordering.key` (or `dedupe.keys`) read from each file in the interface's `fixtures/` folder, as the engine reads it when a message arrives, is empty in all of them: the path probably doesn't match where the sender puts the value (`PID-3.1` when the MRN is in `PID-2`). The engine would keep every such message in one lane (or check none for duplicates) and say the interface is `keyless`. Open a fixture, find the value, write its path. Files that aren't messages of the interface's format (a test's expected output) are left out; with no fixtures nothing is checked. A key with a key function (`{ script: key.ts }`) isn't read here: test the function in the interface's tests.",
    ),
    code(
        "DUC208",
        "error",
        "A key function waits for something",
        "A key function (`ordering: { key: { script: key.ts } }`, or one of `dedupe.keys`) is `async`, or its body has an `await` or calls `db()`, `api()` or `fetch()`. A key is read while the sender waits for its ACK, on one thread for every interface's keys, so a key function answers from the message alone: at the engine, every message it answered a promise for would be quarantined. Read the key from the message; look values up in a destination's code instead. Only the function's own body is checked: code it calls in other functions is stopped at the engine (no database or API is reachable there). \"Async\" is read from the code as written: `async`, or a declared return type of `Promise<…>`; a plain function that returns another function's promise without saying so is caught at the engine instead (give a key function a return type).",
    ),
    code(
        "DUC209",
        "warning",
        "Code writes whole messages to the log",
        "A `console` call in a function the engine runs is given the function's whole message (`console.log(msg)`, `` `got ${msg}` ``, `JSON.stringify(msg)`): patient data in the engine's log, which is kept and read with less care than the message store. Log an id and what was decided (`msg.get(\"MSH-10\")`) instead. Reported whatever the environment's `console:` keeps out, since `ductus console` can let any line through for a while; not for an environment that says `console: debug` (development and test). Only a message written as the function's own argument is seen: a copy under another name, or one passed to a helper, isn't.",
    ),
    code(
        "DUC210",
        "error",
        "A TLS setting names the wrong certificate",
        "A listener's `tls.certificate`, or a connection's `ca` or `certificate`, names an entry `certificates:` doesn't have, or one of the wrong kind (a CA where a pair is needed, or the other way round).",
    ),
    code(
        "DUC211",
        "error",
        "A certificate doesn't load",
        "A `certificates:` entry's files can't be read, don't match their key, or have expired: the engine would refuse to start.",
    ),
    code(
        "DUC212",
        "warning",
        "A certificate expires within 30 days",
        "Renew it: the engine alerts too, 30, 14 and 7 days before.",
    ),
    code(
        "DUC213",
        "warning",
        "The REST API is on the network without TLS",
        "Passwords and tokens cross it readable, and browsers won't keep the session cookie: add `tls: { certificate: <name> }` to `api`.",
    ),
    code(
        "DUC214",
        "error",
        "An OpenPGP setting can't work",
        "A source's or destination's `pgp:` names a partner's public key where our secret key is needed (`decrypt` and `sign` take a `pgp:` entry with `private_key_file` or `private_key`), or names no key at all. (A key resources.yaml doesn't define is DUC202.)",
    ),
    code(
        "DUC215",
        "error",
        "An OpenPGP key doesn't load",
        "A `pgp:` entry's key can't be read, is the wrong kind (a public key in `private_key_file`, a secret one in `public_key_file`), its passphrase is missing or wrong, it was revoked, or it has expired: the engine would refuse to start.",
    ),
    code(
        "DUC216",
        "warning",
        "An OpenPGP key expires within 30 days",
        "Extend it (`gpg --quick-set-expire`) or get a new one, and give partners the new public key: the engine alerts too, 30, 14 and 7 days before.",
    ),
    code(
        "DUC217",
        "warning",
        "A destination's `when` lets none of the fixtures through",
        "Each file in the interface's `fixtures/` folder that is a message of its format was checked against the destination's `when:` as the engine checks a message before the destination's code, and every one was refused: at the engine, every such message would be filtered for that destination. Usually a value spelled differently from the sender's (`A1` for `A01`), a path to the wrong field, or `{ not: … }` the wrong way round; the finding quotes why the first fixture was refused. If the fixtures are only of messages the destination shouldn't get, add one it should. Files in another format (a test's expected output) are left out; with no fixtures nothing is checked.",
    ),
    code(
        "DUC218",
        "warning",
        "A fixture doesn't match the HTTP source's `schema`",
        "Each JSON file in the interface's `fixtures/` folder was checked against `source.http.schema` as the engine checks a request body, and this one was rejected: a sender's message like it would be answered `400` and never stored. Either the fixture is wrong (fix it) or the schema is too strict for what the sender really sends (loosen it). The finding quotes the first thing wrong. Files that aren't JSON (a test's expected output) are left out.",
    ),
    code(
        "DUC220",
        "warning",
        "An `allow` list names a host that doesn't resolve",
        "Nothing is let in for it until it resolves (the engine looks again every 5 minutes). DNS seen from here may not be the engine's.",
    ),
    code(
        "DUC221",
        "warning",
        "A sender `about` names isn't allowed",
        "`about.from.hosts` names a host the listener's `allow` would refuse.",
    ),
    code(
        "DUC222",
        "warning",
        "Can't tell whether a sender is allowed",
        "`about.from.hosts` names a host that doesn't resolve from here.",
    ),
    code(
        "DUC223",
        "warning",
        "api.allow leaves out this machine",
        "`ductus status`, `drain` and the web UI on this machine would be refused: add 127.0.0.1 if you use them here.",
    ),
    code(
        "DUC230",
        "error",
        "Directory sign-in can't be set up",
        "`auth.ldap` names a directory resources.yaml doesn't have, or one that can't be used as written.",
    ),
    code(
        "DUC231",
        "warning",
        "Directory sign-in can't tell people apart",
        "Settings under which a renamed person and a new one given a departed person's name look the same (`attributes.id: none`, a `user_filter` that doesn't match one attribute).",
    ),
    code(
        "DUC240",
        "warning",
        "alert.to is set, but there are no alerts",
        "ductus.yaml has no `alerts:`, so nothing is sent: add them, or remove `alert.to`.",
    ),
    code(
        "DUC241",
        "warning",
        "Alerts that may not work as meant",
        "What `alerts:` would do that's probably a mistake (a rule nothing reaches, a channel no rule uses).",
    ),
    code(
        "DUC242",
        "error",
        "alert.to names a channel alerts don't have",
        "Add the channel under `alerts.channels`, or fix the name.",
    ),
    code(
        "DUC243",
        "warning",
        "An owner alerts can't reach",
        "Alerts go to `owner`, but the owner isn't an email address or a team in `owners:` (without a database, accounts can't be checked).",
    ),
    code(
        "DUC244",
        "warning",
        "An owner doesn't match one account",
        "Checked against the database's accounts: renamed, disabled, several accounts, or nobody. The message gives the fix (`ductus owners reassign`).",
    ),
    code(
        "DUC245",
        "error",
        "An interface's cold tier names a store ductus.yaml doesn't have",
        "`archive.cold.store` (the interface's, or ductus.yaml's `archive.cold`) must be a name in ductus.yaml's `cold_stores`. The official build wouldn't start: add the store, or name one that's there.",
    ),
    code(
        "DUC246",
        "note",
        "An interface's cold tier needs the official build",
        "`archive.cold` is set, and this build has no cold tier: its segments stay in Postgres, where searches and reads find them as before. The official build moves them.",
    ),
    code("DUC250", "error", "docs-schema.yaml doesn't load", "It doesn't parse, or declares a field it can't use."),
    code(
        "DUC251",
        "error",
        "A documentation field's value is wrong or missing",
        "A `custom:` value isn't declared in docs-schema.yaml, isn't one of its values, or a required one is missing.",
    ),
    code(
        "DUC300",
        "error",
        "The database can't be checked",
        "`--database-url` (or DUCTUS_DATABASE_URL) was given, but it can't be connected to or read.",
    ),
    code(
        "DUC301",
        "warning",
        "The database connection isn't verified",
        "Whoever answers at its address is believed: add `sslmode=verify-full` to the URL (`sslrootcert=/path/ca.pem` for a private CA).",
    ),
    code(
        "DUC302",
        "warning",
        "Couldn't read how the database connection is protected",
        "The check of the connection's TLS failed; the rest went on.",
    ),
    // DUC303 (lanes would strand waiting messages) and DUC305 (more lanes with messages waiting)
    // were retired in 0.7.4.4.4: a lane change is never refused or reordered now (DUC311).
    code("DUC304", "error", "The lanes couldn't be checked", "Reading the interfaces' lanes failed."),
    code("DUC306", "warning", "A retention change is still running", "Its messages are moving in the background."),
    code(
        "DUC307",
        "warning",
        "A shorter retention waits for a confirmation",
        "It deletes messages, so it waits for `ductus retention confirm <interface>`.",
    ),
    code("DUC308", "warning", "Retention changes at the next start", "Its messages move in the background then."),
    code(
        "DUC309",
        "warning",
        "Retention couldn't be read",
        "Reading the database's retention state failed; the rest went on.",
    ),
    code("DUC310", "warning", "The accounts couldn't be read", "Owners weren't matched to accounts."),
    code(
        "DUC311",
        "note",
        "Lanes change",
        "An interface's `ordering` (its lane count or key) differs from what it runs with, or its old lanes still hold messages: the next start stores new messages in new lanes, sends what waits in the old ones first, and holds a key's new messages behind its older ones. Nothing to do: it's told so you know why some new messages wait.",
    ),
    code(
        "DUC312",
        "warning",
        "Shorter archive windows wait for a confirmation",
        "They'd delete archived messages sooner than the windows applied, so they wait for `ductus retention confirm <interface>` (1.3.3); nothing is deleted from that archive meanwhile.",
    ),
    code(
        "DUC390",
        "note",
        "Not checked against a database",
        "Without `--database-url` (or DUCTUS_DATABASE_URL), lane changes and retention changes aren't checked.",
    ),
    code(
        "DUC391",
        "note",
        "This version hasn't run on the database yet",
        "The lanes interfaces run with aren't recorded in this version's form yet: a change of an interface's lanes is told at its first start (and never refused).",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every code validate reports is listed (with what to do), and every listed one is reported
    /// somewhere: the reference page can't drift from the checks.
    #[test]
    fn every_code_is_listed_and_every_listed_code_is_used() {
        let checks = include_str!("project.rs");
        let used: std::collections::BTreeSet<String> = checks
            .match_indices("\"DUC")
            .map(|(at, _)| checks[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect())
            .filter(|c: &String| c.len() == 6)
            .collect();
        // The load errors' codes are made from a base (`load_error`).
        let all = [0, 1, 2, 3, 4];
        let made: Vec<String> = [(100, &[0, 2, 4][..]), (110, &all), (120, &all), (130, &all)]
            .iter()
            .flat_map(|(base, stages)| stages.iter().map(move |s| format!("DUC{}", base + s)))
            .collect();
        let listed: Vec<&str> = CODES.iter().map(|c| c.code).collect();
        for code in used.iter().map(String::as_str).chain(made.iter().map(String::as_str)) {
            assert!(listed.contains(&code), "{code} is reported but not in CODES");
        }
        for code in &listed {
            assert!(used.contains(*code) || made.iter().any(|m| m == code), "{code} is in CODES but never reported");
        }
        let mut sorted = listed.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, listed, "CODES in order, each once");
    }
}
