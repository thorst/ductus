//! The `ductus` command run as a user would: on a project folder, checking output and exit code.

use ductus_store::testing::TestUsers;
use std::path::Path;
use std::process::Command;

/// Write files into a fresh project folder.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    dir
}

/// Run `ductus <args>` in `dir`; returns (succeeded, stdout + stderr).
fn ductus(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).current_dir(dir).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// The `--json` document at the start of a command's output ([`ductus`] puts stdout first, then
/// stderr). A log line on stderr after it (a slow-statement warning on a busy runner) is not part
/// of the document: Windows CI failed two tests on "trailing characters" that way (0.9.4.3).
fn parse_json(out: &str) -> serde_json::Value {
    serde_json::Deserializer::from_str(out)
        .into_iter::<serde_json::Value>()
        .next()
        .unwrap_or_else(|| panic!("no JSON document: {out}"))
        .unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// `ductus <args>` with no database configured at all.
fn without_a_database(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(args)
        .current_dir(dir)
        .env_remove("DUCTUS_DATABASE_URL")
        .output()
        .unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// A command's stdout is its result, which scripts capture (`TOKEN=$(ductus token create …)`);
/// its log lines go to stderr. Under load sqlx warns about a slow statement (its summary has a
/// `…`): when that went to stdout, tests took it for the token and the engine answered "missing
/// `Authorization`" (a header that isn't ASCII). `RUST_LOG=debug` logs every statement.
#[test]
fn a_commands_log_never_reaches_its_output() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("log-test-{nanos}");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(args)
            .env("DUCTUS_DATABASE_URL", &db)
            .env("RUST_LOG", "debug")
            .output()
            .unwrap()
    };
    let out = run(&["token", "create", &name, "--role", "viewer"]);
    let _ = run(&["token", "revoke", &name]);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stderr.contains("DEBUG"), "the log is on stderr: {stderr}");
    assert_eq!(stdout.lines().count(), 1, "only the token: {stdout}");
    assert!(stdout.starts_with("dux_") && stdout.trim().is_ascii(), "{stdout}");
}

/// The community edition says there's nothing to license and refuses license files (1.2.1):
/// storage, the command and the API are open; reading a file is the official build's.
#[test]
fn the_community_edition_takes_no_license() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).env("DUCTUS_DATABASE_URL", &db).output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ok, out) = run(&["license"]);
    assert!(ok && out.contains("edition: community") && out.contains("license: none needed"), "{out}");
    let (ok, out) = run(&["license", "show", "--json"]);
    let status = parse_json(&out);
    assert!(ok, "{out}");
    assert_eq!(
        (&status["edition"], &status["takes_licenses"], &status["state"]),
        (&"community".into(), &false.into(), &"none".into())
    );
    assert!(status["banner"].is_null(), "{out}");
    let file = dir.path().join("mercy.ductus-license");
    std::fs::write(&file, r#"{"ductus_license": 1}"#).unwrap();
    let (ok, out) = run(&["license", "install", file.to_str().unwrap()]);
    assert!(!ok && out.contains("wasn't installed") && out.contains("community edition"), "{out}");
}

/// The docs' reference pages are made by `ductus reference docs` and committed: a change to a
/// command, an API operation, a setting, an Event Log ID, a metric or an audit action that isn't
/// written into them fails here.
#[test]
fn the_reference_pages_are_current() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(docs.join("SUMMARY.md"), dir.path().join("SUMMARY.md")).unwrap();
    let (ok, out) = ductus(dir.path(), &["reference", dir.path().to_str().unwrap()]);
    assert!(ok, "{out}");
    let read = |p: &Path| std::fs::read_to_string(p).unwrap().replace("\r\n", "\n");
    let mut stale = Vec::new();
    if read(&dir.path().join("SUMMARY.md")) != read(&docs.join("SUMMARY.md")) {
        stale.push("SUMMARY.md".to_string());
    }
    fn files(root: &Path, at: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(at).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { files(root, &p, out) } else { out.push(p.strip_prefix(root).unwrap().to_path_buf()) }
        }
    }
    let (mut made, mut committed) = (Vec::new(), Vec::new());
    files(&dir.path().join("reference"), &dir.path().join("reference"), &mut made);
    files(&docs.join("reference"), &docs.join("reference"), &mut committed);
    // Not made by `ductus reference`: scripts/dev/dependencies.sh's, and the archive's format (written
    // by hand: it's a promise to readers outside Ductus, docs/reference/archive.md).
    committed.retain(|p| p != Path::new("libraries.md") && p != Path::new("archive.md"));
    made.sort();
    committed.sort();
    if made != committed {
        stale.push(format!("the pages differ: made {made:?}, committed {committed:?}"));
    }
    for page in made.iter().filter(|p| committed.contains(p)) {
        if read(&dir.path().join("reference").join(page)) != read(&docs.join("reference").join(page)) {
            stale.push(format!("reference/{}", page.display()));
        }
    }
    assert!(stale.is_empty(), "run `ductus reference docs` (check.sh does): stale {stale:?}");
}

/// The libraries page (docs/reference/libraries.md) is made by `scripts/dev/dependencies.sh` from
/// Cargo.lock and the web UI's lock file, and records their checksums: a dependency added, bumped
/// or dropped fails here until the page is made again, so each release lists what it contains.
#[test]
fn the_libraries_page_is_current() {
    use sha2::Digest;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let page = std::fs::read_to_string(repo.join("docs/reference/libraries.md")).unwrap();
    let made_from = page.lines().find_map(|l| l.strip_prefix("<!-- made from: ")).unwrap_or_default();
    // Hashed as Git checks them out (.gitattributes: LF everywhere), so Windows agrees with Linux.
    let sha = |file: &str| {
        let text = std::fs::read_to_string(repo.join(file)).unwrap().replace("\r\n", "\n");
        sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let now = format!("Cargo.lock {} ui/package-lock.json {} -->", sha("Cargo.lock"), sha("ui/package-lock.json"));
    assert_eq!(made_from, now, "a lock file changed: run `bash scripts/dev/dependencies.sh` and commit the page");
}

/// ci.yml's release version (scripts/dev/release-version.sh): a tag must say what Cargo.toml says,
/// and a dry run makes a copy of the workspace build `0.0.0-dryrun.<run>`, Cargo.lock included,
/// and the VS Code extension 0.0.0. The extension's version is always Cargo.toml's without its
/// pre-release (`0.7.0-dev` → `0.7.0`; an extension's is three numbers), so the release's `.vsix`
/// is the release's version (release-files.sh checks the file).
#[cfg(target_os = "linux")]
#[test]
fn the_release_version_comes_from_the_tag_or_the_dry_run() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("scripts/dev")).unwrap();
    std::fs::create_dir_all(dir.path().join("editors/vscode")).unwrap();
    for file in ["scripts/dev/release-version.sh", "Cargo.toml", "Cargo.lock", "editors/vscode/package.json"] {
        std::fs::copy(repo.join(file), dir.path().join(file)).unwrap();
    }
    let extension_version = |root: &Path| {
        let text = std::fs::read_to_string(root.join("editors/vscode/package.json")).unwrap();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["version"].as_str().unwrap().to_string()
    };
    let three = env!("CARGO_PKG_VERSION").split('-').next().unwrap();
    assert_eq!(
        extension_version(&repo),
        three,
        "editors/vscode/package.json's version is Cargo.toml's without its pre-release: change them together"
    );
    let run = |args: &[&str]| {
        let out =
            Command::new("bash").arg(dir.path().join("scripts/dev/release-version.sh")).args(args).output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let ours = env!("CARGO_PKG_VERSION");

    let (ok, out, _) = run(&[&format!("refs/tags/v{ours}"), "false", "7"]);
    assert!(ok && out == format!("RELEASE_VERSION={ours}\nRELEASE_KIND=tag\n"), "{out}");
    let (ok, out, err) = run(&["refs/tags/v9.9.9", "false", "7"]);
    assert!(!ok && out.is_empty() && err.contains(&format!("the tag says 9.9.9 but Cargo.toml says {ours}")), "{err}");
    let (ok, out, _) = run(&["refs/heads/main", "false", "7"]);
    assert!(ok && out.is_empty(), "{out}");

    let (ok, out, _) = run(&["refs/heads/main", "true", "42", "--apply"]);
    assert!(ok && out == "RELEASE_VERSION=0.0.0-dryrun.42\nRELEASE_KIND=dry-run\n", "{out}");
    let toml = std::fs::read_to_string(dir.path().join("Cargo.toml")).unwrap();
    assert!(toml.contains("\nversion = \"0.0.0-dryrun.42\"\n") && !toml.contains(ours), "{toml}");
    assert_eq!(extension_version(dir.path()), "0.0.0", "the dry run's extension");
    let lock = std::fs::read_to_string(dir.path().join("Cargo.lock")).unwrap();
    let crates = lock.matches("version = \"0.0.0-dryrun.42\"").count();
    // The Windows service's launcher has a version of its own, which an upgrade compares
    // (crates/ductus-service/Cargo.toml): a release doesn't change it.
    let launcher = std::fs::read_to_string(repo.join("crates/ductus-service/Cargo.toml")).unwrap();
    let launcher = launcher.lines().find(|l| l.starts_with("version = ")).unwrap();
    assert!(lock.contains(&format!("name = \"ductus-service\"\n{launcher}\n")), "the launcher keeps {launcher}");
    assert_eq!(crates, lock.matches("\nname = \"ductus").count() - 1, "every other workspace crate, nothing else");
    // Only our entries: other crates can have our version too (seven did at 0.6.0) and stay as they are.
    let lines: Vec<&str> = lock.lines().collect();
    let ours_in = |line: &str| line.starts_with("name = \"ductus") && line != "name = \"ductus-service\"";
    for pair in lines.windows(2).filter(|p| ours_in(p[0])) {
        assert_ne!(pair[1], format!("version = \"{ours}\""), "{} kept the old version", pair[0]);
    }

    // The crates' own dependencies on each other name no version (only paths): a version there
    // would be one more place a release or a dry run has to change (the first dry run failed on it).
    // Only lines naming one of ours: another crate can have our version (`windows-service = "0.8.0"`
    // at 0.8.0).
    for entry in std::fs::read_dir(repo.join("crates")).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        for line in text.lines().filter(|l| l.trim_start().starts_with("ductus")) {
            assert!(!line.contains("version"), "{}: `{line}`: write `{{ path = ... }}` alone", manifest.display());
        }
    }
}

#[test]
fn there_is_no_default_database() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&["run"][..], &["status"], &["token", "list"], &["doctor"]] {
        let (ok, out) = without_a_database(dir.path(), args);
        assert!(!ok, "{args:?} must not guess a database: {out}");
        assert!(out.contains("no database: set DUCTUS_DATABASE_URL") && out.contains("ductus dev"), "{args:?}: {out}");
    }
    for args in [&["--help"][..], &["run", "--help"], &["status", "--help"], &["dev", "--help"]] {
        let (_, out) = without_a_database(dir.path(), args);
        assert!(!out.contains("todd") && !out.contains("ductus_dev"), "{args:?} shows a personal database: {out}");
    }
}

#[test]
fn an_env_file_supplies_settings_and_the_environment_wins() {
    let parent = tempfile::tempdir().unwrap();
    let (ok, out) = ductus(parent.path(), &["init", "p"]);
    assert!(ok, "{out}");
    let project = parent.path().join("p");
    std::fs::write(
        parent.path().join("ductus.env"),
        "# the service's settings
DUCTUS_ENV=\"prod\"
",
    )
    .unwrap();
    let file = parent.path().join("ductus.env");
    let ports = |env: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command.args(["ports", "--env-file"]).arg(&file).current_dir(&project).env_remove("DUCTUS_ENV");
        if let Some(env) = env {
            command.env("DUCTUS_ENV", env);
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    assert!(ports(None).contains("environment: prod"), "the file's setting is used");
    assert!(ports(Some("dev")).contains("environment: dev"), "a variable that is already set wins");
    // A file that isn't there is an error, not a silent skip.
    let (ok, out) = ductus(&project, &["ports", "--env-file", "missing.env"]);
    assert!(!ok && out.contains("reading the env file"), "{out}");
}

/// A CA installed on this server counts for the engine's database as for MLLP and HTTPS: sqlx
/// trusts the system's certificates (sqlx-core's internal `rustls-native-certs` feature; without
/// it, only bundled Mozilla roots). `SSL_CERT_FILE` stands in for the system's store. Guards that
/// feature name across sqlx bumps. A throwaway TLS Postgres (`scripts/dev/pgtls.sh`).
#[test]
fn the_system_s_trusted_certificates_count() {
    let Some(pg) = ductus_store::testing::PgTls::start() else { return };
    let parent = tempfile::tempdir().unwrap();
    assert!(ductus(parent.path(), &["init", "p"]).0);
    let validate = |system: Option<String>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command
            .arg("validate")
            .current_dir(parent.path().join("p"))
            .env("DUCTUS_DATABASE_URL", pg.url("127.0.0.1", "sslmode=verify-full"))
            .env_remove("SSL_CERT_DIR");
        match system {
            Some(file) => command.env("SSL_CERT_FILE", file),
            None => command.env_remove("SSL_CERT_FILE"),
        };
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    let out = validate(Some(pg.file("ca.pem")));
    assert!(out.contains("✓ database: TLS 1.3, verified (sslmode=verify-full)"), "{out}");
    let out = validate(None);
    assert!(out.contains("✗ database: connecting to PostgreSQL over TLS: the database server's certificate isn't from a CA this server trusts"), "{out}");
}

/// SQL Server's protection, said before anything connects: `trust_server_certificate` on another
/// machine is warned about, refused next to `ca`, and `ports` says what each connection will be.
#[test]
fn validate_and_ports_say_how_sql_server_is_protected() {
    let dir = project(&[
        (
            "interfaces/adt/interface.yaml",
            "name: adt\nsource: { mllp: { port: 6661 } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "resources.yaml",
            "certificates:\n  hospital-ca: { ca_pem: CA }\ndatabases:\n  billing: { sqlserver: { host: sql1.hospital.org, database: b, user: u, trust_server_certificate: true } }\n  claims: { sqlserver: { host: sql2.hospital.org, database: c, user: u, ca: hospital-ca, encrypt: strict } }\n",
        ),
    ]);
    let (_, out) = ductus(dir.path(), &["validate"]);
    assert!(
        out.contains("⚠ database `billing`: `trust_server_certificate: true` doesn't check its certificate"),
        "{out}"
    );
    assert!(!out.contains("`claims`"), "verified: nothing to say: {out}");
    let (ok, out) = ductus(dir.path(), &["ports"]);
    assert!(ok, "{out}");
    assert!(out.contains("TLS, not verified (trust_server_certificate)"), "{out}");
    assert!(out.contains("TDS 8 strict, TLS verified: hospital-ca trusted"), "{out}");

    std::fs::write(
        dir.path().join("resources.yaml"),
        "databases:\n  billing: { sqlserver: { host: h, database: b, user: u, ca: x, trust_server_certificate: true } }\n",
    )
    .unwrap();
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(!ok && out.contains("so `ca` would never be checked"), "{out}");
}

#[test]
fn a_new_project_passes_test_and_validate_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let (ok, out) = ductus(parent.path(), &["init", "hospital"]);
    assert!(ok, "{out}");
    assert!(out.contains("created interfaces/adt-in/ (MLLP on port 6661)"), "{out}");
    assert!(out.contains("git init"), "says to make it a repository: {out}");
    let dir = parent.path().join("hospital");
    let (ok, out) = ductus(&dir, &["test"]);
    assert!(ok && out.contains("passed"), "{out}");
    let (ok, out) = ductus(&dir, &["validate"]);
    assert!(ok, "every environment (dev and prod): {out}");
    // A second interface takes the next port, from ductus.yaml's range.
    let (ok, out) = ductus(&dir, &["new", "interface", "orders"]);
    assert!(ok && out.contains("port 6662"), "{out}");
    let (ok, out) = ductus(&dir, &["init"]);
    assert!(!ok && out.contains("isn't empty"), "{out}");
}

/// Copy a folder into another, recursively.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(|e| e.unwrap()) {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// The code on the docs' "Write interfaces" pages is `examples/guides`' (the CLI crate's
/// `the_guides_code_is_the_example_projects` checks the pages against its files), so the project
/// must pass its own tests and `validate`, as the pages say it does.
#[test]
fn the_guides_example_project_passes_its_tests_and_validate() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/guides");
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&source, dir.path());
    let (ok, out) = ductus(dir.path(), &["test"]);
    assert!(ok && out.contains(" passed, 0 failed"), "{out}");

    // Its resources name secrets: give them values, as `ductus secret set` would for a real one.
    let run = |args: &[&str], key: &str, stdin: &str| {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(args)
            .current_dir(dir.path())
            .env("DUCTUS_SECRET_KEY", key)
            .env_remove("DUCTUS_DATABASE_URL")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ok, key) = run(&["secret", "init"], "", "");
    assert!(ok, "{key}");
    let key = key.lines().next().unwrap().trim().to_string();
    for name in ["BILLING_TOKEN", "EMPI_TOKEN", "FHIR_TOKEN", "PROVIDER_DB_PASSWORD"] {
        let (ok, out) = run(&["secret", "set", name], &key, "a-test-value\n");
        assert!(ok, "{out}");
    }
    let (ok, out) = run(&["validate"], &key, "");
    assert!(ok && out.contains("valid"), "{out}");
    assert!(!out.contains('⚠'), "the guides' examples are written to pass without warnings: {out}");
    let (ok, out) = run(&["validate", "--json"], &key, "");
    let doc: serde_json::Value = parse_json(&out);
    let codes: Vec<&str> = doc["findings"].as_array().unwrap().iter().map(|f| f["code"].as_str().unwrap()).collect();
    assert!(ok && doc["valid"] == true && codes == ["DUC390"], "only the note that no database was checked: {out}");
    let (ok, out) = ductus(dir.path(), &["test", "--json"]);
    let lines = json_lines(&out);
    assert!(ok && lines.iter().filter(|l| l["type"] == "test").all(|l| l["ok"] == true && l["line"].is_u64()), "{out}");
}

/// A test file that reads a fixture as it loads (outside `test(...)`) is told why it can't,
/// instead of "not found (available: none)".
#[test]
fn a_fixture_read_as_the_test_file_loads_says_to_read_it_in_a_test() {
    let dir = project(&[
        (
            "interfaces/a/interface.yaml",
            "name: a\nsource: { mllp: { port: 6661 } }\nscript: t.ts\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/a/t.ts",
            "import type { Message } from \"@ductus/sdk\";\nexport function transform(m: Message) { return m; }\n",
        ),
        ("interfaces/a/fixtures/one.hl7", "MSH|^~\\&|A|B|C|D|20260101||ADT^A01|1|P|2.5\r"),
        (
            "interfaces/a/t.test.ts",
            "import { hl7, test, expect } from \"@ductus/sdk\";\nconst msg = hl7(\"one.hl7\");\ntest(\"x\", () => expect(msg.MSH[9][1]).toBe(\"ADT\"));\n",
        ),
    ]);
    let (ok, out) = ductus(dir.path(), &["test"]);
    assert!(!ok, "{out}");
    assert!(out.contains("fixtures can be read only inside a test"), "{out}");
}

/// A project whose tests pass, fail an `expect` and throw from the code under test.
fn tested() -> tempfile::TempDir {
    project(&[
        (
            "interfaces/adt/interface.yaml",
            "name: adt\nsource: { mllp: { port: 6661 } }\nscript: route.ts\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/adt/route.ts",
            "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(m: Message) {\n  if (m.get(\"PID-3\") === \"\") {\n    throw new Error(\"no PID\");\n  }\n  return m;\n}\n",
        ),
        (
            "interfaces/adt/route.test.ts",
            r#"import { parseHl7, test, expect } from "@ductus/sdk";
import { transform } from "./route.ts";

test("passes", () => {
  expect(1 + 1).toBe(2);
});

test("fails an expect", () => {
  expect({ a: 1 }).toEqual({ a: 2 });
});

test("throws from the code", () => {
  transform(parseHl7("MSH|^~\\&|A|B|C|D|20260101||ADT^A01|1|P|2.5\rPID|1\r"));
});
"#,
        ),
    ])
}

fn json_lines(out: &str) -> Vec<serde_json::Value> {
    out.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}\n{out}"))).collect()
}

/// An object's keys, sorted.
fn keys(v: &serde_json::Value) -> Vec<&str> {
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    keys
}

/// `validate` and `test` spread interfaces over threads (0.7.4.3.1) and still say what one thread
/// said: interfaces in their order (here the first ones' tests take longest, so they finish
/// last), each interface's code and tests in an isolate of its own, so code that reads what
/// another interface's code left in the global scope fails every run (sharing isolates as a start
/// does made that pass or fail by which thread loaded what first).
#[test]
fn validate_and_test_on_threads_say_what_one_thread_said() {
    let mut files: Vec<(String, String)> = Vec::new();
    for i in 0..24 {
        let name = format!("t-{i:02}");
        files.push((
            format!("interfaces/{name}/interface.yaml"),
            format!(
                "name: {name}\nsource: {{ mllp: {{ port: {} }} }}\nscript: route.ts\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n",
                7000 + i
            ),
        ));
        files.push((
            format!("interfaces/{name}/route.ts"),
            "export function transform(m: unknown) {\n  return m;\n}\n".into(),
        ));
        // Interface i's test busy-waits (24 - i) × 8 ms.
        files.push((
            format!("interfaces/{name}/route.test.ts"),
            format!(
                "import {{ expect, test }} from \"@ductus/sdk\";\n\ntest(\"waits\", () => {{\n  const end = Date.now() + {};\n  while (Date.now() < end) {{}}\n  expect(\"{name}\").toBe(\"{name}\");\n}});\n",
                (24 - i) * 8
            ),
        ));
    }
    // `sets` leaves a global at load; `reads` needs it at load, so it fails alone.
    for (port, name, code) in [
        (7100, "sets", "(globalThis as any).LAB = \"x\";\nexport function transform(m: unknown) {\n  return m;\n}\n"),
        (
            7101,
            "reads",
            "if (!(globalThis as any).LAB) {\n  throw new Error(\"LAB not set\");\n}\nexport function transform(m: unknown) {\n  return m;\n}\n",
        ),
    ] {
        files.push((
            format!("interfaces/{name}/interface.yaml"),
            format!(
                "name: {name}\nsource: {{ mllp: {{ port: {port} }} }}\nscript: route.ts\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n"
            ),
        ));
        files.push((format!("interfaces/{name}/route.ts"), code.into()));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let dir = project(&files);

    let (ok, out) = ductus(dir.path(), &["test", "--read-only"]);
    assert!(ok, "{out}");
    let told: Vec<&str> = out.lines().filter(|l| l.starts_with("t-")).collect();
    let expected: Vec<String> = (0..24).map(|i| format!("t-{i:02}")).collect();
    assert_eq!(told, expected, "interfaces in their order:\n{out}");
    assert!(out.contains("reads: no tests") && out.contains("24 passed, 0 failed"), "{out}");
    // `--json` lines are written as each test ends (0.7.6.1), so they come in the order tests
    // finish; each names its interface, and the summary is last.
    let (ok, json) = ductus(dir.path(), &["test", "--read-only", "--json"]);
    assert!(ok, "{json}");
    let lines = json_lines(&json);
    let mut order: Vec<String> = lines.iter().filter_map(|l| l["interface"].as_str().map(str::to_string)).collect();
    order.sort();
    assert_eq!(order, expected, "every interface's line, once");
    assert_eq!(lines.last().unwrap()["type"], "summary", "{json}");

    let mut verdicts = Vec::new();
    for _ in 0..3 {
        let (ok, out) = without_a_database(dir.path(), &["validate", "--read-only", "--json"]);
        assert!(!ok, "{out}");
        let findings: serde_json::Value = parse_json(&out);
        let reads: Vec<String> = findings["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["interface"] == "reads")
            .map(|f| format!("{} {}", f["code"], f["message"]))
            .collect();
        verdicts.push(reads);
    }
    assert!(verdicts[0].iter().any(|f| f.contains("DUC125") && f.contains("LAB not set")), "{verdicts:?}");
    assert!(verdicts.iter().all(|v| *v == verdicts[0]), "the same every run: {verdicts:?}");
}

/// `ductus test --json` is a contract for editors and CI (fields are only ever added): one line
/// per test with where it is, where it failed and both values, then a summary. Text output says
/// where too; `--list` runs nothing; `--filter` chooses by name, and one that matches nothing fails.
#[test]
fn test_reports_where_tests_are_and_where_they_failed_as_text_and_json() {
    let dir = tested();
    let (ok, out) = ductus(dir.path(), &["test"]);
    assert!(!ok, "{out}");
    for expected in [
        "  ✓ passes (",
        "  ✗ fails an expect  (interfaces/adt/route.test.ts:8:1)\n      expected {\"a\":2}, got {\"a\":1}\n      at interfaces/adt/route.test.ts:9:20",
        "  ✗ throws from the code  (interfaces/adt/route.test.ts:12:1)\n      Error: no PID (interfaces/adt/route.ts:5:11)\n          at transform (interfaces/adt/route.ts:5:11)\n          at Object.fn (interfaces/adt/route.test.ts:13:3)",
        "1 passed, 2 failed",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    assert!(!out.contains("ductus:///") && !out.contains("file://"), "no engine frames or URLs: {out}");

    let (ok, out) = ductus(dir.path(), &["test", "--json"]);
    assert!(!ok, "{out}");
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(keys(&lines[0]), ["column", "file", "interface", "line", "ms", "name", "ok", "type"]);
    assert_eq!(
        (&lines[0]["type"], &lines[0]["file"], &lines[0]["line"], &lines[0]["ok"]),
        (&"test".into(), &"interfaces/adt/route.test.ts".into(), &4.into(), &true.into())
    );
    let failed = &lines[1];
    assert_eq!(
        keys(failed),
        ["actual", "column", "error", "expected", "failure", "file", "interface", "line", "ms", "name", "ok", "type"]
    );
    assert_eq!(
        failed["failure"],
        serde_json::json!({ "file": "interfaces/adt/route.test.ts", "line": 9, "column": 20 })
    );
    assert_eq!((&failed["expected"], &failed["actual"]), (&"{\n  \"a\": 2\n}".into(), &"{\n  \"a\": 1\n}".into()));
    let thrown = &lines[2];
    assert_eq!(thrown["failure"], serde_json::json!({ "file": "interfaces/adt/route.ts", "line": 5, "column": 11 }));
    assert!(
        thrown["error"].as_str().unwrap().starts_with("Error: no PID (interfaces/adt/route.ts:5:11)\n"),
        "{thrown}"
    );
    assert!(thrown.get("expected").is_none(), "{thrown}");
    assert_eq!(keys(&lines[3]), ["failed", "ms", "passed", "type"]);
    assert_eq!((&lines[3]["passed"], &lines[3]["failed"]), (&1.into(), &2.into()));

    // Listed, not run: nothing fails.
    let (ok, out) = ductus(dir.path(), &["test", "--list", "--json"]);
    assert!(ok, "{out}");
    let lines = json_lines(&out);
    assert_eq!(keys(&lines[1]), ["column", "file", "interface", "line", "name", "type"]);
    assert_eq!(lines[3], serde_json::json!({ "type": "summary", "tests": 3 }));
    let (ok, out) = ductus(dir.path(), &["test", "--list"]);
    assert!(ok && out.contains("  throws from the code  (interfaces/adt/route.test.ts:12:1)\n"), "{out}");

    let (ok, out) = ductus(dir.path(), &["test", "--filter", "passes"]);
    assert!(ok && out.contains("1 passed, 0 failed"), "{out}");
    let (ok, out) = ductus(dir.path(), &["test", "--filter", "nothing like it"]);
    assert!(!ok && out.contains("no test's name contains `nothing like it`"), "{out}");
}

/// A project whose code and tests write to `console`: at load, in a passing test, in the code under
/// test and in a failing one. Its environments: dev logs everything, prod isn't set (`info`),
/// test only warnings.
fn logging() -> tempfile::TempDir {
    project(&[
        (
            "interfaces/adt/interface.yaml",
            "name: adt\nsource: { mllp: { port: 6661 } }\nscript: route.ts\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/adt/route.ts",
            "import type { Message } from \"@ductus/sdk\";\nconsole.log(\"route.ts loaded\");\n\nexport function transform(m: Message) {\n  console.log(\"routing\", m.get(\"MSH-10\"));\n  console.warn(\"no PV1\");\n  return m;\n}\n",
        ),
        (
            "interfaces/adt/route.test.ts",
            r#"import { parseHl7, test, expect } from "@ductus/sdk";
import { transform } from "./route.ts";

test("logs", () => {
  console.log("checking", { id: 7 });
  transform(parseHl7("MSH|^~\\&|A|B|C|D|20260101||ADT^A01|42|P|2.5\r"));
});

test("silent", () => {});

test("logs, then fails", () => {
  console.error("about to fail");
  expect(1).toBe(2);
});
"#,
        ),
        ("environments/dev.yaml", "console: debug\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        ("environments/test.yaml", "console: warn\n"),
    ])
}

/// What tests write to `console` is theirs: under each test in the text (whether it passed or
/// failed), an `output` field in `--json`, and nothing else on stdout or stderr there.
#[test]
fn console_output_is_shown_under_its_test_and_kept_out_of_json() {
    let dir = logging();
    let (ok, out) = ductus(dir.path(), &["test"]);
    assert!(!ok, "{out}");
    for expected in [
        "adt\n  while loading\n      │ route.ts loaded\n  ✓ logs (",
        "ms)\n      │ checking {\"id\":7}\n      │ routing 42\n      │ no PV1\n  ✓ silent (",
        "  ✗ logs, then fails  (interfaces/adt/route.test.ts:11:1)\n      │ about to fail\n      expected 2, got 1\n",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }

    let (ok, out) = ductus(dir.path(), &["test", "--json"]);
    assert!(!ok, "{out}");
    let lines = json_lines(&out); // stdout and stderr: every line JSON
    assert_eq!(lines.len(), 5, "{out}");
    assert_eq!(lines[0], serde_json::json!({ "type": "output", "interface": "adt", "output": "route.ts loaded\n" }));
    assert_eq!(keys(&lines[1]), ["column", "file", "interface", "line", "ms", "name", "ok", "output", "type"]);
    assert_eq!(lines[1]["output"], "checking {\"id\":7}\nrouting 42\nno PV1\n");
    assert!(lines[2].get("output").is_none(), "{}", lines[2]);
    assert_eq!(lines[3]["output"], "about to fail\n");
    assert_eq!(lines[4]["type"], "summary");

    // A test file that fails to load: what it wrote until then, with the error.
    std::fs::write(
        dir.path().join("interfaces/adt/route.test.ts"),
        "console.log(\"starting\");\nthrow new Error(\"no\");\n",
    )
    .unwrap();
    let (ok, out) = ductus(dir.path(), &["test", "--json"]);
    assert!(!ok, "{out}");
    let lines = json_lines(&out);
    assert_eq!((&lines[0]["type"], &lines[0]["output"]), (&"load".into(), &"starting\n".into()));
}

/// A test that runs away (0.7.6.1) fails by name with the guard's reason and what it wrote; the
/// tests before it are reported, those after it run in a fresh runtime (module state starts over),
/// a runaway after an `await` too, and other interfaces' tests are untouched. `--json` lines come
/// as each test ends, not when its interface's tests are done. `--test` chooses by exact name.
#[test]
fn a_runaway_test_fails_by_name_and_the_rest_run_in_a_fresh_runtime() {
    use std::io::BufRead;
    let yaml = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ port: {port} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
        )
    };
    let (loopy, calm) = (yaml("loopy", 6671), yaml("calm", 6672));
    let dir = project(&[
        ("interfaces/loopy/interface.yaml", loopy.as_str()),
        (
            "interfaces/loopy/route.test.ts",
            r#"import { test, expect } from "@ductus/sdk";

let count = 0;
test("counts first", () => {
  count++;
  expect(count).toBe(1);
});
test("loops", () => {
  console.log("looping");
  count = 100;
  while (true) {}
});
test("starts over after a runaway", () => {
  count++;
  expect(count).toBe(1);
});
test("loops after an await", async () => {
  await Promise.resolve();
  while (true) {}
});
test("last", () => {
  expect(1).toBe(1);
});
"#,
        ),
        ("interfaces/calm/interface.yaml", calm.as_str()),
        ("interfaces/calm/calm.test.ts", "import { test } from \"@ductus/sdk\";\n\ntest(\"calm\", () => {});\n"),
    ]);

    // `--timeout` keeps each runaway's wait short (the default is 5 s).
    let started = std::time::Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["test", "--read-only", "--json", "--timeout", "300ms"])
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = Vec::new();
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        let value: serde_json::Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        lines.push((started.elapsed(), value));
    }
    let status = child.wait().unwrap();
    let all: Vec<&serde_json::Value> = lines.iter().map(|(_, l)| l).collect();
    assert!(!status.success(), "{all:#?}");
    let loopy: Vec<&serde_json::Value> = all.iter().copied().filter(|l| l["interface"] == "loopy").collect();
    let names: Vec<&str> = loopy.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["counts first", "loops", "starts over after a runaway", "loops after an await", "last"]);
    let oks: Vec<bool> = loopy.iter().map(|l| l["ok"].as_bool().unwrap()).collect();
    assert_eq!(oks, [true, false, true, false, true], "{loopy:#?}");
    for runaway in [loopy[1], loopy[3]] {
        assert!(runaway["error"].as_str().unwrap().contains("300ms timeout"), "{runaway}");
        assert_eq!(runaway["file"], "interfaces/loopy/route.test.ts", "{runaway}");
        assert!((300..5_000).contains(&runaway["ms"].as_u64().unwrap()), "{runaway}");
    }
    assert_eq!((&loopy[1]["line"], &loopy[1]["output"]), (&8.into(), &"looping\n".into()));
    assert!(all.iter().any(|l| l["interface"] == "calm" && l["ok"] == true), "{all:#?}");
    let summary = all.last().unwrap();
    assert_eq!((&summary["passed"], &summary["failed"]), (&4.into(), &2.into()), "{summary}");
    assert!(summary.get("notRun").is_none(), "{summary}");
    // Streamed: the first test's line came out before the two runaways' 600 ms, not with the last.
    let at = |name: &str| lines.iter().find(|(_, l)| l["name"] == name).unwrap().0;
    let (first, last) = (at("counts first"), at("last"));
    assert!(last - first >= std::time::Duration::from_millis(500), "first line at {first:?}, last at {last:?}");

    // `--test` is the exact name ("loops" isn't "loops after an await"), in the text output too.
    let (ok, out) =
        ductus(dir.path(), &["test", "--read-only", "--timeout", "300ms", "--test", "loops", "--test", "last"]);
    assert!(!ok, "{out}");
    for expected in [
        "loopy\n  ✗ loops  (interfaces/loopy/route.test.ts:8:1)\n      │ looping\n      stopped: the script ran longer than its 300ms timeout",
        "  ✓ last (",
        "1 passed, 1 failed",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    let (ok, out) = ductus(dir.path(), &["test", "--read-only", "--test", "calm", "--test", "count"]);
    assert!(!ok && out.contains("  ✓ calm (") && out.contains("no test is named `count`"), "{out}");
    let (ok, out) = ductus(dir.path(), &["test", "--read-only", "--timeout", "0s"]);
    assert!(!ok && out.contains("`--timeout` must be above 0"), "{out}");
}

/// `GET path` on 127.0.0.1:port, its body (or None while nothing answers).
fn http_get(port: u16, path: &str) -> Option<String> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut text = String::new();
    stream.read_to_string(&mut text).ok()?;
    text.split_once("\r\n\r\n").map(|(_, body)| body.to_string())
}

/// A debugger's connection (the Chrome DevTools Protocol over a WebSocket), for the tests.
mod cdp {
    use futures_util::{SinkExt, StreamExt};
    use std::collections::HashMap;
    use tokio_tungstenite::tungstenite::Message;

    pub type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    /// Send a command; its id.
    pub async fn send(socket: &mut Socket, id: &mut i64, method: &str, params: serde_json::Value) -> i64 {
        *id += 1;
        let text = serde_json::json!({ "id": *id, "method": method, "params": params }).to_string();
        socket.send(Message::Text(text.into())).await.unwrap();
        *id
    }

    /// The next message that's `wanted` (an event by method, an answer by id). Scripts' URLs by
    /// id go into `scripts` on the way (a paused frame names its script by id).
    pub async fn next(
        socket: &mut Socket,
        scripts: &mut HashMap<String, String>,
        wanted: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let wait = async {
            while let Some(Ok(message)) = socket.next().await {
                if let Message::Text(text) = message {
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if v["method"] == "Debugger.scriptParsed" {
                        let p = &v["params"];
                        scripts.insert(p["scriptId"].as_str().unwrap().into(), p["url"].as_str().unwrap().into());
                    }
                    if wanted(&v) {
                        return v;
                    }
                }
            }
            panic!("the debugger's connection closed");
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), wait).await.expect("no answer in 20 s")
    }

    /// Send a command and wait for its answer.
    pub async fn ask(
        socket: &mut Socket,
        id: &mut i64,
        scripts: &mut HashMap<String, String>,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        let asked = send(socket, id, method, params).await;
        next(socket, scripts, |v| v["id"] == asked).await
    }

    /// The URL of the script a paused frame is in.
    pub fn script(frame: &serde_json::Value, scripts: &HashMap<String, String>) -> String {
        scripts.get(frame["location"]["scriptId"].as_str().unwrap()).cloned().unwrap_or_default()
    }
}

/// `ductus test --inspect` as a debugger sees it: the target listed, a pause at `debugger;` with
/// the test's locals, and Todd's condition: an endless loop runs on while a debugger is attached
/// (past the limit, 1 s here) and, once it detaches, is stopped within the limit and fails by name,
/// the test after it not run. stdout stays `--json`'s.
#[test]
fn test_inspect_pauses_for_a_debugger_and_an_endless_loop_ends_when_it_detaches() {
    use cdp::{next, script, send};
    let dir = project(&[
        (
            "interfaces/dbg/interface.yaml",
            "name: dbg\nsource: { mllp: { port: 6661 } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/dbg/dbg.test.ts",
            "import { test, expect } from \"@ductus/sdk\";\n\ntest(\"pauses\", () => {\n  const n = 41;\n  debugger;\n  expect(n + 1).toBe(42);\n});\n\ntest(\"loops\", () => {\n  let i = 0;\n  while (true) i++;\n});\n\ntest(\"after\", () => {});\n",
        ),
    ]);
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["test", &format!("--inspect=127.0.0.1:{port}"), "--json", "--timeout", "1s"])
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let list = loop {
        if let Some(body) = http_get(port, "/json/list") {
            break body;
        }
        assert!(std::time::Instant::now() < deadline, "the debugger's port never answered");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let targets: serde_json::Value = serde_json::from_str(&list).unwrap();
    let target = &targets[0];
    assert_eq!(target["title"], "dbg tests");
    assert!(target["url"].as_str().unwrap().ends_with("/interfaces/dbg/dbg.test.ts"), "{target}");
    assert!(http_get(port, "/json/version").unwrap().contains("\"Protocol-Version\":\"1.3\""));
    let ws = target["webSocketDebuggerUrl"].as_str().unwrap().to_string();

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let detached_at = rt.block_on(async {
        let (mut socket, _) = tokio_tungstenite::connect_async(ws.as_str()).await.unwrap();
        let (id, scripts) = (&mut 0, &mut std::collections::HashMap::new());
        for method in ["Runtime.enable", "Debugger.enable", "Runtime.runIfWaitingForDebugger"] {
            let asked = send(&mut socket, id, method, serde_json::json!({})).await;
            next(&mut socket, scripts, |v| v["id"] == asked).await;
        }
        let paused = next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
        let frame = paused["params"]["callFrames"][0].clone();
        assert!(script(&frame, scripts).ends_with("/interfaces/dbg/dbg.test.ts"), "{frame}");
        let params = serde_json::json!({ "callFrameId": frame["callFrameId"], "expression": "n" });
        let asked = send(&mut socket, id, "Debugger.evaluateOnCallFrame", params).await;
        let n = next(&mut socket, scripts, |v| v["id"] == asked).await;
        assert_eq!(n["result"]["result"]["value"], 41, "{n}");
        send(&mut socket, id, "Debugger.resume", serde_json::json!({})).await;

        // The second test loops; with the debugger attached it still runs past the 1 s limit
        // (`--timeout`): pausing it lands inside the loop.
        tokio::time::sleep(std::time::Duration::from_millis(2_000)).await;
        send(&mut socket, id, "Debugger.pause", serde_json::json!({})).await;
        let in_loop = next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
        let frame = &in_loop["params"]["callFrames"][0];
        assert!(script(frame, scripts).ends_with("/interfaces/dbg/dbg.test.ts"), "{frame}");
        // Detach while paused: the loop goes on, and the limit applies to it from now.
        socket.close(None).await.unwrap();
        std::time::Instant::now()
    });

    let out = child.wait_with_output().unwrap();
    let ended = detached_at.elapsed();
    assert!(ended < std::time::Duration::from_secs(5), "stopped within the 1 s limit after detaching: {ended:?}");
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines = json_lines(&stdout); // only JSON on stdout
    // The test before it reported, the runaway failed by name; the one after it isn't run (its
    // debugger's session was the old runtime's).
    assert_eq!((&lines[0]["name"], &lines[0]["ok"]), (&"pauses".into(), &true.into()), "{stdout}");
    assert_eq!((&lines[1]["name"], &lines[1]["ok"], &lines[1]["line"]), (&"loops".into(), &false.into(), &9.into()));
    assert!(lines[1]["error"].as_str().unwrap().contains("1s timeout"), "{stdout}");
    assert_eq!(lines[2]["name"], "after", "{stdout}");
    assert!(lines[2]["notRun"].as_str().unwrap().contains("debugger"), "{stdout}");
    assert!(lines[2].get("ok").is_none(), "{stdout}");
    assert_eq!((&lines[3]["type"], &lines[3]["notRun"]), (&"summary".into(), &1.into()), "{stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for said in [
        format!("dbg: waiting for a debugger on 127.0.0.1:{port}"),
        "debugger attached: no time limit on the tests while it is".into(),
        "debugger detached: the time limit applies again".into(),
    ] {
        assert!(stderr.contains(&said), "missing {said:?} in\n{stderr}");
    }
}

/// What VS Code's debugger does to every source-mapped script: a breakpoint at line 0, column 0, to
/// bind the person's breakpoints before the code runs. In a module whose only code is a function
/// (the usual route.ts), V8 used to move that breakpoint into the function, onto the person's own,
/// and VS Code 1.149 took the stop for its own and went on (0.8.10.5): it must land at the module's
/// top level, before any of its code runs.
#[test]
fn a_debuggers_line_0_breakpoint_stops_before_a_module_of_functions_runs() {
    use cdp::{next, script, send};
    let dir = project(&[
        (
            "interfaces/dbg/interface.yaml",
            "name: dbg\nsource: { mllp: { port: 6662 } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        ("interfaces/dbg/route.ts", "export function transform(n: number): number {\n  return n + 1;\n}\n"),
        (
            "interfaces/dbg/dbg.test.ts",
            "import { test, expect } from \"@ductus/sdk\";\nimport { transform } from \"./route.ts\";\n\ntest(\"adds\", () => {\n  expect(transform(1)).toBe(2);\n});\n",
        ),
    ]);
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["test", &format!("--inspect=127.0.0.1:{port}"), "--json"])
        .current_dir(dir.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let list = loop {
        if let Some(body) = http_get(port, "/json/list") {
            break body;
        }
        assert!(std::time::Instant::now() < deadline, "the debugger's port never answered");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let targets: serde_json::Value = serde_json::from_str(&list).unwrap();
    let ws = targets[0]["webSocketDebuggerUrl"].as_str().unwrap().to_string();

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let (mut socket, _) = tokio_tungstenite::connect_async(ws.as_str()).await.unwrap();
        let (id, scripts) = (&mut 0, &mut std::collections::HashMap::new());
        let at_0 = serde_json::json!({ "urlRegex": "/interfaces/dbg/route\\.ts$", "lineNumber": 0, "columnNumber": 0 });
        for (method, params) in [
            ("Runtime.enable", serde_json::json!({})),
            ("Debugger.enable", serde_json::json!({})),
            ("Debugger.setBreakpointByUrl", at_0),
            ("Runtime.runIfWaitingForDebugger", serde_json::json!({})),
        ] {
            let asked = send(&mut socket, id, method, params).await;
            next(&mut socket, scripts, |v| v["id"] == asked).await;
        }
        let paused = next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
        let frame = &paused["params"]["callFrames"][0];
        assert!(script(frame, scripts).ends_with("/interfaces/dbg/route.ts"), "{frame}");
        assert_eq!(frame["functionName"], "", "at the module's top level, not in transform: {frame}");
        assert_eq!(frame["location"]["lineNumber"], 0, "{frame}");
        send(&mut socket, id, "Debugger.resume", serde_json::json!({})).await;
        let out = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!((&json_lines(&stdout)[0]["name"], &json_lines(&stdout)[0]["ok"]), (&"adds".into(), &true.into()));
    });
}

/// `test` and `validate` write the typings and schemas on every run, and the VS Code extension
/// runs `validate` on every save: a file already as it should be isn't written again (its time
/// unchanged), so the editor's TypeScript server isn't made to check the project again; one that
/// differs is written.
#[test]
fn typings_already_current_are_not_written_again() {
    let dir = logging();
    assert!(ductus(dir.path(), &["types"]).0);
    let files = [".ductus/types/ductus-sdk.d.ts", ".ductus/schema/interface.json"];
    let modified = |file: &str| std::fs::metadata(dir.path().join(file)).unwrap().modified().unwrap();
    let before: Vec<_> = files.iter().map(|f| modified(f)).collect();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(ductus(dir.path(), &["validate"]).0);
    // (This project has a failing test on purpose: only that `test` ran matters here.)
    let (_, out) = ductus(dir.path(), &["test"]);
    assert!(out.contains("passed"), "{out}");
    assert_eq!(files.iter().map(|f| modified(f)).collect::<Vec<_>>(), before, "not written again");

    std::fs::write(dir.path().join(files[0]), "// old").unwrap();
    assert!(ductus(dir.path(), &["types"]).0);
    assert!(std::fs::read_to_string(dir.path().join(files[0])).unwrap().contains("declare module \"@ductus/sdk\""));
}

/// `ductus types` adds VS Code's "Ductus: debug these tests" to `.vscode/launch.json` (made if
/// missing, added beside the project's own, never over one of the same name), and `--interface`
/// takes the open file's folder as that configuration passes it.
#[test]
fn types_adds_the_debug_configuration_and_interface_takes_a_folder() {
    let dir = logging();
    let (ok, out) = ductus(dir.path(), &["types"]);
    assert!(ok && out.contains(".vscode/launch.json has \"Ductus: debug these tests\""), "{out}");
    let read = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(dir.path().join(".vscode/launch.json")).unwrap()).unwrap()
    };
    let ours = read()["configurations"].clone();
    assert_eq!(ours[0]["attachSimplePort"], 9229);
    assert_eq!(ours[0]["runtimeArgs"], serde_json::json!(["test", "--inspect", "--interface", "${fileDirname}"]));
    assert_eq!(ours[1]["name"], "Ductus: debug this message");
    assert_eq!(ours[1]["runtimeArgs"], serde_json::json!(["try", "${file}", "${file}", "--inspect"]));
    assert_eq!(ours[2]["name"], "Ductus: debug this interface");
    assert_eq!(ours[2]["runtimeArgs"], serde_json::json!(["dev", "--inspect", "${fileDirname}"]));
    assert_eq!((&ours[2]["timeout"], &ours[2]["killBehavior"]), (&120_000.into(), &"polite".into()));
    assert_eq!(ours[2]["windows"], serde_json::json!({ "killBehavior": "forceful" }));

    let theirs = serde_json::json!({ "version": "0.2.0", "configurations": [
        { "type": "node", "request": "launch", "name": "Ductus: debug these tests", "runtimeArgs": ["test", "--inspect=9230"] },
        { "type": "node", "request": "launch", "name": "mine" }
    ]});
    std::fs::write(dir.path().join(".vscode/launch.json"), theirs.to_string()).unwrap();
    let (ok, _) = ductus(dir.path(), &["types"]);
    assert!(ok);
    let now = read()["configurations"].clone();
    assert_eq!(
        (&now[0], &now[1]),
        (&theirs["configurations"][0], &theirs["configurations"][1]),
        "the project's own kept"
    );
    assert_eq!(
        (now.as_array().unwrap().len(), &now[2]["name"], &now[3]["name"]),
        (4, &"Ductus: debug this message".into(), &"Ductus: debug this interface".into()),
        "ours added"
    );
    std::fs::write(dir.path().join(".vscode/launch.json"), "// comments\n{}").unwrap();
    let (ok, out) = ductus(dir.path(), &["types"]);
    assert!(ok && out.contains("isn't plain JSON") && out.contains("\"attachSimplePort\": 9229"), "{out}");

    // The open file's folder, absolute or relative, deeper too.
    std::fs::create_dir_all(dir.path().join("interfaces/adt/lib")).unwrap();
    for folder in [dir.path().join("interfaces/adt/lib").display().to_string(), "interfaces/adt".to_string()] {
        let (_, out) = ductus(dir.path(), &["test", "--interface", &folder]);
        assert!(out.contains("adt\n  while loading") && out.contains("✓ logs ("), "{folder}: {out}");
    }
    let (ok, out) = ductus(dir.path(), &["test", "--inspect", "--interface", "interfaces/nowhere"]);
    assert!(
        !ok && out.contains("`--interface interfaces/nowhere` isn't an interface with tests (those with tests: adt)"),
        "{out}"
    );
}

/// `ductus dev --inspect` under real traffic (0.7.2.3, Todd's condition): one interface (`dbg`)
/// under a debugger, another (`other`) sending to a receiver. Paused at a breakpoint, `dbg`'s
/// senders still get their ACKs and `other` goes on; an endless loop in `dbg` runs past its 2 s
/// limit while the debugger is attached (pausing lands in it), the engine and `other` unharmed;
/// once the debugger detaches it's stopped within the limit, its message quarantined, and the
/// messages queued behind it are delivered. Stopping dev while paused doesn't wait for anyone to
/// press "continue" (the message in hand is sent then or at the next start, once). The
/// debugger's handshake is answered while the interface is idle.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn dev_inspect_holds_only_its_interface_and_an_endless_loop_ends_when_the_debugger_detaches() {
    // dev starts its own Postgres: the binaries are downloaded once per user (CI has them).
    if std::env::var("DUCTUS_TEST_DATABASE_URL").is_err() {
        return;
    }
    use cdp::{ask, next, script, send};
    let (dbg_port, other_port, receiver, inspector) = (free_port(), free_port(), free_port(), free_port());
    let code = "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(m: Message) {\n  const id = m.get(\"MSH-10\");\n  if (id === \"PAUSE\") {\n    debugger;\n  }\n  if (id === \"LOOP\") {\n    let i = 0;\n    while (true) i++;\n  }\n  return m;\n}\n";
    let dbg = format!(
        "name: dbg\nscript: route.ts\ntimeout: 2s\nsource: {{ mllp: {{ host: 127.0.0.1, port: {dbg_port} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
    );
    let other = format!(
        "name: other\nsource: {{ mllp: {{ host: 127.0.0.1, port: {other_port} }} }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {receiver} }} }} }}\n"
    );
    let dir = project(&[
        ("interfaces/dbg/interface.yaml", dbg.as_str()),
        ("interfaces/dbg/route.ts", code),
        ("interfaces/other/interface.yaml", other.as_str()),
    ]);
    let out_dir = dir.path().join("interfaces/dbg/out");
    let written = || std::fs::read_dir(&out_dir).map(|d| d.count()).unwrap_or(0);

    // `other`'s receiver: when each message arrived.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", receiver)).await.unwrap();
    type Arrivals = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>;
    let arrived: Arrivals = Default::default();
    let got = arrived.clone();
    tokio::spawn(ductus_mllp::serve(listener, move |m: bytes::Bytes| {
        let text = String::from_utf8_lossy(&m).to_string();
        got.lock().unwrap().insert(text.split('|').nth(9).unwrap_or("").to_string(), std::time::Instant::now());
        async { bytes::Bytes::from_static(b"MSH|^~\\&|LAB|H|EPIC|H|20260101||ACK|1|P|2.5\rMSA|AA|1\r") }
    }));
    let message = |id: &str| format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|{id}|P|2.5\rPID|1||MRN\r");
    let mut to_dbg = ductus_mllp::Client::new(format!("127.0.0.1:{dbg_port}"), std::time::Duration::from_secs(5));
    let mut to_other = ductus_mllp::Client::new(format!("127.0.0.1:{other_port}"), std::time::Duration::from_secs(5));
    /// Send and time the ACK.
    async fn acked(client: &mut ductus_mllp::Client, text: String) -> std::time::Duration {
        let sent = std::time::Instant::now();
        let ack = client.send(text.as_bytes()).await.unwrap();
        assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "{}", String::from_utf8_lossy(&ack));
        sent.elapsed()
    }
    // `n` messages to `other`, then the longest time from sending one to its arrival.
    let mut through_other = async |batch: &str, n: usize| -> std::time::Duration {
        let mut sent = Vec::new();
        for i in 0..n {
            let id = format!("{batch}-{i}");
            sent.push((id.clone(), std::time::Instant::now()));
            acked(&mut to_other, message(&id)).await;
        }
        let all = eventually(async || sent.iter().all(|(id, _)| arrived.lock().unwrap().contains_key(id)));
        assert!(all.await, "{batch}: `other` delivered everything");
        let at = arrived.lock().unwrap();
        sent.iter().map(|(id, when)| at[id] - *when).max().unwrap()
    };

    let log = dir.path().join("dev.log");
    let file = std::fs::File::create(&log).unwrap();
    let mut dev = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["dev", "--threads", "1", "--api-listen", "off", "--inspect", "dbg"])
        .args(["--inspect-address", &format!("127.0.0.1:{inspector}")])
        .current_dir(dir.path())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let stopper = Terminate(dev.id());
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(wait_for_log(&log, "started interfaces=", 120), "{}", read_log());
    assert!(read_log().contains("debugged=1"), "{}", read_log());

    let targets: serde_json::Value = serde_json::from_str(&http_get(inspector, "/json/list").unwrap()).unwrap();
    assert_eq!(targets.as_array().unwrap().len(), 1, "only the debugged interface: {targets}");
    assert_eq!(targets[0]["title"], "dbg (ductus dev)");
    assert!(targets[0]["url"].as_str().unwrap().ends_with("/interfaces/dbg/route.ts"), "{targets}");
    let ws = targets[0]["webSocketDebuggerUrl"].as_str().unwrap();
    let (mut socket, _) = tokio_tungstenite::connect_async(ws).await.unwrap();
    let (id, scripts) = (&mut 0, &mut std::collections::HashMap::new());
    // Answered while `dbg` has nothing to do (no message would wake its thread).
    for method in ["Runtime.enable", "Debugger.enable"] {
        ask(&mut socket, id, scripts, method, serde_json::json!({})).await;
    }
    assert!(wait_for_log(&log, "a debugger attached", 5), "{}", read_log());

    // Paused at a breakpoint: `dbg` still ACKs, `other` goes on.
    let alone = through_other("before", 20).await;
    acked(&mut to_dbg, message("PAUSE")).await;
    let paused = next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
    let frame = paused["params"]["callFrames"][0].clone();
    assert!(script(&frame, scripts).ends_with("/interfaces/dbg/route.ts"), "{frame}");
    let params = serde_json::json!({ "callFrameId": frame["callFrameId"], "expression": "id" });
    let id_there = ask(&mut socket, id, scripts, "Debugger.evaluateOnCallFrame", params).await;
    assert_eq!(id_there["result"]["result"]["value"], "PAUSE", "{id_there}");
    let mut dbg_acks = Vec::new();
    for i in 0..3 {
        dbg_acks.push(acked(&mut to_dbg, message(&format!("Q{i}"))).await);
    }
    let while_paused = through_other("paused", 20).await;
    assert_eq!(written(), 0, "`dbg` waits while paused");
    send(&mut socket, id, "Debugger.resume", serde_json::json!({})).await;
    assert!(eventually(async || written() == 4).await, "the paused message and the 3 behind it: {}", written());

    // An endless loop under the debugger: past the 2 s limit it still runs (pausing lands in it).
    acked(&mut to_dbg, message("LOOP")).await;
    tokio::time::sleep(std::time::Duration::from_millis(3_000)).await;
    send(&mut socket, id, "Debugger.pause", serde_json::json!({})).await;
    let in_loop = next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
    let frame = &in_loop["params"]["callFrames"][0];
    assert!(script(frame, scripts).ends_with("/interfaces/dbg/route.ts"), "{frame}");
    assert_eq!(frame["functionName"], "transform", "{frame}");
    send(&mut socket, id, "Debugger.resume", serde_json::json!({})).await;
    for i in 0..5 {
        dbg_acks.push(acked(&mut to_dbg, message(&format!("B{i}"))).await);
    }
    let while_looping = through_other("looping", 20).await;
    assert_eq!(written(), 4, "nothing behind the loop yet");

    // The debugger detaches: the limit is back; the loop is stopped within it, the rest delivered.
    let detached = std::time::Instant::now();
    socket.close(None).await.unwrap();
    let behind = async || written() == 9;
    let mut delivered = false;
    for _ in 0..200 {
        if behind().await {
            delivered = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let took = detached.elapsed();
    assert!(delivered, "the 5 messages behind the loop were delivered: {}\n{}", written(), read_log());
    assert!(took < std::time::Duration::from_secs(6), "stopped within the 2 s limit after detaching: {took:?}");
    let text = read_log();
    assert!(text.contains("the debugger detached: the time limit (`timeout`) applies again"), "{text}");
    assert!(text.lines().any(|l| l.contains("runaway script stopped") && l.contains("interface=dbg")), "{text}");
    let after = through_other("after", 20).await;
    eprintln!(
        "other's longest wait: alone {alone:?}, dbg paused {while_paused:?}, dbg looping {while_looping:?}, after {after:?}; dbg's ACKs while held: {dbg_acks:?}; stopped {took:?} after detaching"
    );
    for wait in [while_paused, while_looping] {
        assert!(wait < std::time::Duration::from_secs(1), "`other` unaffected: {wait:?}");
    }
    assert!(dbg_acks.iter().all(|a| *a < std::time::Duration::from_secs(1)), "`dbg` ACKed while held: {dbg_acks:?}");

    // Paused again, then dev is stopped: it ends the session itself rather than wait.
    let (mut socket, _) = tokio_tungstenite::connect_async(ws).await.unwrap();
    for method in ["Runtime.enable", "Debugger.enable"] {
        ask(&mut socket, id, scripts, method, serde_json::json!({})).await;
    }
    acked(&mut to_dbg, message("PAUSE")).await;
    next(&mut socket, scripts, |v| v["method"] == "Debugger.paused").await;
    let stopping = std::time::Instant::now();
    stopper.kill(&[]);
    let status = dev.wait().unwrap();
    let took = stopping.elapsed();
    assert!(status.success() && took < std::time::Duration::from_secs(10), "{status:?} after {took:?}\n{}", read_log());
    let text = read_log();
    assert!(text.contains("Postgres stopped") && !text.contains("stopping anyway"), "{text}");
    // Let go by the stop, its function finished either before the workers were told to stop (sent
    // now) or after (left waiting for the next start, as any message in hand at a stop): once,
    // either way.
    let at_stop = written();
    assert!(at_stop == 9 || at_stop == 10, "{at_stop}\n{text}");
    let file = std::fs::File::create(&log).unwrap();
    let mut again = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["dev", "--threads", "1", "--api-listen", "off"])
        .current_dir(dir.path())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let stopper = Terminate(again.id());
    assert!(wait_for_log(&log, "started interfaces=", 120), "{}", read_log());
    assert!(eventually(async || written() == 10).await, "delivered at the next start: {}", written());
    stopper.kill(&[]);
    assert!(again.wait().unwrap().success(), "{}", read_log());
    assert_eq!(written(), 10, "delivered once (it was {at_stop} at the stop)");
}

/// `ductus dev` takes reloads in place (0.7.6.3.1): once its interfaces and API are up it says where
/// (`.ductus/dev-engine.json`) and keeps a token for editors (`.ductus/dev-token`, this account's
/// only); `ductus reload` in the project's folder, with no token given, finds it: A's code changed
/// is applied in place, A alone, the same engine; a change to `dbg` (under `--inspect`) and a
/// changed ductus.yaml are refused with nothing changed, saying to restart. Stopped, the file goes.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn dev_reloads_in_place_and_says_where_editors_find_it() {
    let (port_a, port_dbg, api, inspector) = (free_port(), free_port(), free_port(), free_port());
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let interface = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nscript: route.ts\ndestinations:\n  out: {{ file: {{ dir: '{}' }} }}\n",
            out_dir(name).display()
        )
    };
    let code = |tag: &str| {
        format!(
            "import type {{ Message }} from \"@ductus/sdk\";\n\nexport function transform(m: Message) {{\n  m.set(\"MSH-5\", \"{tag}\");\n  return m;\n}}\n"
        )
    };
    let (a_yaml, dbg_yaml, a1) = (interface("a", port_a), interface("dbg", port_dbg), code("A1"));
    let dir = project(&[
        (".gitignore", ".ductus/\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("interfaces/a/interface.yaml", a_yaml.as_str()),
        ("interfaces/a/route.ts", a1.as_str()),
        ("interfaces/dbg/interface.yaml", dbg_yaml.as_str()),
        ("interfaces/dbg/route.ts", a1.as_str()),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let bin = env!("CARGO_BIN_EXE_ductus");
    let log = dir.path().join("dev.log");
    let file = std::fs::File::create(&log).unwrap();
    let mut dev = Command::new(bin)
        .args(["dev", "--threads", "1", "--api-listen", &format!("127.0.0.1:{api}"), "--inspect", "dbg"])
        .args(["--inspect-address", &format!("127.0.0.1:{inspector}")])
        .current_dir(dir.path())
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let stopper = Terminate(dev.id());
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    let found = dir.path().join(".ductus/dev-engine.json");
    assert!(wait_for_path(&found, 120), "no dev-engine.json:\n{}", read_log());
    let said: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&found).unwrap()).unwrap();
    assert_eq!(said["api"], format!("http://127.0.0.1:{api}"), "{said}");
    assert_eq!(said["pid"], dev.id(), "{said}");
    let token = dir.path().join(".ductus/dev-token");
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&token).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600, "the token is this account's only");

    // In the project's folder, no token or control socket given: this folder's dev engine.
    let reload = || {
        let out = Command::new(bin)
            .args(["reload", "--json"])
            .current_dir(dir.path())
            .env_remove("DUCTUS_API_TOKEN")
            .env_remove("DUCTUS_API_URL")
            .env_remove("DUCTUS_CONTROL")
            .env_remove("RUNTIME_DIRECTORY")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
        (out.status.success(), report, said)
    };
    let (ok, report, said) = reload();
    assert!(ok && report["applied"] == "nothing", "{said}\n{}", read_log());

    std::fs::write(dir.path().join("interfaces/a/route.ts"), code("A2")).unwrap();
    let (ok, report, said) = reload();
    assert!(ok, "{said}\n{}", read_log());
    assert_eq!(report["applied"], "in_place", "{said}");
    let changed: Vec<&str> =
        report["changes"].as_array().unwrap().iter().map(|c| c["interface"].as_str().unwrap()).collect();
    assert_eq!(changed, ["a"], "{said}");
    assert!(stopper.alive(), "the same engine");
    // A takes messages with its new code.
    let mut client = ductus_mllp::Client::new(format!("127.0.0.1:{port_a}"), std::time::Duration::from_secs(5));
    let message = "MSH|^~\\&|EHR|H|LAB|H|20260101||ADT^A01|m1|P|2.5\rPID|1||42\r";
    let ack = client.send(message.as_bytes()).await.unwrap();
    assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "{}", String::from_utf8_lossy(&ack));
    let out = out_dir("a");
    let delivered = eventually(async || {
        std::fs::read_dir(&out)
            .into_iter()
            .flatten()
            .flatten()
            .any(|f| std::fs::read_to_string(f.path()).unwrap_or_default().contains("|A2|"))
    });
    assert!(delivered.await, "A's new code sent it:\n{}", read_log());

    // The interface under the debugger: refused, nothing changed.
    std::fs::write(dir.path().join("interfaces/dbg/route.ts"), code("D2")).unwrap();
    let (ok, report, said) = reload();
    assert!(!ok && report["applied"] == "refused", "{said}");
    let outcome = report["outcome"].as_str().unwrap();
    assert!(outcome.contains("dbg is under the debugger (`--inspect`)"), "{said}");
    assert!(outcome.contains("Nothing changed"), "{said}");
    std::fs::write(dir.path().join("interfaces/dbg/route.ts"), code("A1")).unwrap();

    // What only a start reads: refused, restart.
    std::fs::write(dir.path().join("ductus.yaml"), "isolates: { heap_mb: 96 }\n").unwrap();
    let (ok, report, said) = reload();
    assert!(!ok && report["applied"] == "refused", "{said}");
    assert!(report["outcome"].as_str().unwrap().contains("`ductus dev` doesn't hand over: restart it"), "{said}");
    assert!(stopper.alive(), "still running: {}", read_log());

    stopper.kill(&[]);
    assert!(dev.wait().unwrap().success(), "{}", read_log());
    assert!(!found.exists(), "dev-engine.json goes when dev stops");
    assert!(token.exists(), "the token stays for the next start");
}

/// `ductus try` runs one message through every destination's function and sends nothing: what
/// each would do (sent and what, filtered and why), a write refused and reported instead of made,
/// each call's console lines, from a file or a fixture, as text or JSON; the interface by name or by
/// a path inside it.
#[test]
fn try_runs_one_message_through_every_destination_and_sends_nothing() {
    let dir = project(&[
        (
            "interfaces/orders/interface.yaml",
            "name: orders\nsource: { mllp: { port: 6661 } }\nscript: route.ts\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations:\n  lab:\n    mllp: { host: 127.0.0.1, port: 7001 }\n    transform: toLab\n  audit:\n    file: { dir: out }\n    transform: toAudit\n  billing:\n    file: { dir: out }\n    transform: toBilling\n",
        ),
        (
            "interfaces/orders/route.ts",
            "import { db, type Message } from \"@ductus/sdk\";\n\nexport function toLab(msg: Message) {\n  console.log(\"to the lab\", msg.MSH[10]);\n  msg.set(\"MSH-5\", \"LAB\");\n  return msg;\n}\n\nexport async function toAudit(msg: Message) {\n  await db(\"audit_db\").execute(\"INSERT INTO seen VALUES ($1)\", [msg.MSH[10]]);\n  return msg;\n}\n\nexport function toBilling(msg: Message) {\n  return null;\n}\n",
        ),
        (
            "resources.yaml",
            "databases:\n  audit_db:\n    postgres: { host: 127.0.0.1, port: 1, database: audit, user: ductus, password: x }\n",
        ),
        ("interfaces/orders/fixtures/o01.hl7", "MSH|^~\\&|EHR|HOSP|X|HOSP|20261101||ORM^O01|77|P|2.5\rPID|1||123456\r"),
    ]);
    let (ok, out) = ductus(dir.path(), &["try", "orders", "--fixture", "o01.hl7"]);
    assert!(ok, "{out}");
    for expected in [
        "orders: fixture o01.hl7, received ",
        "through the code as it is now (code version ",
        "); nothing sent\n",
        "  lab: sent\n      │ to the lab 77\n      MSH|^~\\&|EHR|HOSP|LAB|HOSP|20261101||ORM^O01|77|P|2.5\n      PID|1||123456\n",
        "  audit: not decided: writes to database `audit_db`: not made by `ductus try`\n",
        "  billing: filtered\n",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    let file = dir.path().join("interfaces/orders/fixtures/o01.hl7");
    let (ok, out) = ductus(dir.path(), &["try", file.to_str().unwrap(), file.to_str().unwrap(), "--json"]);
    assert!(ok, "{out}");
    let document: serde_json::Value = parse_json(&out);
    assert!(chrono_like(&document["received_at"]), "{document}");
    let destinations = document["trial"]["destinations"].as_array().unwrap();
    let names: Vec<&str> = destinations.iter().map(|d| d["destination"].as_str().unwrap()).collect();
    assert_eq!(names, ["audit", "billing", "lab"], "by name, as the engine makes their workers");
    assert_eq!(
        (&destinations[2]["decision"], &destinations[2]["console"]),
        (&"sent".into(), &"to the lab 77\n".into())
    );
    assert!(destinations[2]["output"].as_str().unwrap().contains("|LAB|"));
    assert_eq!(destinations[0]["decision"], "not_comparable");
    assert_eq!(destinations[1]["decision"], "filtered");

    let (ok, out) = ductus(dir.path(), &["try", "orders"]);
    assert!(!ok && out.contains("give the message: a file, `--fixture NAME`, or `--message ID`"), "{out}");
}

/// ductus.yaml's `timezone` reaches a running engine's schedules: a run's `due` is told on the
/// site's clock with its offset (India: +05:30 all year, so the test holds on any date).
#[test]
fn a_schedule_tells_its_runs_on_the_sites_clock() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("zone-test-{nanos}");
    let yaml = format!(
        "name: {name}\nsource: {{ schedule: {{ every: 1h }} }}\nformat: text\nscript: run.ts\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n"
    );
    let code = "import type { ScheduledRun } from \"@ductus/sdk\";\n\nexport function transform(run: ScheduledRun) {\n  return JSON.stringify(run);\n}\n";
    let dir = project(&[
        ("ductus.yaml", "timezone: Asia/Kolkata\n"),
        (format!("interfaces/{name}/interface.yaml").as_str(), yaml.as_str()),
        (format!("interfaces/{name}/run.ts").as_str(), code),
    ]);
    let (_engine, log) = start_engine(dir.path(), &db, None, "engine.log");
    let out = dir.path().join(format!("interfaces/{name}/out"));
    let written =
        || std::fs::read_dir(&out).ok()?.flatten().find(|e| !e.file_name().to_string_lossy().starts_with('.'));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while written().is_none() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let file = written().unwrap_or_else(|| panic!("no run written: {}", std::fs::read_to_string(&log).unwrap()));
    let run: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
    let due = run["due"].as_str().unwrap();
    assert!(due.ends_with("+05:30"), "{run}");
    assert_eq!(run["previous"], serde_json::Value::Null, "the first run");
}

/// Messages already waiting when the engine starts are decided as soon as their code loads, before
/// the code versions are saved: they're saved after, with the version that decided them (0.7.3.2),
/// never without one.
#[tokio::test(flavor = "multi_thread")]
async fn messages_waiting_at_the_start_are_saved_with_the_code_that_decided_them() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("decided-test-{nanos}");
    let port = free_port();
    let yaml = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nscript: transform.ts\ndestinations:\n  lab: {{ file: {{ dir: out/lab }} }}\n  archive: {{ file: {{ dir: out/archive }}, transform: archive }}\n"
    );
    let code = "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", \"LAB\");\n  return m;\n}\n\nexport function archive(m: Message) {\n  return m.PID[3][1] === \"2\" ? null : m;\n}\n";
    let dir = project(&[
        (format!("interfaces/{name}/interface.yaml").as_str(), yaml.as_str()),
        (format!("interfaces/{name}/transform.ts").as_str(), code),
    ]);
    // Stored before this engine ran it, with their deliveries (as every engine stores them).
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let destinations = [(name.clone(), "archive".to_string()), (name.clone(), "lab".to_string())];
    let ids = store.destination_ids(&destinations).await.unwrap();
    for i in 1..=3 {
        let payload = format!("MSH|^~\\&|EHR|HOSP|X|HOSP|20261105||ADT^A01|{i}|P|2.5\rPID|1||{i}\r");
        let message = ductus_store::NewMessage {
            interface: &name,
            partition_key: 0,
            ordering_key: None,
            control_id: None,
            payload: payload.as_bytes(),
            relaxed: false,
            destinations: &ids,
            tier: 21,
        };
        store.insert(message).await.unwrap();
    }
    let (_engine, log) = start_engine(dir.path(), &db, None, "engine.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let page = ductus_store::Browse { interface: &name, status: None, before: None, limit: 10 };
    let finished = eventually(async || {
        let rows = store.browse(&page).await.unwrap();
        rows.len() == 3 && rows.iter().all(|m| m.status != ductus_store::Status::Pending)
    });
    assert!(finished.await, "{}", std::fs::read_to_string(&log).unwrap());

    // The version as a start computes it for this project: `try`'s.
    let root = dir.path().to_string_lossy().to_string();
    let rows = store.browse(&page).await.unwrap();
    let id = rows[0].id.to_string();
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["try", &name, "--message", &id, "--root", &root, "--database-url", &db, "--json"])
        .env_remove("DUCTUS_PROJECT")
        .env_remove("DUCTUS_ENV")
        .output()
        .unwrap();
    let tried: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let version = tried["trial"]["code_version"].as_str().unwrap();
    for m in &rows {
        let deliveries = store.deliveries(ductus_store::MessageRef { id: m.id, received_at: m.received_at }).await;
        let deliveries = deliveries.unwrap();
        assert_eq!(deliveries.len(), 2);
        for d in deliveries {
            let by = d.code_version.as_deref().map(ductus_runtime::code::hex);
            assert_eq!(by.as_deref(), Some(version), "message {} to {} ({:?})", m.id, d.destination, d.status);
        }
    }
}

/// An RFC 3339 time, as `--json` gives them.
fn chrono_like(v: &serde_json::Value) -> bool {
    v.as_str().is_some_and(|t| t.len() >= 20 && t.as_bytes()[10] == b'T')
}

/// A `debugger;` left in code (or a test) is a warning (`DX5`): it would pause every debugging session.
#[test]
fn validate_warns_about_a_debugger_statement() {
    let dir = logging();
    let code = "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(m: Message) {\n  debugger;\n  return m;\n}\n";
    std::fs::write(dir.path().join("interfaces/adt/route.ts"), code).unwrap();
    let (ok, out) = ductus(dir.path(), &["validate", "--json"]);
    assert!(ok, "a warning: {out}");
    let document: serde_json::Value = parse_json(&out);
    let dx5: Vec<&serde_json::Value> =
        document["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "DX5").collect();
    assert_eq!(dx5.len(), 1, "{out}");
    assert_eq!(
        (&dx5[0]["file"], &dx5[0]["line"], &dx5[0]["severity"]),
        (&"interfaces/adt/route.ts".into(), &4.into(), &"warning".into())
    );
}

/// Using what a shared file calls `@deprecated` is a warning (`DX6`) with what it says to use,
/// where it's imported, and never in a test.
#[test]
fn validate_warns_about_deprecated_shared_code() {
    let dir = logging();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "lib/codes.ts",
        "/** @deprecated use `translate` */\nexport const old = (s: string) => s;\nexport const translate = (s: string) => s;\n",
    );
    write(
        "interfaces/adt/route.ts",
        "import type { Message } from \"@ductus/sdk\";\nimport { old } from \"../../lib/codes.ts\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", old(\"A\"));\n  return m;\n}\n",
    );
    write(
        "lib/codes.test.ts",
        "import { test, expect } from \"@ductus/sdk\";\nimport { old } from \"./codes.ts\";\ntest(\"old\", () => expect(old(\"A\")).toBe(\"A\"));\n",
    );
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(ok, "a warning: {out}");
    assert!(out.contains("interfaces/adt/route.ts:2:10 warning DX6: `old` is deprecated: use `translate`"), "{out}");
    assert_eq!(out.matches("DX6").count(), 1, "{out}");
}

/// `console` is declared for interface code, and `validate` warns about each call an environment
/// writes to its log (`DUC206`), except where it says `console: debug`; tests' own calls never.
#[test]
fn validate_warns_about_console_calls_an_environment_logs() {
    let dir = logging();
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(ok && !out.contains("TS2584") && !out.contains("console."), "dev logs everything: {out}");

    let (ok, out) = ductus(dir.path(), &["validate", "--env", "prod", "--json"]);
    assert!(ok, "a warning: {out}");
    let document: serde_json::Value = parse_json(&out);
    let found: Vec<(String, u64, String)> = document["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["code"] == "DUC206")
        .map(|f| {
            (f["file"].as_str().unwrap().into(), f["line"].as_u64().unwrap(), f["message"].as_str().unwrap().into())
        })
        .collect();
    assert_eq!(
        found.iter().map(|f| (f.0.as_str(), f.1)).collect::<Vec<_>>(),
        [("interfaces/adt/route.ts", 2), ("interfaces/adt/route.ts", 5), ("interfaces/adt/route.ts", 6)]
    );
    assert!(
        found[0].2.contains(
            "console.log(): environment `prod` writes it to the log at every start (`console:` isn't set, so `info`)"
        ),
        "{}",
        found[0].2
    );
    assert!(found[1].2.contains("for every message this code runs for"), "{}", found[1].2);

    let (ok, out) = ductus(dir.path(), &["validate", "--env", "test"]);
    assert!(ok, "{out}");
    assert!(out.contains("interfaces/adt/route.ts:6:3 console.warn(): environment `test` writes it to the log for every message this code runs for (`console: warn`)"), "{out}");
    assert!(!out.contains("console.log()"), "warn lets only warn and error through: {out}");
}

/// A `console` call given a whole message is told whatever the environment's level keeps out
/// (`DUC209`): in text, in an object, as JSON. An id, or a helper's own argument, isn't one.
#[test]
fn validate_warns_about_whole_messages_in_the_log() {
    let dir = project(&[
        ("environments/prod.yaml", "console: warn\n"),
        (
            "interfaces/adt/interface.yaml",
            "name: adt\nsource: { mllp: { port: 6699 } }\nscript: route.ts\ndestinations: { lab: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/adt/route.ts",
            "import type { Message } from \"@ductus/sdk\";\nexport function say(text: string) {\n  console.log(text);\n}\nexport function transform(msg: Message) {\n  console.log(msg);\n  console.debug(`got ${msg}`);\n  console.log({ msg }, 1);\n  console.log(JSON.stringify(msg));\n  console.log(msg.toString());\n  console.log(msg.get(\"MSH-10\"));\n  [1].forEach((msg) => console.log(msg));\n  return msg;\n}\n",
        ),
    ]);
    let (ok, out) = ductus(dir.path(), &["validate", "--env", "prod", "--json"]);
    assert!(ok, "a warning: {out}");
    let document: serde_json::Value = parse_json(&out);
    let findings = document["findings"].as_array().unwrap();
    let lines: Vec<u64> =
        findings.iter().filter(|f| f["code"] == "DUC209").map(|f| f["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [6, 7, 8, 9, 10], "{out}");
}

/// `ductus validate --json` gives every finding a code, a severity, who found it, and the file
/// with the line and column of the key or code it's about (a wrong value inside a destination, the
/// `transform` naming a missing function, a missing `${...}`, a port two interfaces want, a
/// syntax error where the parser stopped); the text output is as before.
#[test]
fn validate_json_places_each_finding_in_its_file() {
    let dir = project(&[
        (
            "interfaces/a/interface.yaml",
            "name: a\nsource: { mllp: { port: 7001 } }\nscript: t.ts\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations:\n  lab:\n    mllp: { host: localhost, port: 7002 }\n    transform: toLab\n",
        ),
        ("interfaces/a/t.ts", "export function transform(m: string) {\n  const n: number = \"x\";\n  return m;\n}\n"),
        (
            "interfaces/b/interface.yaml",
            "name: b\nsource: { mllp: { port: 7001 } }\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations:\n  receiver:\n    mllp: { host: localhost, port: 70000 }\n",
        ),
        (
            "interfaces/c/interface.yaml",
            "name: c\nsource: { mllp: { port: 7003 } }\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations:\n  receiver:\n    mllp: { host: \"${LAB_HOST}\", port: 7004 }\n",
        ),
        ("interfaces/d/interface.yaml", "name: d\nsource: { mllp: { port: 7005 }\n"),
        (
            "interfaces/e/interface.yaml",
            "name: e\nsource: { mllp: { port: 7001 } }\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations: { receiver: { mllp: { host: localhost, port: 7006 } } }\nworkers: 2\n",
        ),
    ]);
    let (ok, text) = without_a_database(dir.path(), &["validate"]);
    // (The path is written with the platform's separators.)
    assert!(!ok && text.contains("interface.yaml: invalid value: integer `70000`, expected u16"), "{text}");
    let (ok, out) = without_a_database(dir.path(), &["validate", "--json"]);
    assert!(!ok, "{out}");
    let doc: serde_json::Value = parse_json(&out);
    assert_eq!(keys(&doc), ["environment", "errors", "findings", "uses", "valid", "warnings"]);
    assert_eq!((&doc["valid"], &doc["environment"]), (&false.into(), &"dev".into()));
    // Only `a`'s config loads; its `toLab` isn't exported, so its use has no `code`.
    assert_eq!(
        doc["uses"],
        serde_json::json!([{
            "interface": "a", "destination": "lab", "function": "toLab",
            "yaml": { "file": "interfaces/a/interface.yaml", "line": 8, "column": 16, "end_line": 8, "end_column": 21 },
        }])
    );
    let findings = doc["findings"].as_array().unwrap();
    let find = |code: &str| findings.iter().find(|f| f["code"] == code).unwrap_or_else(|| panic!("no {code} in {out}"));
    let place =
        |f: &serde_json::Value| (f["file"].as_str().unwrap().to_string(), f["line"].clone(), f["column"].clone());
    let at = |file: &str, line: u32, column: u32| (file.to_string(), line.into(), column.into());

    // Every finding of the text output is in the JSON, and every error is counted.
    let errors = findings.iter().filter(|f| f["severity"] == "error").count();
    assert_eq!(doc["errors"], errors);
    assert!(text.contains(&format!("{errors} problem(s)")), "{text}");

    let code = find("DUC125");
    assert_eq!(place(code), at("interfaces/a/interface.yaml", 8, 5), "the `transform` naming it");
    assert_eq!(
        (&code["interface"], &code["source"], &code["severity"]),
        (&"a".into(), &"ductus".into(), &"error".into())
    );
    assert_eq!(place(find("DUC122")), at("interfaces/b/interface.yaml", 6, 30), "port: 70000");
    let reference = find("DUC121");
    assert_eq!(place(reference), at("interfaces/c/interface.yaml", 6, 20), "${{LAB_HOST}}");
    assert_eq!((&reference["end_line"], &reference["end_column"]), (&6.into(), &31.into()));
    let syntax = find("DUC120");
    assert_eq!((syntax["file"].as_str(), &syntax["line"]), (Some("interfaces/d/interface.yaml"), &3.into()));
    assert_eq!(place(find("DUC123")), at("interfaces/e/interface.yaml", 5, 1), "workers without dedicated");
    let typescript = find("TS2322");
    assert_eq!(place(typescript), at("interfaces/a/t.ts", 2, 9));
    assert_eq!(typescript["source"], "typescript");
    let note = find("DUC390");
    assert_eq!(
        (&note["severity"], &note["hint"]),
        (&"note".into(), &"set DUCTUS_DATABASE_URL (or --database-url)".into())
    );
    assert!(note.get("file").is_none(), "{note}");
}

/// `validate` type-checks with TypeScript 7's `tsc` and says which version did; `DUCTUS_TSC` picks
/// another; with none where it looks, the project isn't valid (DUC126, saying where it looked), and
/// a `tsc` that doesn't work isn't "no errors" (DUC127). A shared file nothing imports is checked
/// too, and the project folder is only read.
#[test]
fn validate_type_checks_with_typescript_7_and_says_so() {
    let interface = "name: a\nsource: { mllp: { port: 7001 } }\nscript: t.ts\nabout: { from: { application: EHR }, to: { application: Lab } }\ndestinations: { lab: { mllp: { host: localhost, port: 7002 } } }\n";
    let dir = project(&[
        ("interfaces/a/interface.yaml", interface),
        (
            "interfaces/a/t.ts",
            "import type { Message } from \"@ductus/sdk\";\nexport function transform(m: Message) {\n  return m;\n}\n",
        ),
    ]);
    let run = |tsc: Option<&Path>, args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command.args(args).current_dir(dir.path()).env_remove("DUCTUS_DATABASE_URL");
        match tsc {
            Some(path) => command.env("DUCTUS_TSC", path),
            None => command.env_remove("DUCTUS_TSC"),
        };
        let out = command.output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ok, out) = run(None, &["validate"]);
    assert!(ok, "{out}");
    let version = ductus_script::tsc::TSC_VERSION;
    assert!(out.contains(&format!("✓ types: no errors (TypeScript {version})")), "{out}");

    // A shared file nothing imports, with a type error: still checked.
    std::fs::create_dir_all(dir.path().join("lib")).unwrap();
    std::fs::write(dir.path().join("lib/unused.ts"), "export const n: number = \"x\";\n").unwrap();
    let (ok, out) = run(None, &["validate"]);
    assert!(!ok && out.contains("lib/unused.ts:1:14 error TS2322"), "{out}");
    assert!(!out.contains("types: no errors"), "{out}");
    std::fs::remove_file(dir.path().join("lib/unused.ts")).unwrap();

    // Not found: where it looked, and not valid.
    let nowhere = dir.path().join("no-such-tsc");
    let (ok, out) = run(Some(&nowhere), &["validate", "--json"]);
    assert!(!ok, "{out}");
    let doc: serde_json::Value = parse_json(&out);
    let missing = doc["findings"].as_array().unwrap().iter().find(|f| f["code"] == "DUC126").expect(&out).clone();
    assert_eq!(missing["severity"], "error");
    let message = missing["message"].as_str().unwrap();
    assert!(message.contains("DUCTUS_TSC names") && message.contains("no-such-tsc"), "{message}");

    // Found but not a compiler (a file that isn't a program): it failed, not "no errors".
    let (ok, out) = run(Some(&dir.path().join("interfaces/a/t.ts")), &["validate"]);
    assert!(!ok && out.contains("types: not checked"), "{out}");
    assert!(!out.contains("types: no errors"), "{out}");

    // Nothing written into the project beyond what `ductus types` writes.
    let mut written: Vec<String> =
        std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    written.sort();
    assert_eq!(written, [".ductus", ".vscode", "interfaces", "lib", "tsconfig.json"]);
}

/// A key path that reads nothing in any of the interface's fixtures is told before deploy (DUC207),
/// at the key in interface.yaml; fixtures in another format (an expected output) don't count, a
/// key one fixture has is fine, and an interface without fixtures isn't judged.
#[test]
fn validate_warns_when_a_key_reads_empty_in_every_fixture() {
    let interface = |name: &str, port: u16, keys: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ port: {port} }} }}\nabout: {{ from: {{ application: EHR }}, to: {{ application: Lab }} }}\n{keys}destinations: {{ lab: {{ file: {{ dir: out }} }} }}\n"
        )
    };
    // The MRN is in PID-2 here, not PID-3.
    let a01 = "MSH|^~\\&|EHR|H|LAB|H|20261121||ADT^A01|1|P|2.5\rPID|1|123456||||SMITH^J\r";
    let a08 = "MSH|^~\\&|EHR|H|LAB|H|20261121||ADT^A08|2|P|2.5\rPID|1|123456||||SMITH^J\r";
    let good = "MSH|^~\\&|EHR|H|LAB|H|20261121||ADT^A08|3|P|2.5\rPID|1||123456^^^MRN||SMITH^J\r";
    let dir = project(&[
        (
            "interfaces/a/interface.yaml",
            &interface("a", 7101, "ordering: { key: PID-3.1 }\ndedupe: { keys: [ORC-2] }\n"),
        ),
        ("interfaces/a/fixtures/a01.hl7", a01),
        ("interfaces/a/fixtures/a08.hl7", a08),
        ("interfaces/a/fixtures/expected.json", "{\"mrn\": \"123456\"}"),
        ("interfaces/b/interface.yaml", &interface("b", 7102, "ordering: { key: PID-3.1 }\n")),
        ("interfaces/b/fixtures/a01.hl7", a01),
        ("interfaces/b/fixtures/a08.hl7", good),
        ("interfaces/c/interface.yaml", &interface("c", 7103, "ordering: { key: PID-3.1 }\n")),
    ]);
    let (ok, out) = without_a_database(dir.path(), &["validate", "--json"]);
    assert!(ok, "warnings only: {out}");
    let doc: serde_json::Value = parse_json(&out);
    let missed: Vec<&serde_json::Value> =
        doc["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "DUC207").collect();
    let said: Vec<(&str, &str, &serde_json::Value)> =
        missed.iter().map(|f| (f["message"].as_str().unwrap(), f["file"].as_str().unwrap(), &f["line"])).collect();
    assert_eq!(
        said,
        [
            (
                "a: ordering key `PID-3.1` reads empty in all 2 fixtures (a01.hl7, a08.hl7): every message would wait in one lane; is the path right for the sender's messages?",
                "interfaces/a/interface.yaml",
                &4.into()
            ),
            (
                "a: dedupe key `ORC-2` reads empty in all 2 fixtures (a01.hl7, a08.hl7): no message would be checked for duplicates; is the path right for the sender's messages?",
                "interfaces/a/interface.yaml",
                &5.into()
            ),
        ],
        "{out}"
    );
    assert!(missed.iter().all(|f| f["severity"] == "warning" && f["interface"] == "a"), "{out}");
    let (_, text) = without_a_database(dir.path(), &["validate"]);
    assert!(text.contains("⚠ a: ordering key `PID-3.1` reads empty in all 2 fixtures"), "{text}");
}

/// Key functions (0.7.7.3) before deploy: one that waits for anything (`async`, `await`, `db()`,
/// `fetch()`) is refused where it does it (DUC208), a `db()` elsewhere in the same file is the
/// transform's business, and a function the file doesn't export is refused at its key part.
#[test]
fn validate_refuses_key_functions_that_wait_or_are_missing() {
    let interface = |name: &str, port: u16, rest: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ port: {port} }} }}\nabout: {{ from: {{ application: EHR }}, to: {{ application: Lab }} }}\n{rest}destinations: {{ lab: {{ file: {{ dir: out }} }} }}\n"
        )
    };
    const WAITS: &str = r#"import { db, fetch, type Message } from "@ductus/sdk";

export function key(msg: Message): string {
  fetch("https://empi.example.org");
  return msg.get("PID-3.1");
}

export async function slow(msg: Message): Promise<string> {
  return msg.get("PID-3.1");
}

export async function transform(msg: Message) {
  await db("lab").query("SELECT 1");
  return msg;
}
"#;
    let dir = project(&[
        (
            "interfaces/a/interface.yaml",
            &interface(
                "a",
                7111,
                "script: code.ts\nordering: { key: { script: code.ts } }\ndedupe: { keys: [MSH-10, { script: code.ts, function: slow }] }\n",
            ),
        ),
        ("interfaces/a/code.ts", WAITS),
        (
            "interfaces/b/interface.yaml",
            &interface("b", 7112, "ordering: { key: [MSH-4, { script: key.ts, function: mrn }] }\n"),
        ),
        ("interfaces/b/key.ts", "export function key(m: unknown) { return \"\"; }\n"),
    ]);
    let (ok, out) = without_a_database(dir.path(), &["validate", "--json"]);
    assert!(!ok, "errors: {out}");
    let doc: serde_json::Value = parse_json(&out);
    let found = |code: &str| -> Vec<serde_json::Value> {
        doc["findings"].as_array().unwrap().iter().filter(|f| f["code"] == code).cloned().collect()
    };
    let waits: Vec<(String, i64)> = found("DUC208")
        .iter()
        .map(|f| (f["message"].as_str().unwrap().to_string(), f["line"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        waits,
        [
            ("interfaces/a/code.ts:4:3 fetch() in key function `key`: a key is read while the sender waits for its ACK, so it can't wait for anything; read the key from the message alone (look values up in a destination's code instead)".to_string(), 4),
            ("interfaces/a/code.ts:8:23 key function `slow` is async: a key is read while the sender waits for its ACK, so it can't wait for anything; make it a plain function that returns the key".to_string(), 8),
        ],
        "the transform's own `await db()` isn't a key function's: {out}"
    );
    let missing = found("DUC125");
    assert_eq!(missing.len(), 1, "{out}");
    assert!(missing[0]["message"].as_str().unwrap().contains("must export a function named `mrn`"), "{out}");
    assert_eq!((&missing[0]["file"], &missing[0]["line"]), (&"interfaces/b/interface.yaml".into(), &4.into()), "{out}");
}

/// `validate --json`'s `uses`: each function the engine calls, where interface.yaml names it (the
/// `transform:` value, the `script:` value, the destination's key, respond mode's `script:`) and
/// where it's declared, through a renamed re-export into a shared file. What an editor's code
/// lenses and go-to-definition read; the text output has none of it.
#[test]
fn validate_json_uses_name_each_function_and_where_it_s_declared() {
    let about = "about: { from: { application: EHR }, to: { application: Lab } }\n";
    let dir = project(&[
        ("shared/billing.ts", "// billing\nexport function toBilling(m: string) {\n  return m;\n}\n"),
        (
            "interfaces/adt/interface.yaml",
            &format!(
                "name: adt\nsource: {{ mllp: {{ port: 7101 }} }}\nscript: route.ts\n{about}destinations:\n  lab:\n    mllp: {{ host: localhost, port: 7102 }}\n    transform: toLab\n  billing:\n    mllp: {{ host: localhost, port: 7103 }}\n    script: billing.ts\n  archive:\n    file: {{ dir: out }}\n"
            ),
        ),
        (
            "interfaces/adt/route.ts",
            "export function transform(m: string) {\n  return m;\n}\n\nexport const toLab = (m: string) => m;\n",
        ),
        ("interfaces/adt/billing.ts", "export { toBilling as transform } from \"../../shared/billing.ts\";\n"),
        (
            "interfaces/hello/interface.yaml",
            &format!(
                "name: hello\nsource: {{ http: {{ port: 7104, path: /hello, method: GET, mode: respond }} }}\nformat: text\n{about}script: hello.ts\n"
            ),
        ),
        ("interfaces/hello/hello.ts", "export function transform() {\n  return \"hello\";\n}\n"),
    ]);
    let (ok, out) = without_a_database(dir.path(), &["validate", "--json"]);
    assert!(ok, "{out}");
    let doc: serde_json::Value = parse_json(&out);
    let place =
        |file: &str, line: u32, column: u32| serde_json::json!({ "file": file, "line": line, "column": column });
    let yaml = |line: u32, column: u32, end: Option<u32>| {
        let mut p = place("interfaces/adt/interface.yaml", line, column);
        if let Some(end) = end {
            p["end_line"] = line.into();
            p["end_column"] = end.into();
        }
        p
    };
    let used = |destination: &str, function: &str, yaml: serde_json::Value, code: serde_json::Value| serde_json::json!({ "interface": "adt", "destination": destination, "function": function, "yaml": yaml, "code": code });
    let mut hello_yaml = place("interfaces/hello/interface.yaml", 5, 9);
    (hello_yaml["end_line"], hello_yaml["end_column"]) = (5.into(), 17.into());
    assert_eq!(
        doc["uses"],
        serde_json::json!([
            // Destinations by name, as interface.yaml's other checks list them.
            used("archive", "transform", yaml(12, 3, Some(10)), place("interfaces/adt/route.ts", 1, 17)),
            used("billing", "transform", yaml(11, 13, Some(23)), place("shared/billing.ts", 2, 17)),
            used("lab", "toLab", yaml(8, 16, Some(21)), place("interfaces/adt/route.ts", 5, 14)),
            { "interface": "hello", "function": "transform", "yaml": hello_yaml, "code": place("interfaces/hello/hello.ts", 1, 17) },
        ])
    );
    let (ok, text) = without_a_database(dir.path(), &["validate"]);
    assert!(ok && !text.contains("toLab"), "{text}");
}

/// Two interfaces on one port: the second one's source port, in its file.
#[test]
fn validate_json_places_cross_interface_problems_in_the_interface_they_re_about() {
    let about = "about: { from: { application: EHR }, to: { application: Lab } }\n";
    let dir = project(&[
        (
            "interfaces/a/interface.yaml",
            &format!(
                "name: a\nsource: {{ mllp: {{ port: 7001 }} }}\n{about}destinations: {{ nowhere: {{ interface: nowhere }} }}\n"
            ),
        ),
        (
            "interfaces/b/interface.yaml",
            &format!(
                "name: b\n{about}source:\n  mllp:\n    port: 7001\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
            ),
        ),
    ]);
    let (ok, out) = without_a_database(dir.path(), &["validate", "--json"]);
    assert!(!ok, "{out}");
    let doc: serde_json::Value = parse_json(&out);
    let findings = doc["findings"].as_array().unwrap();
    let find = |code: &str| findings.iter().find(|f| f["code"] == code).unwrap_or_else(|| panic!("no {code} in {out}"));
    let port = find("DUC200");
    assert_eq!(
        (&port["file"], &port["line"], &port["column"], &port["interface"]),
        (&"interfaces/b/interface.yaml".into(), &5.into(), &5.into(), &"b".into())
    );
    let route = find("DUC201");
    assert_eq!((&route["file"], &route["line"]), (&"interfaces/a/interface.yaml".into(), &4.into()));
}

#[test]
fn generated_interfaces_pass_test_and_validate_as_generated() {
    let dir = project(&[
        // An existing interface whose port differs per environment: 7001 is taken in prod only.
        ("environments/dev.yaml", "variables:\n  OLD_PORT: 7005\n"),
        ("environments/prod.yaml", "variables:\n  OLD_PORT: 7001\n"),
        ("ductus.yaml", "ports:\n  mllp: 7000-7002\n"),
        (
            "interfaces/old/interface.yaml",
            "name: old\nsource: { mllp: { port: ${OLD_PORT} } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        ("resources.yaml", "sftp:\n  lab: { host: sftp.lab, user: u, password: x, host_key: any }\n"),
    ]);
    let new = |args: &[&str]| ductus(dir.path(), &[&["new", "interface"], args].concat());

    let (ok, out) = new(&["adt-in"]);
    assert!(ok, "{out}");
    assert!(out.contains("created interfaces/adt-in/ (MLLP on port 7000)"), "{out}");
    let (ok, out) = new(&["adt-in-2"]);
    assert!(ok && out.contains("port 7002"), "skips 7001 (used in prod): {out}");
    let (ok, out) = new(&["adt-in-3"]);
    assert!(!ok && out.contains("no free port in 7000-7002 (widen ports.mllp in ductus.yaml or pass --port)"), "{out}");
    let (ok, out) = new(&["adt-in-3", "--port", "7001"]);
    assert!(!ok && out.contains("port 7001 is already used by `old` (prod)"), "{out}");
    assert!(new(&["adt-in-3", "--port", "7100"]).0);

    for (name, args) in [
        ("api", &["--source", "http"][..]),
        ("file-hl7", &["--source", "file"]),
        ("file-json", &["--source", "file", "--format", "json"]),
        ("file-xml", &["--source", "file", "--format", "xml"]),
        ("file-text", &["--source", "file", "--format", "text"]),
        ("file-csv", &["--source", "file", "--format", "csv"]),
        ("file-fixed", &["--source", "file", "--format", "fixed"]),
        ("lab-results", &["--source", "sftp", "--format", "csv"]),
        ("nightly", &["--source", "schedule"]),
        ("nightly-csv", &["--source", "schedule", "--format", "csv"]),
    ] {
        let (ok, out) = new(&[&[name], args].concat());
        assert!(ok, "{name}: {out}");
    }
    assert!(std::fs::read_to_string(dir.path().join("interfaces/api/interface.yaml")).unwrap().contains("port: 8080"));

    // An internal interface prints the line its sender needs, with the output its format reads.
    let (ok, out) = new(&["routed", "--source", "internal"]);
    assert!(ok && out.contains("created interfaces/routed/ (what other interfaces route to it)"), "{out}");
    assert!(
        out.contains(
            "in the sending interface's interface.yaml, add\n  destinations:\n    routed: { interface: routed }\n"
        ),
        "{out}"
    );
    let (ok, out) = new(&["routed-json", "--source", "internal", "--format", "json"]);
    assert!(ok && out.contains("    routed-json: { interface: routed-json, output: json }\n"), "{out}");
    let (ok, out) = new(&["z", "--source", "internal", "--port", "7100"]);
    assert!(!ok && out.contains("--port is for MLLP and HTTP sources"), "{out}");

    let (ok, out) = ductus(dir.path(), &["test"]);
    assert!(ok, "{out}");
    assert!(out.contains("15 passed, 0 failed"), "{out}");
    for env in ["dev", "prod"] {
        let (ok, out) = ductus(dir.path(), &["validate", "--env", env]);
        assert!(ok, "{env}: {out}");
        // The generated `about:` is there to fill in: until then, warnings.
        assert!(out.contains("⚠ adt-in: about.from: add the sending system's `application` or `vendor`"), "{out}");
        assert!(out.contains("⚠ api: about.from: add the calling system's"), "{out}");
        assert!(!out.contains("⚠ api: about.to"), "respond mode has no destination: {out}");
        assert!(!out.contains("⚠ nightly: about.from"), "a schedule has no sender: {out}");
        assert!(!out.contains("⚠ routed: about.from"), "its senders are the interfaces routing to it: {out}");
        assert!(out.contains("⚠ routed: has `source: internal` but no interface routes to it"), "{out}");
    }
    // The printed lines, pasted into senders, are routes `validate` takes.
    for (sender, line) in [
        ("file-hl7", "  routed: { interface: routed }\n"),
        ("file-json", "  routed-json: { interface: routed-json, output: json }\n"),
    ] {
        edit(
            &dir.path().join(format!("interfaces/{sender}/interface.yaml")),
            "destinations:\n",
            &format!("destinations:\n{line}"),
        );
    }
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(ok && !out.contains("no interface routes to it"), "{out}");
    let settings = std::fs::read_to_string(dir.path().join("ductus.yaml")).unwrap();
    std::fs::write(dir.path().join("ductus.yaml"), format!("{settings}require_about: true\n")).unwrap();
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(!ok && out.contains("✗ adt-in: about.from"), "{out}");
    std::fs::write(dir.path().join("ductus.yaml"), settings).unwrap();

    let (ok, out) = new(&["adt-in"]);
    assert!(!ok && out.contains("already exists"), "{out}");
    let (ok, out) = new(&["Bad Name"]);
    assert!(!ok && out.contains("lower-case letters"), "{out}");
    let (ok, out) = new(&["x", "--format", "json"]);
    assert!(!ok && out.contains("an MLLP source carries HL7"), "{out}");
    let (ok, out) = new(&["y", "--source", "sftp", "--server", "emr"]);
    assert!(!ok && out.contains("no sftp server named `emr`"), "{out}");
}

/// A small hospital: Epic sends ADT over a VPN subnet; results come from Quest over SFTP and go to
/// Epic and to billing (an API); a lookup library uses the EMPI and Epic's reporting database.
fn hospital() -> tempfile::TempDir {
    project(&[
        (
            "resources.yaml",
            r#"
databases:
  clarity: { postgres: { host: 10.20.30.9, database: clarity, user: u, tls: verify-full, application: Clarity, vendor: Epic Systems } }
sftp:
  quest: { host: sftp.quest.example.com, user: u, password: p, host_key: any, vendor: Quest }
apis:
  empi: { url: "https://empi.hospital.local/api", application: EMPI, vendor: Rhapsody }
  billing: { url: "https://billing.example.org/v2", headers: { Authorization: Bearer x }, vendor: Experian }
"#,
        ),
        (
            "interfaces/adt-in/interface.yaml",
            r#"name: adt-in
about:
  owner: Integration team
  from: { application: Epic, vendor: Epic Systems, hosts: [10.20.30.0/24] }
  to: { application: Sunquest Lab, vendor: Sunquest }
source: { mllp: { port: 6661 } }
script: transform.ts
destinations: { receiver: { mllp: { host: 10.50.0.7, port: 6662 } } }
"#,
        ),
        (
            "interfaces/adt-in/transform.ts",
            r#"import type { Message } from "@ductus/sdk";
import { enrich } from "../../lib/lookups.ts";
export const transform = (msg: Message) => enrich(msg);
"#,
        ),
        (
            "lib/lookups.ts",
            r#"import { api, db, type Message } from "@ductus/sdk";
export async function enrich(msg: Message) {
  const id = (await api("empi").get(`/patients/${msg.PID[3][1]}`)).json().id;
  const row = await db("clarity").one("SELECT 1 AS x");
  msg.add("ZID", [id, String(row?.x)]);
  return msg;
}
"#,
        ),
        (
            "interfaces/results/interface.yaml",
            r#"name: results
about: { owner: Lab team, to: { application: Epic, vendor: Epic Systems } }
source: { sftp: { server: quest, dir: /out } }
script: transform.ts
destinations:
  emr: { mllp: { host: epic-int.local, port: 7000 } }
  billing: { http: { api: billing, path: /charges }, transform: toBilling, output: json, vendor: Experian }
"#,
        ),
        (
            "interfaces/results/transform.ts",
            r#"import type { Message } from "@ductus/sdk";
export const transform = (msg: Message) => msg;
export const toBilling = (msg: Message) => ({ mrn: msg.PID[3][1] });
"#,
        ),
    ])
}

#[test]
fn validate_checks_the_resources_code_names() {
    let dir = hospital();
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(ok, "{out}");
    assert!(out.contains("✓ resources: 1 database(s), 1 SFTP server(s), 2 API(s)"), "{out}");
    // (Owners are warned only with a database: their texts aren't emails or teams.)
    let warned: Vec<&str> = out.lines().filter(|l| l.starts_with('⚠') && !l.starts_with("⚠ owner `")).collect();
    assert!(warned.is_empty(), "every side names its system: {out}");

    // A typo in a shared library: reported once, where it is, with the names that exist.
    let lib = dir.path().join("lib/lookups.ts");
    std::fs::write(&lib, std::fs::read_to_string(&lib).unwrap().replace("db(\"clarity\")", "db(\"clartiy\")")).unwrap();
    let (ok, out) = ductus(dir.path(), &["validate"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "✗ lib/lookups.ts:4:21 db(\"clartiy\"): no database named `clartiy` in resources.yaml (defined: clarity)"
        ),
        "{out}"
    );
    assert_eq!(out.matches("clartiy\"):").count(), 1, "{out}");

    // An HTTP destination's API must exist too (config, so the engine refuses to start as well).
    let config = dir.path().join("interfaces/results/interface.yaml");
    std::fs::write(&config, std::fs::read_to_string(&config).unwrap().replace("api: billing", "api: biling")).unwrap();
    let (_, out) = ductus(dir.path(), &["validate"]);
    assert!(
        out.contains("✗ interface `results`: destination `billing`: no api named `biling` in resources.yaml (defined: billing, empi)"),
        "{out}"
    );
}

#[test]
fn impact_finds_interfaces_by_vendor_application_and_host() {
    let dir = hospital();
    let (ok, out) = ductus(dir.path(), &["impact", "--vendor", "epic systems"]);
    assert!(ok, "{out}");
    assert_eq!(
        out,
        r#"environment: dev
vendor "epic systems": 2 interface(s) affected, of 2

adt-in  (owner: Integration team)
  source            about.from: Epic (Epic Systems)
                    → listens on :6661 MLLP
  database clarity  database `clarity` in resources.yaml: Clarity (Epic Systems)
                    → 10.20.30.9:5432 Postgres

results  (owner: Lab team)
  destination emr   about.to: Epic (Epic Systems)
                    → epic-int.local:7000 MLLP
"#
    );

    // `--limit`: the first interfaces only, then how many more; the count line is over all.
    let (ok, out) = ductus(dir.path(), &["impact", "--vendor", "epic systems", "--limit", "1"]);
    assert!(ok && out.contains("2 interface(s) affected, of 2") && out.contains("adt-in  (owner"), "{out}");
    assert!(!out.contains("results  (owner") && out.contains("… and 1 more interfaces (--limit 0"), "{out}");

    // The EMPI is only used from a library adt-in's code imports.
    let (_, out) = ductus(dir.path(), &["impact", "--application", "EMPI"]);
    assert!(out.contains("1 interface(s) affected") && out.contains("api empi"), "{out}");
    assert!(out.contains("→ empi.hospital.local:443 HTTPS"), "{out}");

    // A VPN subnet: the senders configured on it and a database inside it.
    let (_, out) = ductus(dir.path(), &["impact", "--host", "10.20.30.0/24"]);
    assert!(out.contains("sender host (about.from.hosts): 10.20.30.0/24"), "{out}");
    assert!(out.contains("database `clarity` in resources.yaml at: 10.20.30.9"), "{out}");
    assert!(out.contains("add --resolve"), "{out}");

    let (ok, out) = ductus(dir.path(), &["impact", "--vendor", "Cerner"]);
    assert!(ok && out.contains("0 interface(s) affected"), "{out}");
    assert!(out.contains("known vendors: Epic Systems, Experian, Quest, Rhapsody, Sunquest"), "{out}");

    let (ok, out) = ductus(dir.path(), &["impact"]);
    assert!(!ok && out.contains("--vendor"), "one of the three is required: {out}");
}

#[test]
fn assets_lists_what_is_shared_and_who_uses_it() {
    let dir = hospital();
    std::fs::write(dir.path().join("lib/orphan.ts"), "export const x = 1;\n").unwrap();
    std::fs::write(dir.path().join("lib/lookups.test.ts"), "// a test isn't something interfaces share\n").unwrap();
    // Another project inside this folder (a stored release, an example): its code isn't shared here.
    std::fs::create_dir_all(dir.path().join("releases/1f2e/interfaces/adt-in")).unwrap();
    std::fs::create_dir_all(dir.path().join("releases/1f2e/lib")).unwrap();
    std::fs::write(dir.path().join("releases/1f2e/interfaces/adt-in/old.ts"), "export const x = 1;\n").unwrap();
    std::fs::write(dir.path().join("releases/1f2e/lib/lookups.ts"), "export const x = 1;\n").unwrap();
    let (ok, out) = ductus(dir.path(), &["assets"]);
    assert!(ok, "{out}");
    for line in [
        "6 asset(s)",
        "  clarity         1 interface  Clarity (Epic Systems)",
        "  billing         1 interface",
        "  lib/lookups.ts  1 interface",
        "  lib/orphan.ts   unused",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    assert!(!out.contains("lookups.test.ts"), "{out}");
    assert!(out.contains("`db(name)`) can't be seen"), "{out}");

    // One, in full: where in the code it's used, and who to ask.
    let (ok, out) = ductus(dir.path(), &["assets", "clarity"]);
    assert!(ok, "{out}");
    assert!(out.contains("  → 10.20.30.9:5432 Postgres"), "{out}");
    assert!(
        out.contains("used by 1 interface(s):\n  adt-in  code (lib/lookups.ts:4)  (owner: Integration team)"),
        "{out}"
    );
    let (_, out) = ductus(dir.path(), &["assets", "lib/lookups.ts"]);
    assert!(out.contains("adt-in  imports it: enrich"), "{out}");

    let (ok, out) = ductus(dir.path(), &["assets", "--unused", "--json"]);
    let unused: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(ok && unused.as_array().unwrap().len() == 1, "{out}");
    assert_eq!((&unused[0]["kind"], &unused[0]["name"]), (&"code".into(), &"lib/orphan.ts".into()));

    let (ok, out) = ductus(dir.path(), &["assets", "clartiy"]);
    assert!(!ok && out.contains("no asset named `clartiy`"), "{out}");
    let (ok, out) = ductus(dir.path(), &["assets", "--kind", "table"]);
    assert!(!ok && out.contains("one of database, api, sftp, ldap, certificate, pgp, code"), "{out}");
}

/// Who imports each export of a shared file, by every way there is, and which nothing does.
#[test]
fn assets_says_who_uses_each_export_of_shared_code() {
    let files = "destinations: { files: { file: { dir: out }, script: t.ts } }";
    let yaml =
        |name: &str, script: &str| format!("name: {name}\nsource: internal\n{}\n", files.replace("t.ts", script));
    let dir = project(&[
        ("interfaces/a/interface.yaml", &yaml("a", "t.ts")),
        (
            "interfaces/a/t.ts",
            "import { named, t } from \"../../lib/index.ts\";\nexport const transform = () => named() + t();\n",
        ),
        ("interfaces/a/t.test.ts", "import { tested } from \"../../lib/codes.ts\";\ntested();\n"),
        ("interfaces/b/interface.yaml", &yaml("b", "../../lib/whole.ts")),
        ("interfaces/c/interface.yaml", &yaml("c", "t.ts")),
        (
            "interfaces/c/t.ts",
            "import * as lib from \"../../lib/codes.ts\";\nexport const transform = () => lib.helped();\n",
        ),
        ("lib/index.ts", "export * from \"./codes.ts\";\nexport { renamed as t } from \"./codes.ts\";\n"),
        ("lib/whole.ts", "export { transform } from \"./base.ts\";\n"),
        ("lib/base.ts", "export const transform = () => \"\";\nexport const spare = 1;\n"),
        (
            "lib/codes.ts",
            "export const named = (): string => within;\nexport const renamed = () => \"\";\n/** @deprecated use `named` */\nexport function helped() { return \"\"; }\nexport const tested = () => 1;\nexport const within = \"w\";\nexport const dead = 1;\nexport type Code = string;\n",
        ),
    ]);
    let (ok, out) = ductus(dir.path(), &["assets", "lib/codes.ts"]);
    assert!(ok, "{out}");
    for line in [
        "  a  through lib/index.ts: named, renamed",
        "  c  imports it: helped",
        "exports:\n  named    used by a\n  renamed  used by a\n  helped   used by c  (deprecated: use `named`)\n  tested   unused: only interfaces/a/t.test.ts imports it\n  within   used only inside this file\n  dead     unused\n",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    let (ok, out) = ductus(dir.path(), &["assets", "--unused"]);
    assert!(ok, "{out}");
    let dead = "exports nothing uses, in files something does:\n  lib/base.ts   spare\n  lib/codes.ts  tested, dead\n";
    assert!(out.contains(dead), "an interface's own script is called by the engine: {out}");
    let (_, out) = ductus(dir.path(), &["assets", "lib/codes.ts", "--json"]);
    let asset: serde_json::Value = serde_json::from_str(&out).unwrap();
    let helped = &asset[0]["exports"][2];
    assert_eq!((&helped["interfaces"], &helped["line"]), (&serde_json::json!(["c"]), &4.into()), "{out}");
    assert_eq!((&helped["shape"], &helped["deprecated"]), (&"()".into(), &"use `named`".into()), "{out}");
}

#[test]
fn find_searches_names_settings_and_code_but_never_a_secret_or_a_message() {
    let dir = hospital();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("environments/dev.yaml", "variables:\n  QUEST_DIR: hunter2dir\n");
    write("secrets/dev.json", "{\n  \"QUEST_PASSWORD\": \"ENC[x]\"\n}\n");
    write("interfaces/adt-in/fixtures/a.hl7", "PID|||100777^QUEST");
    write("interfaces/adt-in/transform.test.ts", "// quest 100777\n");

    let (ok, out) = ductus(dir.path(), &["find", "quest"]);
    assert!(ok, "{out}");
    for line in [
        "assets (1)\n  quest  sftp server, Quest, sftp.quest.example.com:22 SFTP\n",
        "vendors (2)\n  Quest     named in 1 place\n  Sunquest  named in 1 place\n",
        "variables (1)\n  environments/dev.yaml:2  QUEST_DIR\n",
        "secrets (1)\n  secrets/dev.json:2  QUEST_PASSWORD\n",
        "  interfaces/results/interface.yaml:3",
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    // The password written out on the same line isn't shown, nor can it be searched for; a
    // variable's value isn't either, and messages (fixtures, tests) aren't read at all.
    assert!(out.contains("password: …"), "{out}");
    for hidden in ["bearer", "hunter2dir", "ENC[x]", "100777"] {
        let (ok, out) = ductus(dir.path(), &["find", hidden]);
        assert!(!ok && out.contains("nothing has"), "{hidden}: {out}");
    }

    // Every word, in any order; one group; the first of each, and how many more.
    let (ok, out) = ductus(dir.path(), &["find", "--in", "code", "msg", "enrich", "--json"]);
    let found: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(ok && found.as_array().unwrap().len() == 2, "{out}");
    assert_eq!((&found[0]["file"], &found[0]["line"]), (&"interfaces/adt-in/transform.ts".into(), &3.into()), "{out}");
    assert_eq!((&found[1]["file"], &found[1]["interface"]), (&"lib/lookups.ts".into(), &serde_json::Value::Null));
    let (_, out) = ductus(dir.path(), &["find", "msg", "--limit", "1"]);
    assert!(out.contains("more lines of code (--limit 0 lists them all)"), "{out}");
    let (ok, out) = ductus(dir.path(), &["find", "msg", "--in", "table"]);
    assert!(!ok && out.contains("one of interface, destination, asset"), "{out}");

    // An interface that doesn't load is still searched: its text may say why.
    write("interfaces/broken/interface.yaml", "name: broken\nsource: { mlp: { port: 6999 } }\n");
    let (ok, out) = ductus(dir.path(), &["find", "6999"]);
    assert!(ok && out.contains("interfaces/broken/interface.yaml:2"), "{out}");
    write("resources.yaml", "apis:\n  empi: { url: 'http://h', headers: { A: '${secret:NOT_SET}' } }\n");
    let (ok, out) = ductus(dir.path(), &["find", "not_set"]);
    assert!(ok && out.contains("resources.yaml:2"), "{out}");
    assert!(out.contains("it doesn't load, so its entries weren't searched by name"), "{out}");
}

/// `ductus ports | head -1`: when the reader goes away, a report ends quietly (as other Unix
/// tools do) instead of panicking with "failed printing to stdout".
#[cfg(unix)]
#[test]
fn reports_end_quietly_when_the_reader_stops() {
    use std::os::unix::process::ExitStatusExt;
    let dir = hospital();
    // The reader is gone before the child starts (closing it after spawning raced: a quick
    // child could write everything into the pipe's buffer first and exit normally).
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .arg("ports")
        .current_dir(dir.path())
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.signal(), Some(13), "ended by SIGPIPE: {:?}", out.status);
}

#[test]
fn ports_lists_listeners_and_connections_per_environment_and_flags_conflicts() {
    let dir = project(&[
        ("environments/dev.yaml", "variables:\n  ADT_PORT: 6661\n  EPIC: epic-test.local\n"),
        ("environments/prod.yaml", "variables:\n  ADT_PORT: 7661\n  EPIC: epic.local\n"),
        (
            "interfaces/adt/interface.yaml",
            "name: adt\nsource: { mllp: { port: ${ADT_PORT} } }\ndestinations: { receiver: { mllp: { host: ${EPIC}, port: 5000 } } }\n",
        ),
        (
            "interfaces/api/interface.yaml",
            "name: api\nsource: { http: { port: 8080, path: '/patients/{mrn}', method: GET } }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        ("resources.yaml", "databases:\n  pdb: { postgres: { host: db1, database: p, user: u } }\n"),
    ]);

    let (ok, out) = ductus(dir.path(), &["ports", "--env", "prod"]);
    assert!(ok, "{out}");
    let pad = |n: usize| " ".repeat(n);
    assert_eq!(
        out,
        format!(
            "environment: prod

Listening
  PORT  PROTOCOL  HOST       INTERFACE          ROUTE{}TLS   ALLOWED
  7661  MLLP      0.0.0.0    adt{}none  anyone
  7700  HTTP      127.0.0.1  (engine REST API)  /api/v1{}none  anyone
  8080  HTTP      0.0.0.0    api                GET /patients/{{mrn}} (queue)  none  anyone

Connects to
  HOST        PORT  PROTOCOL  USED BY{}TLS
  db1         5432  Postgres  resources.yaml: pdb  TLS if offered, not verified (prefer)
  epic.local  5000  MLLP      adt → receiver{}none

✓ no port conflicts
",
            pad(24),
            pad(45),
            pad(22),
            pad(14),
            pad(7)
        )
    );

    // TLS in and out: what each listener presents and asks for, what each connection trusts and
    // presents, and the API over HTTPS.
    std::fs::write(
        dir.path().join("resources.yaml"),
        "certificates:\n  web: { certificate_pem: C, key_pem: K }\n  hie-ca: { ca_pem: CA }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("interfaces/adt/interface.yaml"),
        "name: adt\nsource: { mllp: { port: ${ADT_PORT}, tls: { certificate: web, clients: { ca: hie-ca } }, allow: [10.1.20.0/24, epic-bridge01] } }\ndestinations: { receiver: { mllp: { host: ${EPIC}, port: 5000, tls: { ca: hie-ca } } } }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("ductus.yaml"),
        "api: { listen: '0.0.0.0:7700', tls: { certificate: web }, allow: [127.0.0.1] }\n",
    )
    .unwrap();
    let (ok, out) = ductus(dir.path(), &["ports", "--env", "prod"]);
    assert!(ok, "{out}");
    let line = |start: &str| out.lines().find(|l| l.trim_start().starts_with(start)).unwrap_or_default().to_string();
    let words =
        |l: String| l.split("  ").map(str::trim).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    assert_eq!(
        words(line("7661")),
        [
            "7661",
            "MLLP over TLS",
            "0.0.0.0",
            "adt",
            "presents web, clients need a certificate from hie-ca",
            "10.1.20.0/24, epic-bridge01"
        ],
        "{out}"
    );
    assert_eq!(
        words(line("7700")),
        ["7700", "HTTPS", "0.0.0.0", "(engine REST API)", "/api/v1", "presents web", "127.0.0.1"]
    );
    assert_eq!(
        words(line("epic.local")),
        ["epic.local", "5000", "MLLP over TLS", "adt → receiver", "TLS: hie-ca trusted"]
    );
    std::fs::remove_file(dir.path().join("ductus.yaml")).unwrap();
    std::fs::write(
        dir.path().join("interfaces/adt/interface.yaml"),
        "name: adt\nsource: { mllp: { port: ${ADT_PORT} } }\ndestinations: { receiver: { mllp: { host: ${EPIC}, port: 5000 } } }\n",
    )
    .unwrap();

    // Dev's ADT port collides with another MLLP listener.
    std::fs::write(
        dir.path().join("interfaces/api/interface.yaml"),
        "name: api\nsource: { mllp: { port: 6661 } }\ndestinations: { files: { file: { dir: out } } }\n",
    )
    .unwrap();
    let (ok, out) = ductus(dir.path(), &["ports"]);
    assert!(!ok, "{out}");
    assert!(out.contains("✗ port 6661: MLLP listeners for both `adt` and `api`"), "{out}");

    // The REST API's port is checked too.
    std::fs::write(dir.path().join("ductus.yaml"), "api: { listen: '0.0.0.0:6661' }\n").unwrap();
    let (ok, out) = ductus(dir.path(), &["ports"]);
    assert!(!ok && out.contains("✗ port 6661: the REST API (`api.listen` in ductus.yaml) and `adt`"), "{out}");
}

#[test]
fn owners_lists_and_reassigns_in_place() {
    let adt = "name: adt\nsource: { mllp: { port: 6661 } }\nabout:\n  owner: Ann Smith   # on call: weekdays\ndestinations:\n  lab: { mllp: { host: lab, port: 1 } }\n  billing: { file: { dir: out }, owner: Billing team }\n";
    let dir = project(&[
        ("interfaces/adt/interface.yaml", adt),
        (
            "interfaces/orders/interface.yaml",
            "name: orders\nsource: { mllp: { port: 6662 } }\nabout: { owner: ann smith }\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        (
            "interfaces/nightly/interface.yaml",
            "name: nightly\nsource: { schedule: { every: 1h } }\nscript: t.ts\ndestinations: { files: { file: { dir: out } } }\n",
        ),
        ("interfaces/nightly/t.ts", "export function transform() { return {}; }\n"),
        (
            "resources.yaml",
            "apis:\n  portal: { url: \"https://portal\", owner: Ann Smith }\n  spare: { url: \"https://spare\" }\n",
        ),
    ]);
    let (ok, out) = without_a_database(dir.path(), &["owners"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Ann Smith (3)\n  adt\n  orders\n  api portal\n\nBilling team (1)\n  adt → billing\n\nno owner (1)\n  nightly"),
        "{out}"
    );
    assert!(out.contains("owners aren't matched to accounts without the database"), "{out}");
    let (ok, out) = without_a_database(dir.path(), &["owners", "--check"]);
    assert!(!ok && out.contains("no database: set DUCTUS_DATABASE_URL"), "{out}");

    // Split Ann's work: orders to Bob first, as a dry run, then for real; then the rest to Carol.
    let (ok, out) = ductus(
        dir.path(),
        &["owners", "reassign", "--from", "Ann Smith", "--to", "Bob", "--interface", "orders", "--dry-run"],
    );
    assert!(ok && out.contains("- about: { owner: ann smith }\n") && out.contains("+ about: { owner: Bob }"), "{out}");
    assert!(out.contains("dry run: would change 1 owner value(s) in 1 file(s)"), "{out}");
    assert!(without_a_database(dir.path(), &["owners"]).1.contains("Ann Smith (3)"), "a dry run writes nothing");
    let (ok, out) =
        ductus(dir.path(), &["owners", "reassign", "--from", "Ann Smith", "--to", "Bob", "--interface", "orders"]);
    assert!(ok && out.contains("changed 1 owner value(s)"), "{out}");
    // Naming an interface leaves resources.yaml alone; naming a resource moves only it.
    assert!(std::fs::read_to_string(dir.path().join("resources.yaml")).unwrap().contains("owner: Ann Smith"));
    let (ok, out) =
        ductus(dir.path(), &["owners", "reassign", "--from", "Ann Smith", "--to", "Dee", "--resource", "portal"]);
    assert!(
        ok && out.contains("resources.yaml\n  2  - portal: { url: \"https://portal\", owner: Ann Smith }   (api portal)\n     + portal: { url: \"https://portal\", owner: Dee }"),
        "{out}"
    );
    let (ok, out) = ductus(dir.path(), &["owners", "reassign", "--from", "ann smith", "--to", "Carol"]);
    assert!(ok && out.contains("interfaces/adt/interface.yaml\n  4  - owner: Ann Smith   # on call: weekdays\n     + owner: Carol   # on call: weekdays"), "{out}");
    let written = std::fs::read_to_string(dir.path().join("interfaces/adt/interface.yaml")).unwrap();
    assert_eq!(written, adt.replace("Ann Smith", "Carol"), "only the value changed");
    let (_, out) = without_a_database(dir.path(), &["owners"]);
    assert!(
        out.contains("Billing team (1)")
            && out.contains("Bob (1)\n  orders")
            && out.contains("Carol (1)\n  adt")
            && out.contains("Dee (1)\n  api portal"),
        "{out}"
    );

    let (ok, out) = ductus(dir.path(), &["owners", "reassign", "--from", "Ann Smith", "--to", "X"]);
    assert!(!ok && out.contains("no `owner: Ann Smith` found (owners: Billing team, Bob, Carol, Dee)"), "{out}");
    let (ok, out) = ductus(dir.path(), &["owners", "reassign", "--from", "Bob", "--to", "X", "--interface", "nope"]);
    assert!(!ok && out.contains("no interface named nope"), "{out}");
    let (ok, out) = ductus(dir.path(), &["owners", "reassign", "--from", "Bob", "--to", "X", "--resource", "nope"]);
    assert!(!ok && out.contains("no resource named nope in resources.yaml"), "{out}");
}

/// With the database, `ductus owners` says which owners are accounts (by username, email or
/// display name), teams in `owners:`, or nobody; `--check` fails until each reaches someone.
#[test]
fn owners_are_matched_to_accounts() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // What this test makes goes when the guard drops at the end, pass or fail (a plain test: no
    // runtime to block); the audit rows stay, as they would for anyone.
    let people = TestUsers::new(&db);
    let (olaf, gone) = (people.name("test-user-owner"), people.name("test-user-gone"));
    let (olaf_name, gone_name, nobody) =
        (format!("Olaf Night {nanos}"), format!("Gone {nanos}"), format!("Nobody {nanos}"));
    let iface = |name: &str, owner: &str| {
        (
            format!("interfaces/{name}/interface.yaml"),
            format!(
                "name: {name}\nsource: {{ mllp: {{ port: {} }} }}\nabout: {{ owner: \"{owner}\" }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n",
                free_port()
            ),
        )
    };
    let files = [iface("a", &olaf_name), iface("b", &gone_name), iface("c", "lab systems"), iface("d", &nobody)];
    let mut files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let resources = format!("apis:\n  portal: {{ url: \"https://portal\", owner: \"{gone_name}\" }}\n");
    files.push(("resources.yaml", &resources));
    files.push(("ductus.yaml", "owners:\n  Lab Systems: { email: lab@example.org }\n"));
    let dir = project(&files);
    let run = |args: &[&str], stdin: &str| {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(args)
            .current_dir(dir.path())
            .env("DUCTUS_DATABASE_URL", &db)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let password = "correct horse staple\n";
    let email = format!("olaf-{nanos}@example.org");
    for (user, name, email) in [(&olaf, &olaf_name, Some(email.as_str())), (&gone, &gone_name, None)] {
        let mut args = vec!["user", "create", user, "--role", "operator", "--display-name", name, "--password-stdin"];
        args.extend(email.map(|e| ["--email", e]).into_iter().flatten());
        let (ok, out) = run(&args, password);
        assert!(ok, "{out}");
    }
    assert!(run(&["user", "disable", &gone], "").0);

    let (ok, out) = run(&["owners"], "");
    assert!(ok, "without --check it only reports: {out}");
    assert!(
        out.contains(&format!(
            "⚠ {olaf_name} (1): user {olaf} ({olaf_name}, {email})\n  write their email: {email}\n  fix: ductus owners reassign --from '{olaf_name}' --to {email}\n  a"
        )),
        "a display name works, but should be the email: {out}"
    );
    assert!(
        out.contains(&format!("✗ {gone_name} (2): account {gone} ({gone_name}) is disabled\n  b\n  api portal")),
        "{out}"
    );
    assert!(out.contains("✓ lab systems (1): team (`owners:` in ductus.yaml)\n  c"), "{out}");
    assert!(out.contains(&format!("✗ {nobody} (1): not a user, not in `owners:`, not an address\n  d")), "{out}");
    assert!(out.contains("2 owner(s) reach nobody or the wrong person"), "{out}");
    // `--limit`: the first owners only, how many more, and the counts still over all of them.
    let (ok, short) = run(&["owners", "--limit", "1"], "");
    let printed = short.lines().filter(|l| l.starts_with(['✓', '⚠', '✗'])).count();
    assert!(ok && printed == 1, "{short}");
    assert!(short.contains("… and 3 more owners (--limit 0 lists them all)"), "{short}");
    assert!(short.contains("2 owner(s) reach nobody or the wrong person"), "{short}");
    assert!(!run(&["owners", "--check", "--limit", "1"], "").0, "--check judges every owner");
    let (ok, _) = run(&["owners", "--check"], "");
    assert!(!ok);

    // Gone's interface and resource move to Olaf (by email), the unknown owner to the team.
    let (ok, out) = run(&["owners", "reassign", "--from", &gone_name, "--to", &email], "");
    assert!(ok && out.contains("changed 2 owner value(s) in 2 file(s)"), "{out}");
    assert!(run(&["owners", "reassign", "--from", &nobody, "--to", "Lab Systems"], "").0);
    let (ok, out) = run(&["owners", "--check"], "");
    assert!(ok, "{out}");
    assert!(out.contains(&format!("✓ {email} (2): user {olaf}")), "{out}");
    assert!(out.contains("1 owner(s) reach their person but should be written as their email"), "{out}");

    // Olaf is renamed (an admin's edit, as the API makes it): his old display name still reaches
    // him, with the fix; a warning, so --check passes.
    let renamed = format!("Olaf N {nanos}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let store = rt.block_on(ductus_store::Store::connect(&db, 1)).unwrap();
    let account = rt.block_on(store.user_by_name(&olaf)).unwrap().unwrap();
    let audit = ductus_store::Audit::new(ductus_store::By::cli("test"), "test");
    let change = ductus_store::UserChange { display_name: Some(renamed.clone()), ..Default::default() };
    rt.block_on(store.update_user(account.id, &change, &audit)).unwrap();
    let (ok, out) = run(&["owners", "--check"], "");
    assert!(ok, "renamed is a warning: {out}");
    let today = chrono::Utc::now().format("%Y-%m-%d");
    assert!(
        out.contains(&format!(
            "⚠ {olaf_name} (1): user {olaf} ({renamed}, {email}), by a name they had before\n  renamed: {olaf}'s display name until {today} (now {renamed}): write their email: {email}\n  fix: ductus owners reassign --from '{olaf_name}' --to {email}"
        )),
        "{out}"
    );

    // Someone else is given the old name now: it's theirs (one rule), flagged as reused.
    let other = people.name("test-user-other");
    let (ok, out) = run(
        &["user", "create", &other, "--display-name", &olaf_name, "--email", "other@example.org", "--password-stdin"],
        password,
    );
    assert!(ok, "{out}");
    let (ok, out) = run(&["owners", "--check"], "");
    assert!(ok, "reused is a warning: {out}");
    assert!(
        out.contains(&format!(
            "⚠ {olaf_name} (1): user {other} ({olaf_name}, other@example.org) (the name was {olaf}'s before)\n  reused: {other} has it now; it was {olaf}'s display name until {today}: alerts reach {other}; write the email of the one meant (other@example.org now, {email} before)\n  fix: ductus owners reassign --from '{olaf_name}' --to other@example.org"
        )),
        "{out}"
    );
}

#[test]
fn doctor_checks_what_the_project_uses_and_saves_a_report() {
    let receiver = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let up = receiver.local_addr().unwrap().port();
    let down = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let adt = format!(
        "name: adt\nsource: {{ mllp: {{ host: 127.0.0.1, port: {down} }} }}\ndestinations:\n  lab: {{ mllp: {{ host: 127.0.0.1, port: {up} }} }}\n  files: {{ file: {{ dir: out }} }}\n"
    );
    let lookup = format!(
        "name: lookup\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\nscript: t.ts\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {up} }} }} }}\n",
        down + 1
    );
    let dir = project(&[
        ("interfaces/adt/interface.yaml", &adt),
        ("interfaces/lookup/interface.yaml", &lookup),
        (
            "interfaces/lookup/t.ts",
            "import { api } from \"@ductus/sdk\";\nexport async function transform(m: string) { await api(\"empi\").get(\"/x\"); return m; }\n",
        ),
        (
            "resources.yaml",
            &format!(
                "apis:\n  empi: {{ url: 'http://127.0.0.1:{down}/api' }}\n  spare: {{ url: 'http://127.0.0.1:{down}/spare' }}\n"
            ),
        ),
    ]);
    // The engine's database on a closed port: that check fails, so doctor exits 1.
    let db = format!("--database-url=postgres://u:p@127.0.0.1:{down}/d");
    let (ok, out) = ductus(dir.path(), &["doctor", &db, "--timeout", "2s", "--report", "r.json"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(&format!("✓ MLLP destination  127.0.0.1:{up} MLLP\n    used by  adt → lab, lookup → receiver\n")),
        "one check for both: {out}"
    );
    assert!(out.contains("✗ api empi") && out.contains("used by  lookup (code)"), "{out}");
    assert!(out.contains("used by  nothing yet (defined in resources.yaml)"), "{out}");
    assert!(out.contains("doesn't exist yet; the engine creates it"), "{out}");
    assert!(out.contains(&format!("✓ listening port  127.0.0.1:{down} MLLP")), "{out}");
    assert!(out.contains("Ask its owner whether it's up on"), "refused explained: {out}");
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("r.json")).unwrap()).unwrap();
    let checks = report["checks"].as_array().unwrap();
    assert_eq!((checks.len(), checks[0]["what"].as_str()), (7, Some("engine database")), "{report:#}");
    assert_eq!(checks[0]["outcome"], "fail");

    // Only one interface's connections (and the engine's database).
    let (_, out) = ductus(dir.path(), &["doctor", &db, "--interface", "adt"]);
    assert!(out.contains("checked 4 connection(s)") && !out.contains("empi"), "{out}");
    let (ok, out) = ductus(dir.path(), &["doctor", &db, "--interface", "nope"]);
    assert!(!ok && out.contains("no interface named nope"), "{out}");
}

/// A free local port (bound, then released).
/// A port for a test's listener, free when asked: from 20000-32767, below where Linux (32768 up)
/// and Windows (49152 up) pick the local ports of outgoing connections. A port from `bind(0)` is
/// one of those, and with the tests' many database connections one was taken before the engine
/// could listen on it (Windows CI: "port 51567 is in use", a_paused_destination_waits_until_resumed).
/// Each call takes the next port in this run, so tests running at once never get the same one.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = std::process::id() % 12768;
    loop {
        let port = 20000 + ((start + NEXT.fetch_add(1, Ordering::Relaxed)) % 12768) as u16;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Ends the engine if the test fails half-way.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The tokens a test makes with `ductus token create`, revoked when the test ends, also when it
/// fails half-way: revoked only at its end, a failing test left them on the shared database, where
/// they piled up (`rel-*`, `api-test-*`… by 2026-11-17) and the Tokens page lists every one.
/// Made before the tokens, so a test that fails while making them still revokes those it made.
struct Tokens(Vec<String>);

impl Tokens {
    fn new<S: Into<String>>(names: impl IntoIterator<Item = S>) -> Self {
        Tokens(names.into_iter().map(Into::into).collect())
    }
}

impl Drop for Tokens {
    fn drop(&mut self) {
        for name in &self.0 {
            let mut revoke = Command::new(env!("CARGO_BIN_EXE_ductus"));
            revoke.args(["token", "revoke", name]);
            if let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") {
                revoke.env("DUCTUS_DATABASE_URL", db);
            }
            let _ = revoke.output();
        }
    }
}

/// The releases of a test's project (its temporary folder's name), forgotten when the test ends,
/// also when it fails half-way: left behind, they're "deployed to prod" on the shared database and
/// a later demo's engine finds them (demo-release's "nothing deployed yet" failed so, twice).
/// Every test that deploys takes one right after making its project, before its engines (so it
/// drops after them), in place of forgetting its releases at its end, which a failure never reaches.
struct Releases(String);

impl Releases {
    fn of(dir: &Path) -> Self {
        Releases(dir.file_name().unwrap().to_string_lossy().into_owned())
    }
}

impl Drop for Releases {
    fn drop(&mut self) {
        let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        let project = self.0.clone();
        // Its own runtime on its own thread: the test's may be gone, or this one may be inside it.
        let done = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
            runtime.block_on(async {
                let store = ductus_store::Store::connect(&db, 1).await.ok()?;
                ductus_store::testing::forget_project_releases(&store, &project).await.ok()
            })
        })
        .join();
        if !matches!(done, Ok(Some(()))) {
            eprintln!("couldn't forget the releases of {}", self.0);
        }
    }
}

/// Wait up to 2.5 s for `check` to hold.
async fn eventually(check: impl AsyncFnMut() -> bool) -> bool {
    within(2.5, check).await
}

/// Wait up to `seconds` for `check` to hold (for what waits on polls, retries or a deploy).
async fn within(seconds: f64, mut check: impl AsyncFnMut() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
    loop {
        if check().await {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The engine with its REST API: tokens and roles, status and queues, the message browser, the
/// OpenAPI document, and drain mode end to end (the MLLP listener closes, what's stored is
/// delivered once the receiver is back, then the engine stops).
/// An interface whose ordering key reads empty in most messages says so in its health (`keyless`,
/// with the path) and in `/metrics`; one beside it whose path is right stays ok.
#[tokio::test(flavor = "multi_thread")]
async fn an_ordering_key_that_reads_empty_makes_the_interface_keyless() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (wrong_port, right_port, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (wrong, right) = (format!("keyless-{nanos}"), format!("keyed-{nanos}"));
    let config = |name: &str, port: u16, key: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nordering: {{ key: {key} }}\ndedupe: {{ keys: [MSH-10] }}\nmonitor: {{ empty_keys: {{ last: 20 }} }}\ndestinations: {{ out: {{ file: {{ dir: out-{name} }} }} }}\n"
        )
    };
    let dir = project(&[
        (format!("interfaces/{wrong}/interface.yaml").as_str(), config(&wrong, wrong_port, "PID-2").as_str()),
        (format!("interfaces/{right}/interface.yaml").as_str(), config(&right, right_port, "PID-3.1").as_str()),
    ]);
    let token_name = format!("{wrong}-viewer");
    let _tokens = Tokens::new([token_name.clone()]);
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["token", "create", &token_name, "--role", "viewer"])
        .env("DUCTUS_DATABASE_URL", &db)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let viewer = String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string();
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let up =
        eventually(async || http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()));
    assert!(up.await, "the API never came up");
    // Ready (1.2.6) once started, with no token: a readiness probe's answer.
    let ready = async || http.get(format!("{base}/ready")).send().await.is_ok_and(|r| r.status() == 200);
    assert!(eventually(ready).await, "never ready");
    let said: serde_json::Value = http.get(format!("{base}/ready")).send().await.unwrap().json().await.unwrap();
    assert_eq!(said, serde_json::json!({ "ready": true }));

    // 20 messages each (`last: 20`). The MRN is in PID-3, so `PID-2` reads empty.
    for (port, name) in [(wrong_port, &wrong), (right_port, &right)] {
        let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
        for n in 1..=20 {
            let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A08|{name}-{n}|P|2.5\rPID|1||MRN{n}^^^MRN\r");
            let ack = sender.send(msg.as_bytes()).await.unwrap();
            assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"));
        }
    }
    let health = async |name: &str| -> serde_json::Value {
        let interfaces: serde_json::Value =
            http.get(format!("{base}/interfaces")).bearer_auth(&viewer).send().await.unwrap().json().await.unwrap();
        interfaces["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name).unwrap()["health"].clone()
    };
    let keyless = health(&wrong).await;
    assert_eq!(keyless["state"], "keyless", "{keyless}");
    assert_eq!(
        keyless["summary"],
        "keyless: ordering key `PID-2` empty in 100% of the last 20 messages, so they wait in one lane: is the path right for the sender's messages?"
    );
    let keyed = health(&right).await;
    assert_eq!(keyed["state"], "ok", "{keyed}");

    let metrics = http.get(format!("{base}/metrics")).bearer_auth(&viewer).send().await.unwrap().text().await.unwrap();
    for line in [
        format!("ductus_empty_keys_total{{interface=\"{wrong}\",key=\"ordering\"}} 20\n"),
        format!("ductus_empty_keys_total{{interface=\"{wrong}\",key=\"dedupe\"}} 0\n"),
        format!("ductus_empty_keys_total{{interface=\"{right}\",key=\"ordering\"}} 0\n"),
        format!("ductus_interface_state{{interface=\"{wrong}\"}} 4\n"),
        format!("ductus_interface_state{{interface=\"{right}\"}} 0\n"),
    ] {
        assert!(metrics.contains(&line), "{line} in {metrics}");
    }
}

/// A push as the collector got it: its headers (names lowercased) and its body, gunzipped.
type Push = (Vec<(String, String)>, Vec<u8>);

/// An OTLP collector for the tests: answers every POST with `status` (changeable while it
/// runs) and hands over each request's headers and body, gunzipped. HTTP/1.1 only, as reqwest
/// speaks it over plain `http://`.
struct Collector {
    port: u16,
    pushes: tokio::sync::mpsc::UnboundedReceiver<Push>,
    status: std::sync::Arc<std::sync::atomic::AtomicU16>,
}

impl Collector {
    async fn start() -> Self {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, pushes) = tokio::sync::mpsc::unbounded_channel();
        let status = std::sync::Arc::new(std::sync::atomic::AtomicU16::new(200));
        let answer = status.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tx, answer) = (tx.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut socket = tokio::io::BufReader::new(socket);
                    loop {
                        let mut headers = Vec::new();
                        let mut line = String::new();
                        if socket.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        // "POST /v1/traces HTTP/1.1": which kind of push it is.
                        headers.push((":path".to_string(), line.split(' ').nth(1).unwrap_or_default().to_string()));
                        loop {
                            line.clear();
                            socket.read_line(&mut line).await.unwrap();
                            let Some((name, value)) = line.trim_end().split_once(": ") else { break };
                            headers.push((name.to_ascii_lowercase(), value.to_string()));
                        }
                        let length: usize =
                            headers.iter().find(|(n, _)| n == "content-length").map_or(0, |(_, v)| v.parse().unwrap());
                        let mut body = vec![0; length];
                        socket.read_exact(&mut body).await.unwrap();
                        if headers.iter().any(|(n, v)| n == "content-encoding" && v == "gzip") {
                            let mut plain = Vec::new();
                            std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&body[..]), &mut plain)
                                .unwrap();
                            body = plain;
                        }
                        let _ = tx.send((headers, body));
                        let code = answer.load(std::sync::atomic::Ordering::Relaxed);
                        let reply = format!("HTTP/1.1 {code} X\r\ncontent-length: 0\r\n\r\n");
                        socket.get_mut().write_all(reply.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        Self { port, pushes, status }
    }

    /// The next push, decoded (a minute at most).
    async fn next(&mut self) -> (Vec<(String, String)>, ductus_runtime::otlp::proto::ExportMetricsServiceRequest) {
        use prost::Message;
        let (headers, body) = tokio::time::timeout(std::time::Duration::from_secs(60), self.pushes.recv())
            .await
            .expect("no push within a minute")
            .unwrap();
        (headers, ductus_runtime::otlp::proto::ExportMetricsServiceRequest::decode(&body[..]).unwrap())
    }
}

/// `telemetry.otlp` (0.8.3.3): the engine pushes every family `/metrics` serves, with its labels
/// as attributes and the engine as the resource, its headers sent; a collector that refuses is
/// counted (`ductus_otlp_push_failures_total`) and warned about once, and the push after it works.
#[tokio::test(flavor = "multi_thread")]
async fn otlp_pushes_what_metrics_serves() {
    use ductus_runtime::otlp::proto;
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let mut collector = Collector::start().await;
    let (port, api) = (free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("otlp-{nanos}");
    let dir = project(&[
        (
            format!("interfaces/{name}/interface.yaml").as_str(),
            format!(
                "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n"
            )
            .as_str(),
        ),
        (
            "ductus.yaml",
            format!(
                "telemetry:\n  otlp: {{ endpoint: 'http://127.0.0.1:{}', interval: 1s, headers: {{ x-key: k123 }} }}\n",
                collector.port
            )
            .as_str(),
        ),
    ]);
    let token_name = format!("{name}-viewer");
    let _tokens = Tokens::new([token_name.clone()]);
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["token", "create", &token_name, "--role", "viewer"])
        .env("DUCTUS_DATABASE_URL", &db)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let viewer = String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string();
    let log = dir.path().join("run.log");
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let up =
        within(60.0, async || http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()));
    assert!(up.await, "the API never came up");
    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
    for n in 1..=3 {
        let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A08|{name}-{n}|P|2.5\rPID|1||MRN{n}^^^MRN\r");
        assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));
    }

    // A push that has the three messages (each second's carries the totals).
    let int = |p: &proto::NumberDataPoint| p.as_int;
    let attribute = |attributes: &[proto::KeyValue], key: &str| {
        attributes.iter().find(|a| a.key == key).and_then(|a| a.value.clone()).and_then(|v| v.string_value)
    };
    let received = |request: &proto::ExportMetricsServiceRequest| {
        let metrics = &request.resource_metrics[0].scope_metrics[0].metrics;
        let m = metrics.iter().find(|m| m.name == "ductus_messages_received_total")?;
        m.sum
            .as_ref()?
            .data_points
            .iter()
            .find(|p| attribute(&p.attributes, "interface").as_deref() == Some(&name))
            .and_then(int)
    };
    // The destination's latency for the interface: a histogram point, once a message was sent.
    let latency_of = |request: &proto::ExportMetricsServiceRequest| {
        let metrics = &request.resource_metrics[0].scope_metrics[0].metrics;
        let m = metrics.iter().find(|m| m.name == "ductus_delivery_latency_seconds")?;
        m.histogram
            .as_ref()?
            .data_points
            .iter()
            .find(|p| attribute(&p.attributes, "interface").as_deref() == Some(&name))
            .cloned()
    };
    // Received is counted at the ACK, latency at the send a moment later: a push between the two
    // (seen on CI's Windows runner) has 3 received and fewer sent, so wait for one with both.
    let (headers, request) = loop {
        let (headers, request) = collector.next().await;
        if received(&request) == Some(3) && latency_of(&request).is_some_and(|p| p.count == 3) {
            break (headers, request);
        }
    };
    let header = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(
        (header("content-type"), header("content-encoding"), header("x-key")),
        (Some("application/x-protobuf"), Some("gzip"), Some("k123"))
    );
    let resource = &request.resource_metrics[0].resource.as_ref().unwrap().attributes;
    assert_eq!(attribute(resource, "service.name").as_deref(), Some("ductus"));
    assert_eq!(attribute(resource, "deployment.environment.name").as_deref(), Some("dev"));
    let metrics = &request.resource_metrics[0].scope_metrics[0].metrics;
    let sum = metrics.iter().find(|m| m.name == "ductus_messages_received_total").unwrap().sum.clone().unwrap();
    assert!(sum.is_monotonic && sum.aggregation_temporality == 2, "a cumulative counter");
    let point = latency_of(&request).expect("the destination's latency");
    assert_eq!((point.count, point.bucket_counts.iter().sum::<u64>(), point.explicit_bounds.len()), (3, 3, 17));
    assert_eq!(attribute(&point.attributes, "destination").as_deref(), Some("out"));

    // The same families as `/metrics` (those with a sample there: an empty family isn't pushed).
    // A family can appear meanwhile (the retention run's, beside the start), never go: the
    // scrape is between two pushes.
    let names = |request: &proto::ExportMetricsServiceRequest| -> std::collections::BTreeSet<String> {
        request.resource_metrics[0].scope_metrics[0].metrics.iter().map(|m| m.name.clone()).collect()
    };
    let before = names(&request);
    let text = http.get(format!("{base}/metrics")).bearer_auth(&viewer).send().await.unwrap().text().await.unwrap();
    let served: std::collections::BTreeSet<String> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split(['{', ' ']).next())
        .map(|n| n.trim_end_matches("_bucket").trim_end_matches("_sum").trim_end_matches("_count").to_string())
        .collect();
    // The second push received after this was read after the scrape (pushes take turns).
    while collector.pushes.try_recv().is_ok() {}
    collector.next().await;
    let after = names(&collector.next().await.1);
    assert!(before.is_subset(&served) && served.is_subset(&after), "{before:?}\n{served:?}\n{after:?}");
    assert!(served.len() > 20, "{served:?}");
    assert!(text.contains("ductus_otlp_push_failures_total 0\n"), "{text}");

    // A collector that refuses: counted and warned about once, then the pushes work again.
    collector.status.store(503, std::sync::atomic::Ordering::Relaxed);
    collector.next().await;
    collector.next().await;
    let failures = async || {
        let text = http.get(format!("{base}/metrics")).bearer_auth(&viewer).send().await.unwrap().text().await.unwrap();
        text.lines()
            .find_map(|l| l.strip_prefix("ductus_otlp_push_failures_total "))
            .map_or(0, |n| n.parse::<u64>().unwrap())
    };
    assert!(within(10.0, async || failures().await >= 2).await, "two refused pushes counted");
    collector.status.store(200, std::sync::atomic::Ordering::Relaxed);
    assert!(wait_for_log(&log, "OTLP pushes work again", 30), "{}", std::fs::read_to_string(&log).unwrap());
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.matches("OTLP push failed").count(), 1, "warned once: {text}");
    assert!(text.contains("the collector answered 503"), "{text}");
    assert!(text.contains("first OTLP push sent"), "{text}");
}

/// `telemetry.otlp.traces` (0.9.7): a message's receipt, its deliveries and their steps arrive as
/// one trace; what it's routed to links back to it; a failure says what failed, never the patient.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_s_journey_is_a_trace() {
    use ductus_runtime::otlp::proto;
    use prost::Message;
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let mut collector = Collector::start().await;
    let port = free_port();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (first, second) = (format!("trace-{nanos}"), format!("trace-b-{nanos}"));
    let dir = project(&[
        (
            format!("interfaces/{first}/interface.yaml").as_str(),
            format!(
                "name: {first}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations: {{ out: {{ file: {{ dir: out }} }}, next: {{ interface: {second} }} }}\n"
            )
            .as_str(),
        ),
        (
            format!("interfaces/{second}/interface.yaml").as_str(),
            format!(
                "name: {second}\nsource: internal\ndestinations: {{ lab: {{ file: {{ dir: out }}, script: transform.ts }} }}\n"
            )
            .as_str(),
        ),
        (
            format!("interfaces/{second}/transform.ts").as_str(),
            "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(msg: Message): Message {\n  throw new Error(`no lab for ${msg.get(\"PID-5.1\")}`);\n}\n",
        ),
        (
            "ductus.yaml",
            format!(
                "telemetry:\n  otlp: {{ endpoint: 'http://127.0.0.1:{}', interval: 1h, traces: {{ sample: 1 }} }}\n",
                collector.port
            )
            .as_str(),
        ),
    ]);
    let log = dir.path().join("run.log");
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args([
                "run",
                "--root",
                &dir.path().to_string_lossy(),
                "--threads",
                "1",
                "--api-listen",
                &format!("127.0.0.1:{}", free_port()),
            ])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "pushed with OTLP", 60), "{}", std::fs::read_to_string(&log).unwrap());
    // Traced from the moment the database's number is read, just after that line.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
    let msg = "MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A08|1|P|2.5\rPID|1||77^^^MRN||ZZTRACEY^ANN\r";
    assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));

    let mut spans: Vec<proto::Span> = Vec::new();
    let find = |spans: &[proto::Span], name: &str| spans.iter().find(|s| s.name == name).cloned();
    let last = format!("{second} → lab");
    while find(&spans, &last).is_none() {
        let next = tokio::time::timeout(std::time::Duration::from_secs(60), collector.pushes.recv());
        let (headers, body) = next.await.expect("no traces within a minute").unwrap();
        assert!(headers.contains(&(":path".into(), "/v1/traces".into())), "{headers:?}");
        assert!(!String::from_utf8_lossy(&body).contains("ZZTRACEY"), "a span quotes the patient");
        let request = proto::ExportTraceServiceRequest::decode(&body[..]).unwrap();
        assert!(request.resource_spans[0].resource.is_some());
        spans.extend(request.resource_spans[0].scope_spans[0].spans.clone());
    }
    let receipt = find(&spans, &format!("{first} receive")).unwrap();
    let file = find(&spans, &format!("{first} → out")).unwrap();
    let send = spans.iter().find(|s| s.name == "send" && s.parent_span_id == file.span_id).unwrap();
    assert!(receipt.parent_span_id.is_empty() && file.parent_span_id == receipt.span_id);
    assert!(receipt.trace_id == file.trace_id && send.trace_id == file.trace_id);
    assert!(
        file.start_time_unix_nano <= send.start_time_unix_nano + 50_000_000
            && file.end_time_unix_nano >= send.end_time_unix_nano
    );
    // The route: a trace of its own, linked to where it came from.
    let routed = find(&spans, &format!("{second} receive")).unwrap();
    assert_eq!((&routed.links[0].trace_id, &routed.links[0].span_id), (&receipt.trace_id, &receipt.span_id));
    let quarantined = find(&spans, &last).unwrap();
    assert_eq!(quarantined.trace_id, routed.trace_id);
    let why = quarantined.status.unwrap();
    assert!(why.code == proto::STATUS_ERROR && why.message.contains("transform.ts:4"), "{}", why.message);
}

/// A key function (0.7.7.3) keys each message at intake; one that throws, or loops, gets its
/// message stored quarantined with why, the sender ACKed, and intake goes on keying the next.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_function_keys_messages_and_quarantines_what_it_can_t_key() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (port, api) = (free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("keyfn-{nanos}");
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nordering: {{ key: [MSH-4, {{ script: key.ts }}] }}\ndestinations: {{ out: {{ file: {{ dir: out-{name} }} }} }}\n"
    );
    const KEY: &str = r#"import { type Message } from "@ductus/sdk";

/** The MRN, upper-cased: senders differ in case. */
export function key(msg: Message): string {
  const mrn = msg.get("PID-3[.5=MR].1");
  if (mrn === "") throw new Error("no MRN");
  if (mrn === "loop") while (true) {}
  return mrn.toUpperCase();
}
"#;
    let dir = project(&[
        (format!("interfaces/{name}/interface.yaml").as_str(), config.as_str()),
        (format!("interfaces/{name}/key.ts").as_str(), KEY),
    ]);
    let token_name = format!("{name}-viewer");
    let _tokens = Tokens::new([token_name.clone()]);
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["token", "create", &token_name, "--role", "viewer", "--permission", "payloads"]) // keys need it (0.9.4)
        .env("DUCTUS_DATABASE_URL", &db)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let viewer = String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string();
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let up =
        eventually(async || http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()));
    assert!(up.await, "the API never came up");

    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
    for (control, pid3) in [("K1", "abc^^^^MR"), ("K2", "123^^^^SS"), ("K3", "loop^^^^MR"), ("K4", "def^^^^MR")] {
        let msg = format!("MSH|^~\\&|EPIC|H1|LAB|H|20260101||ADT^A08|{control}|P|2.5\rPID|1||{pid3}\r");
        let ack = sender.send(msg.as_bytes()).await.unwrap();
        assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "{control}: every message is ACKed");
    }
    let page: serde_json::Value = http
        .get(format!("{base}/interfaces/{name}/messages"))
        .bearer_auth(&viewer)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let message = |control: &str| {
        page["messages"].as_array().unwrap().iter().find(|m| m["control_id"] == control).cloned().unwrap()
    };
    assert_eq!(message("K1")["ordering_key"], "H1/ABC", "the function's key, after MSH-4");
    assert_eq!(message("K4")["ordering_key"], "H1/DEF", "intake goes on after a runaway");
    let thrown = message("K2");
    assert_eq!((&thrown["status"], &thrown["ordering_key"]), (&"quarantined".into(), &serde_json::Value::Null));
    assert_eq!(
        thrown["last_error"],
        format!(
            "ordering key {{ script: key.ts }} failed: Error: no MRN (interfaces/{name}/key.ts:6:25)\n    at key (interfaces/{name}/key.ts:6:25)"
        )
    );
    let looped = message("K3");
    assert_eq!(looped["status"], "quarantined");
    assert_eq!(
        looped["last_error"],
        "ordering key { script: key.ts } failed: stopped: the script ran longer than its 50ms timeout without pausing (endless loop?)"
    );
}

/// `GET /interfaces` is a page: worst first (or by name), searched and filtered by the engine,
/// with counts over every interface; `ductus status` reads every page.
#[tokio::test(flavor = "multi_thread")]
async fn interfaces_are_paged_searched_and_counted_by_the_engine() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (receiver, api) = (free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let prefix = format!("page-{nanos}");
    let names: Vec<String> = ["a", "b", "c", "d", "e"].iter().map(|x| format!("{prefix}-{x}")).collect();
    let ports: Vec<u16> = names.iter().map(|_| free_port()).collect();
    let yaml = |n: usize, more: &str| {
        format!(
            "name: {}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\n{more}destinations:\n  out: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 300ms }} }}\n",
            names[n], ports[n]
        )
    };
    let files = [
        yaml(0, "custom: { tier: gold }\n"),
        yaml(1, "custom: { tier: gold }\n"),
        // The receiver is down and `behind: 1`: this one needs attention once two messages wait.
        yaml(2, "monitor: { behind: 1 }\n"),
        yaml(3, "about: { description: Pharmacy orders }\n"),
        yaml(4, ""),
    ];
    let paths: Vec<String> = names.iter().map(|n| format!("interfaces/{n}/interface.yaml")).collect();
    let mut entries: Vec<(&str, &str)> =
        paths.iter().map(String::as_str).zip(files.iter().map(String::as_str)).collect();
    let schema = "fields:\n  tier: { type: enum, values: [gold, silver], applies_to: [interface] }\n";
    entries.push(("docs-schema.yaml", schema));
    let dir = project(&entries);
    let _tokens = Tokens::new([format!("{prefix}-viewer")]);
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["token", "create", &format!("{prefix}-viewer"), "--role", "viewer"])
        .env("DUCTUS_DATABASE_URL", &db)
        .output()
        .unwrap();
    let viewer = String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string();
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let api_url = format!("http://127.0.0.1:{api}");
    let http = reqwest::Client::new();
    let get = async |query: &str| {
        let r = http.get(format!("{api_url}/api/v1/interfaces?{query}")).bearer_auth(&viewer).send().await.unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap())
    };
    let listed = async |query: &str| -> Vec<String> {
        let (status, page) = get(query).await;
        assert_eq!(status, 200, "{query}: {page}");
        page["interfaces"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect()
    };
    let up = within(15.0, async || {
        http.get(format!("{api_url}/api/v1/health")).send().await.is_ok_and(|r| r.status().is_success())
    });
    assert!(up.await, "the API never came up");
    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{}", ports[2]), std::time::Duration::from_secs(5));
    for n in 1..=2 {
        let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|P{n}|P|2.5\rPID|1||MRN{n}\r");
        assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));
    }
    let behind = within(10.0, async || get("limit=0").await.1["totals"]["attention"] == 1);
    assert!(behind.await, "the third one falls behind");

    // Counts over all of them, whatever the page holds; a token owns nothing (`mine` is none).
    let (_, counts) = get("limit=0").await;
    assert_eq!(counts["interfaces"], serde_json::json!([]), "{counts}");
    assert_eq!((&counts["matched"], &counts["next_before"]), (&5.into(), &serde_json::Value::Null), "{counts}");
    let totals = &counts["totals"];
    assert_eq!((&totals["interfaces"], &totals["stopped"], &totals["waiting"]), (&5.into(), &0.into(), &2.into()));
    assert_eq!((&totals["quarantined"], &totals["mine"]), (&0.into(), &serde_json::Value::Null), "{totals}");

    // Worst first, then by name; by name, page after page, until the last says there's no more.
    let n = |picked: &[usize]| -> Vec<String> { picked.iter().map(|&i| names[i].clone()).collect() };
    assert_eq!(listed("").await, n(&[2, 0, 1, 3, 4]));
    let (_, first) = get("sort=name&limit=2").await;
    let cursor = first["next_before"].as_str().unwrap().to_string();
    let (_, second) = get(&format!("sort=name&limit=2&before={cursor}")).await;
    let (_, last) = get(&format!("sort=name&limit=2&before={}", second["next_before"].as_str().unwrap())).await;
    let names_of = |p: &serde_json::Value| -> Vec<String> {
        p["interfaces"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!([names_of(&first), names_of(&second), names_of(&last)].concat(), names);
    assert!(last["next_before"].is_null() && last["matched"] == 5, "{last}");

    // Search and filters, done here (`matched` counts them).
    assert_eq!(listed("q=PHARMACY").await, n(&[3]), "the description, ignoring case");
    assert_eq!(listed(&format!("q={prefix}-e")).await, n(&[4]));
    assert_eq!(listed(&format!("q=mllp {}", ports[1])).await, n(&[1]), "every word, in the source");
    assert_eq!(listed("attention=true").await, n(&[2]));
    assert!(listed("quarantined=true").await.is_empty());
    assert_eq!(listed("field=tier&value=gold").await, n(&[0, 1]));
    assert_eq!(listed("field=tier&value=__no_value__&sort=name").await, n(&[2, 3, 4]));
    assert_eq!(get("q=gold&field=tier&value=gold").await.1["matched"], 0, "filters add up");
    for (query, says) in [
        ("sort=size", "`sort` is `worst` or `name`"),
        ("field=tier", "`field` and `value` go together"),
        ("field=nope&value=x", "no documentation field `nope` applies to interfaces"),
    ] {
        let (status, body) = get(query).await;
        assert_eq!(status, 400, "{query}");
        assert!(body["error"].as_str().unwrap().contains(says), "{query}: {body}");
    }

    // `ductus status` lists every interface (its health part comes from the API, by name).
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .arg("status")
        .env("DUCTUS_DATABASE_URL", &db)
        .env("DUCTUS_API_URL", &api_url)
        .env("DUCTUS_API_TOKEN", &viewer)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let health = text.split("\nhealth:\n").nth(1).unwrap_or_else(|| panic!("{text}"));
    let shown: Vec<&str> =
        health.lines().filter(|l| l.starts_with(&prefix)).map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(shown, names, "{health}");
}

/// The people lists (tokens, accounts, owners to pick) and the reports (owners, docs, impact,
/// ports, retention, hotspots, certificates, alerts, runs) are pages too: searched by the engine,
/// with counts over all of them.
#[tokio::test(flavor = "multi_thread")]
async fn people_and_reports_are_paged_and_searched_by_the_engine() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (receiver, api) = (free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let prefix = format!("lists-{nanos}");
    let names: Vec<String> = ["a", "b", "c"].iter().map(|x| format!("{prefix}-{x}")).collect();
    let ports: Vec<u16> = names.iter().map(|_| free_port()).collect();
    let yaml = |n: usize, more: &str| {
        format!(
            "name: {}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\n{more}destinations:\n  out: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 300ms }} }}\n",
            names[n], ports[n]
        )
    };
    let files = [
        yaml(
            0,
            "about: { owner: Team A, from: { application: Epic, vendor: Epic Systems } }\ncustom: { tier: gold }\nscript: transform.ts\n",
        ),
        yaml(1, "about: { owner: Team B, from: { application: Epic, vendor: Epic Systems } }\nscript: transform.ts\n"),
        yaml(2, "about: { owner: Team B }\ncustom: { tier: silver }\n"),
    ];
    let paths: Vec<String> = names.iter().map(|n| format!("interfaces/{n}/interface.yaml")).collect();
    let mut entries: Vec<(&str, &str)> =
        paths.iter().map(String::as_str).zip(files.iter().map(String::as_str)).collect();
    let schema = "fields:\n  tier: { type: text, required: true, applies_to: [interface] }\n";
    entries.push(("docs-schema.yaml", schema));
    // A shared API two of them use through a shared file, and one nothing uses.
    let resources = "apis:\n  empi: { url: 'http://127.0.0.1:9/', application: Patient index, vendor: Index Vendor }\n  spare: { url: 'http://127.0.0.1:9/' }\n";
    entries.push(("resources.yaml", resources));
    entries.push((
        "lib/index.ts",
        "import { api } from \"@ductus/sdk\";\nexport const find = async (id: string) => (await api(\"empi\").get(`/${id}`)).text();\n",
    ));
    let code = "import type { Message } from \"@ductus/sdk\";\nimport { find } from \"../../lib/index.ts\";\nexport const transform = (msg: Message) => msg;\nexport const lookup = find;\n";
    let scripts: Vec<String> = names[..2].iter().map(|n| format!("interfaces/{n}/transform.ts")).collect();
    entries.extend(scripts.iter().map(|s| (s.as_str(), code)));
    let dir = project(&entries);
    let token_names: Vec<String> = ["admin", "t1", "t2", "t3"].iter().map(|t| format!("{prefix}-{t}")).collect();
    let _tokens = Tokens::new(token_names.clone());
    let make = |name: &str, role: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["token", "create", name, "--role", role])
            .env("DUCTUS_DATABASE_URL", &db)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string()
    };
    let admin = make(&token_names[0], "admin");
    let viewers: Vec<String> = token_names[1..].iter().map(|t| make(t, "viewer")).collect();
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let api_url = format!("http://127.0.0.1:{api}");
    let http = reqwest::Client::new();
    let get = async |path: &str| {
        let r = http.get(format!("{api_url}/api/v1{path}")).bearer_auth(&admin).send().await.unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap())
    };
    let json = async |path: &str| {
        let (status, body) = get(path).await;
        assert_eq!(status, 200, "{path}: {body}");
        body
    };
    let up = within(15.0, async || {
        http.get(format!("{api_url}/api/v1/health")).send().await.is_ok_and(|r| r.status().is_success())
    });
    assert!(up.await, "the API never came up");
    let strings = |v: &serde_json::Value, field: &str| -> Vec<String> {
        v.as_array().unwrap().iter().map(|i| i[field].as_str().unwrap().to_string()).collect()
    };

    // Tokens: by name, a page at a time, searched; the counts over all of them.
    let first = json(&format!("/tokens?q={prefix}-t&limit=2")).await;
    assert_eq!(strings(&first["tokens"], "name"), token_names[1..3], "{first}");
    assert_eq!(first["matched"], 3, "{first}");
    assert!(first["total"].as_u64().unwrap() >= 4, "every live token: {first}");
    let cursor = first["next_before"].as_str().unwrap();
    let last = json(&format!("/tokens?q={prefix}-t&limit=2&before={cursor}")).await;
    assert_eq!(
        (strings(&last["tokens"], "name"), &last["next_before"]),
        (token_names[3..].to_vec(), &serde_json::Value::Null)
    );
    let refused = http.get(format!("{api_url}/api/v1/tokens?before=not%20a%20cursor")).bearer_auth(&admin);
    let refused = refused.send().await.unwrap();
    assert_eq!(refused.status(), 400);
    assert!(refused.text().await.unwrap().contains("a `next_before` this list gave"));
    assert_eq!(json(&format!("/tokens?q={prefix}-t viewer&limit=0")).await["matched"], 3, "every word: name and role");
    assert_eq!(json(&format!("/tokens?q={prefix}-t admin")).await["matched"], 0);
    // Accounts and the people who can own things: searched the same way (nobody here has these words).
    let (users, people) =
        (json(&format!("/users?q={prefix}")).await, json(&format!("/owners/people?q={prefix}")).await);
    assert_eq!((&users["matched"], &users["users"]), (&0.into(), &serde_json::json!([])), "{users}");
    assert_eq!(people["matched"], 0, "{people}");

    // Owners: by owner, a page at a time; one interface's owners.
    let owners = json(&format!("/owners?q={prefix}&limit=1")).await;
    assert_eq!((&owners["matched"], &owners["groups"][0]["owner"]), (&2.into(), &"Team A".into()), "{owners}");
    let rest = json(&format!("/owners?q={prefix}&before={}", owners["next_before"].as_str().unwrap())).await;
    assert_eq!(rest["groups"][0]["owner"], "Team B", "{rest}");
    assert_eq!(rest["groups"][0]["owns"].as_array().unwrap().len(), 2);
    assert_eq!(json(&format!("/owners?interface={}", names[2])).await["groups"][0]["owner"], "Team B");
    assert_eq!(json("/owners?owner=team b").await["matched"], 1, "exactly so, ignoring case");

    // Documentation: the fields carry their counts and offered values over every entry; entries
    // are paged and filtered (a field only matches where it applies).
    let fields = json(&format!("/docs?q={prefix}&limit=0")).await;
    let tier = &fields["fields"][0];
    assert!(tier["of"].as_u64().unwrap() >= 3 && tier["missing"].as_u64().unwrap() >= 1, "{fields}");
    assert!(tier["offered"].as_array().unwrap().contains(&"gold".into()), "values in use: {fields}");
    assert_eq!(
        (&fields["entries"], &fields["matched"]),
        (&serde_json::json!([]), &6.into()),
        "3 interfaces + 3 destinations"
    );
    let gold = json(&format!("/docs?q={prefix}&field=tier&value=gold")).await;
    assert_eq!(strings(&gold["entries"], "name"), names[..1], "{gold}");
    let none = json(&format!("/docs?q={prefix}&field=tier&value=__no_value__")).await;
    assert_eq!(strings(&none["entries"], "name"), names[1..2], "not the destinations: tier doesn't apply to them");
    assert_eq!(json(&format!("/docs?interface={}&level=destination", names[0])).await["matched"], 1);
    for (query, says) in
        [("level=nope", "`level` is"), ("field=tier", "go together"), ("field=x&value=y", "no documentation field `x`")]
    {
        let (status, body) = get(&format!("/docs?{query}")).await;
        assert!(status == 400 && body["error"].as_str().unwrap().contains(says), "{query}: {body}");
    }

    // Impact: a page of hits, the counts over all of them.
    let hit = json("/impact?vendor=epic systems&limit=1").await;
    assert_eq!(
        (&hit["affected"], &hit["total"], &hit["hits"][0]["interface"]),
        (&2.into(), &2.into(), &names[0].as_str().into()),
        "{hit}"
    );
    assert!(hit["next_before"].is_string(), "{hit}");

    // Assets: every shared thing, with who uses it, what those feed and the counts over all.
    let assets = json("/assets?limit=1").await;
    assert_eq!((&assets["total"], &assets["unused"]), (&3.into(), &1.into()), "{assets}");
    assert_eq!(assets["kinds"], serde_json::json!({ "api": 2, "code": 1 }), "{assets}");
    assert!(assets["next_before"].is_string(), "{assets}");
    let unused = json("/assets?unused=true").await;
    assert_eq!(strings(&unused["assets"], "name"), ["spare"], "{unused}");
    let shared = json("/assets?q=index vendor").await;
    assert_eq!((&shared["matched"], &shared["assets"][0]["interfaces"]), (&1.into(), &2.into()), "{shared}");
    let empi = json("/assets/detail?kind=api&name=empi&limit=1").await;
    assert_eq!((&empi["total"], &empi["unowned"]), (&2.into(), &0.into()), "{empi}");
    assert_eq!(empi["owners"][0]["owner"], "Team A", "{empi}");
    assert_eq!(empi["interfaces"][0]["how"][0], "code (lib/index.ts:2)", "{empi}");
    let file = "/assets/detail?kind=code&name=lib/index.ts";
    let recorded = within(10.0, async || json(file).await["versions"].as_array().unwrap().len() == 1);
    assert!(recorded.await, "one text, once the deployment is recorded: {}", json(file).await);
    // What the file exports, and who uses it; how it's written is code, so not a viewer's.
    let index = json(file).await;
    let find = &index["exports"][0];
    assert_eq!((&index["exports_total"], &find["name"], &find["line"]), (&1.into(), &"find".into(), &2.into()));
    assert_eq!((strings(&index["exports"], "name").len(), &find["interfaces"]), (1, &2.into()), "{index}");
    assert_eq!(find["used_by"], serde_json::json!(names[..2]), "{index}");
    assert_eq!(find["shape"], "async (id: string)", "{index}");
    let named = json(&format!("{file}&q=find")).await;
    assert_eq!(named["matched"], 2, "an export's name finds who imports it: {named}");
    let seen = http.get(format!("{api_url}/api/v1{file}")).bearer_auth(&viewers[0]).send().await.unwrap();
    let seen: serde_json::Value = seen.json().await.unwrap();
    assert_eq!((&seen["exports"][0]["name"], &seen["exports"][0]["shape"]), (&"find".into(), &serde_json::Value::Null));
    let (status, body) = get("/assets/detail?kind=api&name=nope").await;
    assert!(status == 404 && body["error"].as_str().unwrap().contains("no api named `nope`"), "{body}");
    assert_eq!(get("/assets?kind=table").await.0, 400);

    // Find: names and what files say, the first few of each group; one group a page at a time.
    let found = json(&format!("/find?q={prefix}")).await;
    assert_eq!(found["files"], true, "{found}");
    let groups = found["groups"].as_array().unwrap();
    assert_eq!((&groups[0]["group"], &groups[0]["matched"]), (&"interface".into(), &3.into()), "{found}");
    assert!(groups.iter().any(|g| g["group"] == "setting" && g["matched"] == 3), "{found}");
    let code = json("/find?q=empi&group=code").await;
    assert_eq!((&code["matched"], &code["found"][0]["file"]), (&1.into(), &"lib/index.ts".into()), "{code}");
    let first = json(&format!("/find?q={prefix}&group=interface&limit=2")).await;
    assert_eq!((strings(&first["found"], "name"), &first["matched"]), (names[..2].to_vec(), &3.into()), "{first}");
    let next = first["next_before"].as_str().unwrap();
    let rest = json(&format!("/find?q={prefix}&group=interface&limit=2&before={next}")).await;
    assert_eq!((strings(&rest["found"], "name"), rest["next_before"].is_null()), (names[2..].to_vec(), true));
    assert_eq!(json("/find").await["matched"], 0, "no words, nothing found");
    let (status, body) = get("/find?q=x&group=table").await;
    assert!(status == 400 && body["error"].as_str().unwrap().contains("`group` is one of interface"), "{body}");
    // A viewer finds names, is told files weren't searched, and is refused what they say.
    let viewer = |path: String| http.get(format!("{api_url}/api/v1{path}")).bearer_auth(&viewers[0]).send();
    let names_only: serde_json::Value = viewer("/find?q=empi".into()).await.unwrap().json().await.unwrap();
    assert_eq!((&names_only["files"], &names_only["matched"]), (&false.into(), &1.into()), "{names_only}");
    assert_eq!(names_only["found"][0]["asset"], "api", "{names_only}");
    for group in ["variable", "secret", "setting", "code"] {
        assert_eq!(viewer(format!("/find?q=empi&group={group}")).await.unwrap().status(), 403, "{group}");
    }

    // Ports: what it listens on, searched by port; what it connects to, its database first.
    // (The port and the name: another port, the API's, could hold these digits.)
    let listening = json(&format!("/ports?q={} {}", ports[1], names[1])).await;
    assert_eq!(
        (&listening["matched"], &listening["listening"][0]["interface"]),
        (&1.into(), &names[1].as_str().into())
    );
    assert_eq!(json(&format!("/ports?q={prefix}&limit=0")).await["matched"], 3);
    let outbound = json("/ports/outbound?limit=1").await;
    assert_eq!(outbound["connects_to"][0]["protocol"], "Postgres", "{outbound}");
    assert!(outbound["total"].as_u64().unwrap() >= 2 && outbound["next_before"].is_string(), "{outbound}");

    // Retention, by name, paged; hotspots once messages wait (the receiver is down). Retention's
    // rows are saved beside the start, after `started` (nuances/engines.md): wait for all three.
    let saved = within(10.0, async || json(&format!("/retention?q={prefix}&limit=0")).await["matched"] == 3);
    assert!(saved.await, "the retention of all three interfaces is saved");
    let retention = json(&format!("/retention?q={prefix}&limit=2")).await;
    assert_eq!((strings(&retention["interfaces"], "name"), &retention["matched"]), (names[..2].to_vec(), &3.into()));
    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{}", ports[1]), std::time::Duration::from_secs(5));
    let msg = "MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|P1|P|2.5\rPID|1||MRN1\r";
    assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));
    let waiting = within(10.0, async || json(&format!("/hotspots?q={prefix}")).await["matched"] == 1);
    assert!(waiting.await, "the backlog is listed");
    let hot = json(&format!("/hotspots?q={prefix}")).await;
    assert_eq!(hot["destinations"][0]["interface"], names[1].as_str(), "{hot}");

    // Nothing here uses TLS, alerts aren't set up, folder mode ran no release: empty pages, not errors.
    let certificates = json("/certificates?side=remote").await;
    assert_eq!((&certificates["certificates"], &certificates["expired"]), (&serde_json::json!([]), &0.into()));
    assert_eq!(get("/certificates?side=both").await.0, 400);
    let alerts = json("/alerts").await;
    assert_eq!((&alerts["configured"], &alerts["total"], &alerts["open"]), (&false.into(), &0.into(), &0.into()));
    assert_eq!(json("/deployments").await["total"], 0);
    assert!(json("/doctor/runs?limit=1").await["runs"].as_array().unwrap().len() <= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_api_shows_the_engine_and_drains_it() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, receiver, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("api-test-{nanos}");
    // `max_backoff: 1s`: the receiver stays down through most of the test, and the retry wait
    // doubles meanwhile (1s, 2s, 4s...); on a slow runner it passed the 2.5 s the delivery is
    // waited for at the end (Windows CI, twice in December 2026).
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\nabout: {{ owner: Lab team }}\nordering: {{ key: PID-3.1 }}\nmonitor: {{ behind: 2 }}\nretry: {{ max_backoff: 1s }}\ndestinations:\n  lab: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 500ms }} }}\n"
    );
    let dir = project(&[(format!("interfaces/{name}/interface.yaml").as_str(), config.as_str())]);
    let run = |args: &[&str]| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).env("DUCTUS_DATABASE_URL", &db).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text)
    };
    let token = |role: &str| {
        let (ok, out) =
            run(&["token", "create", &format!("{name}-{role}"), "--role", role, "--permission", "payloads"]);
        assert!(ok, "{out}");
        out.lines().next().unwrap().to_string()
    };
    let _tokens = Tokens::new(["admin", "viewer", "blind"].map(|role| format!("{name}-{role}")));
    let (admin, viewer) = (token("admin"), token("viewer"));
    // A viewer without `payloads`: no payloads, and no ordering keys either (usually MRNs).
    let (ok, out) = run(&["token", "create", &format!("{name}-blind"), "--role", "viewer"]);
    assert!(ok, "{out}");
    let blind = out.lines().next().unwrap().to_string();

    let mut engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let api_url = format!("http://127.0.0.1:{api}");
    let base = format!("{api_url}/api/v1");
    let http = reqwest::Client::new();
    let get = |path: &str, token: &str| http.get(format!("{base}{path}")).bearer_auth(token).send();
    let json =
        async |path: &str, token: &str| -> serde_json::Value { get(path, token).await.unwrap().json().await.unwrap() };
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "the API never came up");

    // The receiver is down: three messages wait.
    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{mllp}"), std::time::Duration::from_secs(5));
    for n in 1..=3 {
        let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|C{n}|P|2.5\rPID|1||MRN{n}\r");
        let ack = sender.send(msg.as_bytes()).await.unwrap();
        assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"));
    }

    // Tokens and roles.
    assert_eq!(http.get(format!("{base}/interfaces")).send().await.unwrap().status(), 401);
    assert_eq!(get("/interfaces", "dux_nope").await.unwrap().status(), 401);
    let forbidden = http.post(format!("{base}/drain")).bearer_auth(&viewer).send().await.unwrap();
    assert_eq!(forbidden.status(), 403);
    assert!(forbidden.text().await.unwrap().contains("needs operator"));

    let interfaces = json("/interfaces", &viewer).await;
    let mine = interfaces["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name.as_str()).unwrap();
    assert_eq!((&mine["state"], &mine["owner"]), (&"running".into(), &"Lab team".into()), "{mine}");
    assert_eq!(mine["worst"], "behind", "its destination's state: {mine}");
    assert_eq!(mine["source"], format!("mllp 127.0.0.1:{mllp}"));
    assert_eq!(mine["destinations"][0]["connector"], format!("mllp 127.0.0.1:{receiver}"));
    assert_eq!(mine["destinations"][0]["pending"], 3);
    assert_eq!(mine["since_start"]["received"], 3, "{mine}");
    // Past `behind: 2`, retrying: said in operations' words, with the last error.
    let health = &mine["destinations"][0]["health"];
    assert_eq!((&health["state"], &health["behind"]), (&"behind".into(), &"messages".into()), "{health}");
    assert!(health["summary"].as_str().unwrap().starts_with("behind 3"), "{health}");
    assert!(health["oldest_waiting_seconds"].is_u64(), "{health}");
    let failed = eventually(async || {
        let interfaces = json("/interfaces", &viewer).await;
        let all = interfaces["interfaces"].as_array().unwrap();
        let mine = all.iter().find(|i| i["name"] == name.as_str()).unwrap().clone();
        mine["destinations"][0]["health"]["last_error"]["error"].is_string()
    });
    assert!(failed.await, "the receiver is down: the last error shows");
    assert_eq!(mine["health"]["state"], "ok", "no expectation of what it receives: {mine}");
    assert!(mine["health"]["summary"].as_str().unwrap().starts_with("ok, received"), "{mine}");

    // Prometheus metrics (a token too).
    assert_eq!(http.get(format!("{base}/metrics")).send().await.unwrap().status(), 401);
    let metrics = get("/metrics", &viewer).await.unwrap().text().await.unwrap();
    let labels = format!("interface=\"{name}\",destination=\"lab\"");
    for line in [
        format!(
            "ductus_messages_received_total{{interface=\"{name}\"}} 3
"
        ),
        format!(
            "ductus_queue_pending{{{labels}}} 3
"
        ),
        format!(
            "ductus_deliveries_total{{{labels},outcome=\"sent\"}} 0
"
        ),
        format!(
            "ductus_interface_stopped{{interface=\"{name}\"}} 0
"
        ),
        format!("ductus_destination_state{{{labels}}} 1\n"),
        format!("ductus_interface_state{{interface=\"{name}\"}} 0\n"),
        format!("ductus_queue_oldest_seconds{{{labels}}} "),
        "# TYPE ductus_delivery_latency_seconds histogram
"
        .to_string(),
        // The one pool thread's isolate (`--threads 1`), read as of its last collection.
        "ductus_heap_used_bytes{thread=\"pool-0\"} ".to_string(),
        format!("ductus_heap_limit_bytes{{thread=\"pool-0\"}} {}\n", 512 << 20),
        "ductus_gc_collections_total{thread=\"pool-0\",kind=\"major\"} ".to_string(),
        "ductus_gc_pause_seconds_total{thread=\"pool-0\",kind=\"minor\"} ".to_string(),
    ] {
        assert!(
            metrics.contains(&line),
            "missing {line:?} in:
{metrics}"
        );
    }
    let isolates = json("/engine", &viewer).await["isolates"].clone();
    assert_eq!(isolates.as_array().unwrap().len(), 1, "{isolates}");
    let pool = &isolates[0];
    assert_eq!((&pool["thread"], &pool["interface"]), (&"pool-0".into(), &serde_json::Value::Null), "{pool}");
    assert_eq!(pool["heap_limit_bytes"], 512 << 20, "{pool}");
    assert!(pool["heap_used_bytes"].as_u64().unwrap() > 0 && pool["minor_pause_ms"].is_f64(), "{pool}");
    assert_eq!(pool["runs"], serde_json::json!([name]), "{pool}");
    // The interface's page names the thread its code runs on, with the same numbers.
    let own = json(&format!("/interfaces/{name}"), &viewer).await["isolates"].clone();
    assert_eq!(own.as_array().unwrap().len(), 1, "{own}");
    assert_eq!((&own[0]["thread"], &own[0]["shared_with"]), (&"pool-0".into(), &0.into()), "{own}");
    assert_eq!(own[0]["heap_limit_bytes"], 512 << 20, "{own}");
    // Nothing kept rising for hours (seconds old): no advice, in either answer.
    assert!(own[0]["rising"].is_null() && pool["rising"].is_null(), "{own} {pool}");
    let listed = json("/interfaces", &viewer).await;
    let listed = listed["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name).unwrap().clone();
    assert!(listed.get("memory").is_some_and(serde_json::Value::is_null), "{listed}");

    // The message browser.
    let page = json(&format!("/interfaces/{name}/messages?limit=2"), &viewer).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 2);
    assert_eq!(page["messages"][0]["control_id"], "C3", "newest first: {page}");
    let rest = json(&format!("/interfaces/{name}/messages?before={}", page["next_before"]), &viewer).await;
    assert_eq!(rest["messages"][0]["control_id"], "C1");
    assert!(rest["next_before"].is_null(), "{rest}");
    let one = json(&format!("/messages/{}", rest["messages"][0]["id"]), &viewer).await;
    assert!(one["payload"].as_str().unwrap().contains("PID|1||MRN1"), "{one}");
    assert_eq!((&one["ordering_key"], &page["keys_hidden"]), (&"MRN1".into(), &false.into()), "{one} {page}");
    // Without `payloads`: the same messages, with neither the payload nor the key (and saying so).
    let hidden = json(&format!("/interfaces/{name}/messages?limit=2"), &blind).await;
    assert_eq!(hidden["keys_hidden"], true, "{hidden}");
    assert!(hidden["messages"].as_array().unwrap().iter().all(|m| m["ordering_key"].is_null()), "{hidden}");
    let other = json(&format!("/messages/{}", rest["messages"][0]["id"]), &blind).await;
    assert_eq!((&other["payload_hidden"], &other["ordering_key"]), (&true.into(), &serde_json::Value::Null));
    assert!(!other.to_string().contains("MRN"), "{other}");
    assert_eq!(
        (&one["deliveries"][0]["destination"], &one["deliveries"][0]["status"]),
        (&"lab".into(), &"pending".into())
    );
    assert_eq!(get(&format!("/interfaces/{name}/messages?status=lost"), &viewer).await.unwrap().status(), 400);
    assert_eq!(get("/interfaces/nope", &viewer).await.unwrap().status(), 404);

    let hot = json(&format!("/hotspots?interface={name}"), &viewer).await;
    assert_eq!(hot["matched"], 1, "{hot}");
    let hot = &hot["destinations"];
    assert_eq!((&hot[0]["destination"], &hot[0]["waiting"]), (&"lab".into(), &3.into()), "{hot}");
    assert_eq!(hot[0]["lanes"].as_array().map(Vec::len), hot[0]["lanes_waiting"].as_u64().map(|n| n as usize));
    assert_eq!(get("/hotspots?interface=nope", &viewer).await.unwrap().status(), 404);
    // Keys appear in the hotspots' heads and texts: not for a caller without `payloads`.
    assert!(json(&format!("/hotspots?interface={name}"), &viewer).await.to_string().contains("MRN"));
    let blind_hot = json(&format!("/hotspots?interface={name}"), &blind).await;
    assert_eq!(blind_hot["keys_hidden"], true, "{blind_hot}");
    assert!(!blind_hot.to_string().contains("MRN"), "{blind_hot}");
    let (ok, out) = ductus(dir.path(), &["hotspots", &name, "--api", &api_url, "--token", &viewer]);
    assert!(ok && out.contains("3 waiting in"), "{out}");
    // Traffic (1.2.7): where the latest messages went, by lane and key; keys need `payloads` too.
    let t = json(&format!("/interfaces/{name}/traffic"), &viewer).await;
    assert_eq!(
        (&t["seen"], &t["keyed"], &t["distinct_keys"], &t["hot"]),
        (&3.into(), &true.into(), &3.into(), &false.into()),
        "{t}"
    );
    let lanes: u64 = t["lanes"].as_array().unwrap().iter().map(|l| l["messages"].as_u64().unwrap()).sum();
    assert_eq!(lanes, 3, "{t}");
    assert!(t["members"].as_array().unwrap().is_empty(), "an engine on its own: {t}");
    let keys: Vec<&str> = t["keys"].as_array().unwrap().iter().filter_map(|k| k["key"].as_str()).collect();
    assert_eq!(keys, ["MRN1", "MRN2", "MRN3"], "{t}");
    assert!(t["summary"].as_str().unwrap().starts_with("3 messages"), "{t}");
    let one = json(&format!("/interfaces/{name}/traffic?last=1&keys=0"), &viewer).await;
    assert_eq!((&one["seen"], &one["keys"]), (&1.into(), &serde_json::json!([])), "{one}");
    let blind_t = json(&format!("/interfaces/{name}/traffic"), &blind).await;
    assert_eq!((&blind_t["keys_hidden"], &blind_t["keys"].as_array().unwrap().len()), (&true.into(), &3), "{blind_t}");
    assert!(!blind_t.to_string().contains("MRN"), "{blind_t}");
    assert_eq!(get("/interfaces/nope/traffic", &viewer).await.unwrap().status(), 404);
    let (ok, out) = ductus(dir.path(), &["hotspots", &name, "--traffic", "--api", &api_url, "--token", &viewer]);
    assert!(ok && out.contains(": 3 messages") && out.contains("MRN2"), "{out}");
    let (ok, out) = ductus(dir.path(), &["hotspots", &name, "--traffic", "--api", &api_url, "--token", &blind]);
    assert!(ok && out.contains("(keys hidden") && !out.contains("MRN"), "{out}");
    let (ok, out) = ductus(dir.path(), &["hotspots", "--traffic", "--api", &api_url, "--token", &viewer]);
    assert!(!ok && out.contains("<INTERFACE>"), "--traffic needs an interface: {out}");

    let owners = json("/owners", &viewer).await;
    assert_eq!((&owners["unreachable"], &owners["matched"]), (&1.into(), &owners["total"]), "{owners}");
    let owners = &owners["groups"];
    assert!(owners.to_string().contains("Lab team"), "{owners}");
    assert_eq!((&owners[0]["reach"], &owners[0]["you"]), (&"nobody".into(), &false.into()), "not an account: {owners}");
    assert_eq!(json(&format!("/owners?interface={name}"), &viewer).await["groups"][0]["owner"], "Lab team");
    assert_eq!(json("/owners?interface=nope", &viewer).await["matched"], 0);
    assert!(json("/owners/people", &viewer).await["people"].is_array());
    // Reassigning is previewed, as a patch for the project's repository: nothing is written.
    let file = dir.path().join(format!("interfaces/{name}/interface.yaml"));
    let preview = async |body: serde_json::Value| -> (u16, serde_json::Value) {
        let r = http.post(format!("{base}/owners/reassign/preview")).bearer_auth(&viewer).json(&body).send().await;
        let r = r.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    };
    let (status, p) = preview(serde_json::json!({ "from": "lab TEAM", "to": "Integration team" })).await;
    assert_eq!(status, 200, "{p}");
    assert_eq!(
        (&p["changed"], &p["files"][0]["path"]),
        (&1.into(), &format!("interfaces/{name}/interface.yaml").into())
    );
    assert_eq!(p["files"][0]["lines"][0]["after"], "about: { owner: Integration team }", "{p}");
    assert!(p["patch"].as_str().unwrap().contains("\n+about: { owner: Integration team }\n"), "{p}");
    assert_eq!(p["command"], "ductus owners reassign --from 'lab TEAM' --to 'Integration team'");
    assert_eq!(p["to_reach"], "nobody");
    assert!(
        p["warning"]
            .as_str()
            .unwrap()
            .contains("isn't an account or a team in `owners:`: alerts for these would reach nobody"),
        "{p}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), config, "a preview writes nothing");
    let (_, p) = preview(serde_json::json!({ "from": "Nobody", "to": "X" })).await;
    assert_eq!((&p["changed"], &p["known"]), (&0.into(), &serde_json::json!(["Lab team"])), "{p}");
    assert_eq!(p["patch"], "");
    let (status, _) = preview(serde_json::json!({ "from": "Lab team", "to": "X", "interfaces": ["nope"] })).await;
    assert_eq!(status, 400);
    let spec: serde_json::Value = http.get(format!("{base}/openapi.json")).send().await.unwrap().json().await.unwrap();
    for path in [
        "/interfaces",
        "/interfaces/{name}/messages",
        "/messages/{id}",
        "/drain",
        "/events",
        "/doctor",
        "/tokens",
        "/metrics",
        "/hotspots",
        "/owners/reassign/preview",
        "/owners/people",
    ] {
        assert!(spec["paths"][path].is_object(), "{path} missing from the OpenAPI document");
    }

    // Drain: the MLLP listener closes (senders keep their messages); nothing can be delivered.
    let (ok, out) = ductus(dir.path(), &["drain", "--api", &api_url, "--token", &admin]);
    assert!(ok && out.contains("draining: 3 pending"), "{out}");
    let refused = eventually(async || tokio::net::TcpStream::connect(("127.0.0.1", mllp)).await.is_err()).await;
    assert!(refused, "the MLLP listener should close while draining");
    let health: serde_json::Value = http.get(format!("{base}/health")).send().await.unwrap().json().await.unwrap();
    assert_eq!(health["drain"], "draining");

    // Resume: the listener comes back.
    let (ok, out) = ductus(dir.path(), &["resume", "--api", &api_url, "--token", &admin]);
    assert!(ok && out.contains("accepting"), "{out}");
    let back = eventually(async || tokio::net::TcpStream::connect(("127.0.0.1", mllp)).await.is_ok()).await;
    assert!(back, "the MLLP listener should open again on resume");

    // The receiver comes up; `drain --wait --stop` returns once all three are delivered, and the
    // engine exits by itself.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", receiver)).await.unwrap();
    let delivered = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = delivered.clone();
    tokio::spawn(ductus_mllp::serve(listener, move |_m: bytes::Bytes| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async { bytes::Bytes::from_static(b"MSH|^~\\&|LAB|H|EPIC|H|20260101||ACK|1|P|2.5\rMSA|AA|1\r") }
    }));
    // Longer than `eventually`: an attempt (500 ms) and its retry wait (1 s) leave only a second of
    // its 2.5 s, and CI's Windows runner has gone past that twice.
    // At least: an ACK slower than the 500 ms timeout is a message sent again.
    let arrived = || delivered.load(std::sync::atomic::Ordering::SeqCst);
    let all_there = within(15.0, async || arrived() >= 3).await;
    assert!(all_there, "delivered once the receiver is up: {} arrived", arrived());
    // Counted, with how long each took since it was received (the first waited for the receiver).
    let counted = eventually(async || {
        let interfaces = json("/interfaces", &viewer).await;
        let all = interfaces["interfaces"].as_array().unwrap();
        let mine = all.iter().find(|i| i["name"] == name.as_str()).unwrap().clone();
        mine["destinations"][0]["since_start"]["sent"] == 3
    });
    assert!(counted.await, "three sent");
    let interfaces = json("/interfaces", &viewer).await;
    let all = interfaces["interfaces"].as_array().unwrap();
    let lab = &all.iter().find(|i| i["name"] == name.as_str()).unwrap()["destinations"][0];
    let counts = &lab["since_start"];
    assert_eq!((&counts["latency"]["count"], &counts["send"]["count"]), (&3.into(), &3.into()), "{lab}");
    let retries = counts["retries"].as_u64().unwrap() as usize;
    assert!(retries >= 1, "the receiver was down at first: {lab}");
    assert!(counts["latency"]["p50_ms"].as_f64().unwrap() > 0.0, "{lab}");
    let metrics = get("/metrics", &viewer).await.unwrap().text().await.unwrap();
    assert!(
        metrics.contains(&format!(
            "ductus_deliveries_total{{{labels},outcome=\"sent\"}} 3
"
        )),
        "{metrics}"
    );
    assert!(
        metrics.contains(&format!(
            "ductus_send_seconds_count{{{labels}}} 3
"
        )),
        "{metrics}"
    );

    // A browser's live updates, open across the stop: the stream ends with the engine's shutdown
    // (the browser reconnects to whatever runs next) rather than hold the API's graceful stop,
    // whose wait is for answers in flight, such as a deploy's (it waits for the new engine's record).
    let mut live = get("/events", &viewer).await.unwrap();
    let streamed = tokio::spawn(async move {
        loop {
            match live.chunk().await {
                Ok(Some(_)) => {}
                ended => return ended.map(|_| ()),
            }
        }
    });
    let root = dir.path().to_path_buf();
    let (ok, out) = tokio::task::spawn_blocking(move || {
        ductus(&root, &["drain", "--wait", "--stop", "--api", &api_url, "--token", &admin])
    })
    .await
    .unwrap();
    assert!(ok && out.contains("drained"), "{out}");
    let answered = std::time::Instant::now();
    let exit = engine.0.wait().unwrap();
    assert!(exit.success(), "the engine exits cleanly once drained: {exit}");
    let took = answered.elapsed();
    assert!(took < std::time::Duration::from_secs(4), "not held by the open live updates: {took:?}");
    let streamed = tokio::time::timeout(std::time::Duration::from_secs(5), streamed).await;
    assert!(matches!(streamed, Ok(Ok(Ok(())))), "the live updates ended cleanly at the stop: {streamed:?}");
    // Three, and no more again than the engine counted retries: CI's Windows runner once took over
    // 500 ms to ACK one, so it arrived twice, as at-least-once says.
    assert!((3..=3 + retries).contains(&arrived()), "{} arrived, {retries} retries", arrived());
}

/// Pausing a destination (act first, explain after): nothing is sent to it while the others
/// carry on, a drain doesn't wait for it, the pause holds across a restart, and resuming sends
/// the backlog in order.
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_destination_waits_until_resumed() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, receiver, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("pause-test-{nanos}");
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\ndestinations:\n  lab: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 500ms }} }}\n  archive: {{ file: {{ dir: out }} }}\n"
    );
    let dir = project(&[(format!("interfaces/{name}/interface.yaml").as_str(), config.as_str())]);
    let out_dir = dir.path().join(format!("interfaces/{name}/out"));
    let run = |args: &[&str]| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).env("DUCTUS_DATABASE_URL", &db).output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let _tokens = Tokens::new([format!("{name}-ops")]);
    let (ok, out) = run(&["token", "create", &format!("{name}-ops"), "--role", "operator"]);
    assert!(ok, "{out}");
    let ops = out.lines().next().unwrap().to_string();
    let api_url = format!("http://127.0.0.1:{api}");
    let base = format!("{api_url}/api/v1");
    let http = reqwest::Client::new();
    let start = || async {
        let engine = Child(
            Command::new(env!("CARGO_BIN_EXE_ductus"))
                .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
                .args(["--api-listen", &format!("127.0.0.1:{api}")])
                .env("DUCTUS_DATABASE_URL", &db)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        for _ in 0..100 {
            if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
                return engine;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("the API never came up");
    };
    let lab = async || -> serde_json::Value {
        let detail: serde_json::Value =
            http.get(format!("{base}/interfaces/{name}")).bearer_auth(&ops).send().await.unwrap().json().await.unwrap();
        detail["destinations"].as_array().unwrap().iter().find(|d| d["name"] == "lab").unwrap().clone()
    };
    let cli = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--api", &api_url, "--token", &ops]);
        ductus(dir.path(), &all)
    };

    // The receiver is up, and counts what it gets, in order.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", receiver)).await.unwrap();
    let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let got = received.clone();
    tokio::spawn(ductus_mllp::serve(listener, move |m: bytes::Bytes| {
        let text = String::from_utf8_lossy(&m).to_string();
        let control = text.split('|').nth(9).unwrap_or("").to_string();
        got.lock().unwrap().push(control);
        async { bytes::Bytes::from_static(b"MSH|^~\\&|LAB|H|EPIC|H|20260101||ACK|1|P|2.5\rMSA|AA|1\r") }
    }));
    let count = || received.lock().unwrap().len();

    let mut engine = start().await;
    // Pause first, no questions; the reason comes later.
    let (ok, out) = cli(&["pause", &name, "lab"]);
    assert!(ok && out.contains("paused by") && out.contains("no reason yet"), "{out}");
    let (ok, out) = cli(&["pause", &name]);
    assert!(!ok && out.contains("has several destinations: name one (archive, lab)"), "{out}");
    // Only a `source: link` interface's links can be paused (its senders asked to hold).
    for args in [vec!["pause", &name, "--link"], vec!["resume", &name, "--link"]] {
        let (ok, out) = cli(&args);
        assert!(!ok && out.contains("doesn't take Ductus links (its source is mllp)"), "{out}");
    }
    let (ok, out) = cli(&["pause", "no-such-interface", "--link"]);
    assert!(!ok && out.contains("no interface named `no-such-interface`"), "{out}");
    let (ok, out) = cli(&["pause", &name, "lab", "--until", "2h"]);
    assert!(!ok && out.contains("--link"), "--until is --link's: {out}");

    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{mllp}"), std::time::Duration::from_secs(5));
    for n in 1..=3 {
        let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|C{n}|P|2.5\rPID|1||MRN{n}\r");
        assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));
    }
    // The other destination carries on; the paused one gets nothing.
    let archived = eventually(async || std::fs::read_dir(&out_dir).map(|d| d.count()).unwrap_or(0) == 3);
    assert!(archived.await, "archive isn't paused");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(count(), 0, "nothing sent while paused");
    let (ok, out) = cli(&["pause", &name, "lab", "--reason", "lab vendor breach: hold until cleared"]);
    assert!(ok && out.contains("reason: lab vendor breach"), "{out}");
    let status = lab().await;
    assert_eq!(
        (&status["pending"], &status["paused"]["reason"]),
        (&3.into(), &"lab vendor breach: hold until cleared".into())
    );
    assert_eq!(status["paused"]["by"], format!("{name}-ops"));
    let metrics = http.get(format!("{base}/metrics")).bearer_auth(&ops).send().await.unwrap().text().await.unwrap();
    assert!(
        metrics.contains(&format!("ductus_destination_paused{{interface=\"{name}\",destination=\"lab\"}} 1")),
        "{metrics}"
    );
    // Its health says paused (not stalled), by whom and why; the other destination is fine.
    assert_eq!(status["health"]["state"], "paused", "{status}");
    let summary = status["health"]["summary"].as_str().unwrap();
    assert!(
        summary.starts_with(&format!("paused by {name}-ops at "))
            && summary.ends_with(": lab vendor breach: hold until cleared, 3 waiting"),
        "{summary}"
    );
    assert!(metrics.contains(&format!("ductus_destination_state{{interface=\"{name}\",destination=\"lab\"}} 4")));
    let (ok, out) = run(&["status", "--api", &api_url, "--token", &ops]);
    assert!(ok && out.contains("health:"), "{out}");
    assert!(out.lines().any(|l| l.contains("→ lab") && l.contains("paused by")), "{out}");
    assert!(out.lines().any(|l| l.contains("→ archive") && l.contains("ok, sent")), "{out}");

    // A drain doesn't wait for a paused destination.
    let (ok, out) = cli(&["drain", "--wait"]);
    assert!(ok && out.contains("drained"), "{out}");
    assert!(cli(&["resume"]).0);

    // A restart (or a failover) keeps the pause.
    drop(engine);
    engine = start().await;
    let status = lab().await;
    assert_eq!(status["paused"]["reason"], "lab vendor breach: hold until cleared", "{status}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(count(), 0, "still paused after the restart");

    // Resume: the backlog goes, in order.
    let (ok, out) = cli(&["resume", &name, "lab"]);
    assert!(ok && out.contains("resumed") && out.contains("sending 3 waiting"), "{out}");
    assert!(eventually(async || count() == 3).await, "sent once resumed");
    assert_eq!(*received.lock().unwrap(), ["C1", "C2", "C3"]);
    let (ok, out) = cli(&["resume", &name, "lab"]);
    assert!(ok && out.contains("wasn't paused"), "{out}");
    assert!(lab().await["paused"].is_null());

    drop(engine);
}

/// Acting on messages through the API: the quarantine across interfaces, an edited copy that
/// replaces a rejected message, a replay to one destination of what it was already sent, and a
/// bulk resend; each recorded with who did it and what the delivery was before.
#[tokio::test(flavor = "multi_thread")]
async fn messages_are_resent_and_corrected_through_the_api() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, receiver, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("actions-test-{nanos}");
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\nordering: {{ key: PID-3 }}\ndestinations:\n  lab: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 500ms }} }}\n  archive: {{ file: {{ dir: out }} }}\n"
    );
    // An idle neighbour: live updates after the first leave it out (nothing about it changes).
    let quiet = format!("{name}-quiet");
    let quiet_config =
        format!("name: {quiet}\nsource: internal\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n");
    let dir = project(&[
        (format!("interfaces/{name}/interface.yaml").as_str(), config.as_str()),
        (format!("interfaces/{quiet}/interface.yaml").as_str(), quiet_config.as_str()),
    ]);
    let out_dir = dir.path().join(format!("interfaces/{name}/out"));
    let run = |args: &[&str]| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).env("DUCTUS_DATABASE_URL", &db).output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let token = |role: &str| {
        let (ok, out) =
            run(&["token", "create", &format!("{name}-{role}"), "--role", role, "--permission", "payloads"]);
        assert!(ok, "{out}");
        out.lines().next().unwrap().to_string()
    };
    let _tokens = Tokens::new(["operator", "viewer", "auditor"].map(|role| format!("{name}-{role}")));
    let (ops, viewer) = (token("operator"), token("viewer"));

    // The lab rejects (AR) anything with BAD in it, and keeps the control ids it accepted.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", receiver)).await.unwrap();
    let accepted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let got = accepted.clone();
    tokio::spawn(ductus_mllp::serve(listener, move |m: bytes::Bytes| {
        let text = String::from_utf8_lossy(&m).to_string();
        let code = if text.contains("BAD") { "AR" } else { "AA" };
        if code == "AA" {
            got.lock().unwrap().push(text.split('|').nth(9).unwrap_or("").to_string());
        }
        async move { bytes::Bytes::from(format!("MSH|^~\\&|LAB|H|EPIC|H|20260101||ACK|1|P|2.5\rMSA|{code}|1\r")) }
    }));
    let accepted_ids = || accepted.lock().unwrap().clone();

    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "the API never came up");
    let get = async |path: &str| -> serde_json::Value {
        http.get(format!("{base}{path}")).bearer_auth(&viewer).send().await.unwrap().json().await.unwrap()
    };
    let post = async |path: &str, token: &str, body: serde_json::Value| -> (u16, serde_json::Value) {
        let r = http.post(format!("{base}{path}")).bearer_auth(token).json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or_default())
    };
    let quarantined = async || -> Vec<String> {
        let page = get(&format!("/quarantine?interface={name}")).await;
        page["deliveries"].as_array().unwrap().iter().map(|d| d["control_id"].as_str().unwrap().to_string()).collect()
    };

    let mut sender = ductus_mllp::Client::new(format!("127.0.0.1:{mllp}"), std::time::Duration::from_secs(5));
    let mut send = async |control: &str, mrn: &str, note: &str| {
        let msg = format!("MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|{control}|P|2.5\rPID|1||{mrn}\rNTE|1||{note}\r");
        assert!(String::from_utf8_lossy(&sender.send(msg.as_bytes()).await.unwrap()).contains("MSA|AA"));
    };
    send("C1", "MRN1", "fine").await;
    send("C2", "MRN2", "BAD unit").await;
    send("C3", "MRN3", "fine").await;
    assert!(eventually(async || quarantined().await == ["C2"]).await, "the lab rejected C2");
    assert!(eventually(async || accepted_ids().len() == 2).await);
    let archived = || std::fs::read_dir(&out_dir).map(|d| d.count()).unwrap_or(0);
    assert!(eventually(async || archived() == 3).await, "the archive has all three");
    let page = get(&format!("/interfaces/{name}/messages")).await;
    let id = |control: &str| {
        page["messages"].as_array().unwrap().iter().find(|m| m["control_id"] == control).unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (c1, c2) = (id("C1"), id("C2"));
    let entry = &get("/quarantine").await["deliveries"].as_array().unwrap().iter().find(|d| d["id"] == c2).cloned();
    let entry = entry.as_ref().expect("across interfaces too");
    assert_eq!((&entry["destination"], &entry["interface"]), (&"lab".into(), &name.as_str().into()), "{entry}");

    // Viewers can't act; unknown messages and destinations are said plainly.
    assert_eq!(post(&format!("/messages/{c2}/resend"), &viewer, serde_json::json!({})).await.0, 403);
    assert_eq!(post("/messages/999999999999/resend", &ops, serde_json::json!({})).await.0, 404);
    let (status, body) =
        post(&format!("/messages/{c2}/resend"), &ops, serde_json::json!({"destinations": ["billing"]})).await;
    assert_eq!(status, 400);
    assert!(body["error"].as_str().unwrap().contains("no destination `billing` (it has archive, lab)"), "{body}");

    // Correct C2: a new message, with its own keys, for the lab only; the original's rejected
    // delivery is replaced, so the original counts as done.
    let fixed = "MSH|^~\\&|EPIC|H|LAB|H|20260101||ADT^A01|C2-FIX|P|2.5\rPID|1||MRN2\rNTE|1||unit corrected\r";
    let (status, edit) =
        post(&format!("/messages/{c2}/edit"), &ops, serde_json::json!({"payload": fixed, "reason": "unit typo"})).await;
    assert_eq!(status, 201, "{edit}");
    assert_eq!((&edit["destinations"], &edit["replaced"]), (&serde_json::json!(["lab"]), &serde_json::json!(["lab"])));
    let copy = edit["id"].as_i64().unwrap();
    assert!(eventually(async || accepted_ids().contains(&"C2-FIX".to_string())).await, "the copy is sent");
    assert!(eventually(async || quarantined().await.is_empty()).await);
    // Its other delivery, the archive's, may still be on its way.
    eventually(async || get(&format!("/messages/{c2}")).await["status"] == "sent").await;
    let original = get(&format!("/messages/{c2}")).await;
    assert_eq!(original["status"], "sent", "{original}");
    let lab = original["deliveries"].as_array().unwrap().iter().find(|d| d["destination"] == "lab").unwrap();
    assert_eq!(
        (&lab["status"], &lab["last_error"]),
        (&"filtered".into(), &format!("replaced by edited copy {copy}").into())
    );
    let action = &original["actions"][0];
    assert_eq!(
        (&action["action"], &action["by"], &action["reason"]),
        (&"edit".into(), &format!("{name}-operator").into(), &"unit typo".into())
    );
    assert_eq!((&action["previous_status"], &action["copy"]), (&"quarantined".into(), &copy.into()));
    // The receiver has it (its ACK came back); the engine records it as sent a moment later.
    assert!(
        eventually(async || get(&format!("/messages/{copy}")).await["status"] == "sent").await,
        "the copy is recorded as sent"
    );
    let made = get(&format!("/messages/{copy}")).await;
    assert_eq!((&made["copy_of"], &made["control_id"]), (&c2.into(), &"C2-FIX".into()));
    assert_eq!(made["deliveries"].as_array().unwrap().len(), 1, "for the lab only: {made}");
    assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 3, "the archive isn't sent the copy");

    // A replay: the lab says it lost C1. Without a destination, nothing is quarantined to resend.
    let (status, body) = post(&format!("/messages/{c1}/resend"), &ops, serde_json::json!({})).await;
    assert_eq!(status, 409);
    assert!(body["error"].as_str().unwrap().contains("name the destination"), "{body}");
    let (status, body) =
        post(&format!("/messages/{c1}/resend"), &ops, serde_json::json!({"destinations": ["lab"]})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (&body["destinations"][0]["destination"], &body["destinations"][0]["previous_status"]),
        (&"lab".into(), &"sent".into())
    );
    assert!(eventually(async || accepted_ids().iter().filter(|c| *c == "C1").count() == 2).await, "C1 again");
    assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 3, "only the lab gets it again");

    // Bulk: two rejected again (still BAD), and one with nothing quarantined is skipped.
    send("C4", "MRN4", "BAD").await;
    send("C5", "MRN5", "BAD").await;
    assert!(eventually(async || quarantined().await.len() == 2).await);
    let page = get(&format!("/interfaces/{name}/messages")).await;
    let ids: Vec<i64> = ["C4", "C5"]
        .iter()
        .map(|c| {
            page["messages"].as_array().unwrap().iter().find(|m| m["control_id"] == *c).unwrap()["id"].as_i64().unwrap()
        })
        .collect();
    let (status, body) = post("/messages/resend", &ops, serde_json::json!({"ids": [ids[0], ids[1], c1]})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!((body["resent"].as_array().unwrap().len(), &body["skipped"]), (2, &serde_json::json!([c1])));
    let resent =
        eventually(async || get(&format!("/messages/{}", ids[0])).await["actions"].as_array().unwrap().len() == 1);
    assert!(resent.await);
    assert!(eventually(async || quarantined().await.len() == 2).await, "rejected again");
    assert_eq!(post("/messages/resend", &ops, serde_json::json!({"ids": []})).await.0, 400);

    // Live updates carry each interface's and destination's health: every interface in the first.
    async fn next_update(events: &mut reqwest::Response, text: &mut String) -> serde_json::Value {
        while !text.contains("\n\n") {
            text.push_str(&String::from_utf8_lossy(&events.chunk().await.unwrap().unwrap()));
        }
        let end = text.find("\n\n").unwrap();
        let event: String = text.drain(..end + 2).collect();
        let data = event.lines().find_map(|l| l.strip_prefix("data:")).unwrap();
        serde_json::from_str(data.trim()).unwrap()
    }
    let mut events = http.get(format!("{base}/events")).bearer_auth(&viewer).send().await.unwrap();
    let mut text = String::new();
    let update = next_update(&mut events, &mut text).await;
    assert_eq!((&update["complete"], &update["removed"]), (&true.into(), &serde_json::json!([])), "{update}");
    let listed = |u: &serde_json::Value, n: &str| u["interfaces"].as_array().unwrap().iter().any(|i| i["name"] == n);
    assert!(listed(&update, &quiet), "the first update lists every interface: {update}");
    let mine = update["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name.as_str()).unwrap();
    assert!(mine["health"]["summary"].is_string(), "{mine}");
    let lab = mine["destinations"].as_array().unwrap().iter().find(|d| d["name"] == "lab").unwrap();
    assert_eq!((&lab["health"]["state"], &lab["quarantined"]), (&"error".into(), &2.into()), "{lab}");
    // Kept open across the dismissals below: the updates they cause carry only what changed.
    let name_of_stream = name.clone();
    let stream = tokio::spawn(async move {
        loop {
            let update = next_update(&mut events, &mut text).await;
            let mine = update["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name_of_stream).cloned();
            let emptied = mine.as_ref().is_some_and(|m| {
                m["destinations"].as_array().unwrap().iter().any(|d| d["name"] == "lab" && d["quarantined"] == 0)
            });
            if emptied {
                return update;
            }
        }
    });

    // Dismissing: viewers can't, a reason is required, and the quarantine empties (the archive had
    // sent both, so the messages count as sent). Each request is one row in the audit log.
    let (c4, c5) = (ids[0], ids[1]);
    assert_eq!(post(&format!("/messages/{c4}/dismiss"), &viewer, serde_json::json!({"reason": "x"})).await.0, 403);
    let (status, body) = post(&format!("/messages/{c4}/dismiss"), &ops, serde_json::json!({"reason": "  "})).await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("say why"), "{body}");
    assert_eq!(quarantined().await.len(), 2, "nothing was dismissed without a reason");
    let (status, body) =
        post(&format!("/messages/{c4}/dismiss"), &ops, serde_json::json!({"reason": "lab retired the unit"})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["dismissed"][0]["destinations"][0]["destination"], "lab");
    let (status, body) =
        post("/messages/dismiss", &ops, serde_json::json!({"ids": [c5, c1], "reason": "same unit"})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!((body["dismissed"].as_array().unwrap().len(), &body["skipped"]), (1, &serde_json::json!([c1])));
    assert!(eventually(async || quarantined().await.is_empty()).await, "dismissed deliveries leave the quarantine");
    let update = tokio::time::timeout(std::time::Duration::from_secs(30), stream).await.expect("an update").unwrap();
    assert_eq!((&update["complete"], &update["removed"]), (&false.into(), &serde_json::json!([])), "{update}");
    assert!(!listed(&update, &quiet), "an interface that didn't change isn't sent again: {update}");
    let dismissed = get(&format!("/messages/{c4}")).await;
    assert_eq!(dismissed["status"], "sent", "{dismissed}");
    let lab = dismissed["deliveries"].as_array().unwrap().iter().find(|d| d["destination"] == "lab").unwrap();
    assert_eq!(
        (&lab["status"], &lab["last_error"]),
        (&"filtered".into(), &format!("dismissed by {name}-operator: lab retired the unit").into())
    );
    let action = dismissed["actions"].as_array().unwrap().iter().find(|a| a["action"] == "dismiss").unwrap();
    assert_eq!(
        (&action["previous_status"], &action["reason"]),
        (&"quarantined".into(), &"lab retired the unit".into())
    );
    let (status, body) = post(&format!("/messages/{c4}/dismiss"), &ops, serde_json::json!({"reason": "again"})).await;
    assert_eq!(status, 409, "nothing is quarantined any more: {body}");

    // The audit log: only with the `audit` permission; it says who, how and from where.
    let auditor = {
        let (ok, out) =
            run(&["token", "create", &format!("{name}-auditor"), "--role", "viewer", "--permission", "audit"]);
        assert!(ok, "{out}");
        out.lines().next().unwrap().to_string()
    };
    let get_as = async |token: &str, path: &str| -> (u16, serde_json::Value) {
        let r = http.get(format!("{base}{path}")).bearer_auth(token).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or_default())
    };
    assert_eq!(get_as(&viewer, "/audit").await.0, 403, "payloads isn't audit");
    assert_eq!(get_as(&ops, "/audit").await.0, 403, "nor is a role below admin");
    let (status, page) = get_as(&auditor, &format!("/audit?interface={name}&action=message.dismiss")).await;
    assert_eq!(status, 200, "{page}");
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "one row per request, newest first: {page}");
    let (bulk, single) = (&entries[0], &entries[1]);
    assert_eq!(
        (&bulk["actor"], &bulk["actor_kind"], &bulk["via"], &bulk["ip"], &bulk["message"]),
        (&format!("{name}-operator").into(), &"token".into(), &"token".into(), &"127.0.0.1".into(), &c5.into())
    );
    assert_eq!(
        (&bulk["detail"]["reason"], &bulk["detail"]["messages"]),
        (&"same unit".into(), &serde_json::json!([c5]))
    );
    assert_eq!((&single["message"], &single["detail"]["reason"]), (&c4.into(), &"lab retired the unit".into()));
    assert_eq!(single["detail"]["destinations"], serde_json::json!([format!("{name}/lab")]));

    // Reads of a payload are rows too, one per reader and message within the window (the viewer
    // looked at C2 many times above).
    let (_, reads) =
        get_as(&auditor, &format!("/audit?interface={name}&action=message.payload.read&message={c2}")).await;
    let reads = reads["entries"].as_array().unwrap();
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!(reads[0]["actor"], format!("{name}-viewer"));
    // The engine's own start is in it, with the version.
    let (_, started) = get_as(&auditor, "/audit?action=engine.start&limit=1").await;
    let start = &started["entries"][0];
    assert_eq!((&start["actor_kind"], &start["via"]), (&"system".into(), &"engine".into()), "{started}");
    assert!(start["detail"]["instance"].is_string() && start["detail"]["version"].is_string(), "{start}");
    assert!(["first", "stopped", "unclean"].contains(&start["detail"]["previous"].as_str().unwrap()), "{start}");
    // An export is oldest first, one JSON object per line, and logged.
    let export = http.get(format!("{base}/audit?format=ndjson&interface={name}")).bearer_auth(&auditor);
    let export = export.send().await.unwrap();
    assert_eq!(export.headers()["content-type"], "application/x-ndjson");
    let lines: Vec<serde_json::Value> =
        export.text().await.unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(lines.len() >= 5 && lines.windows(2).all(|w| w[0]["id"].as_i64() < w[1]["id"].as_i64()), "{lines:?}");
    let (_, exports) = get_as(&auditor, "/audit?action=audit.export&limit=1").await;
    assert_eq!(exports["entries"][0]["actor"], format!("{name}-auditor"));
    // The same from the server's command line, without a token.
    let (ok, out) = run(&["audit", "export", "--interface", &name, "--action", "message.dismiss"]);
    assert!(ok, "{out}");
    assert_eq!(out.lines().filter(|l| l.starts_with('{')).count(), 2, "{out}");
    let (_, cli) = get_as(&auditor, "/audit?action=audit.export&limit=1").await;
    assert_eq!((&cli["entries"][0]["via"], &cli["entries"][0]["actor_kind"]), (&"cli".into(), &"system".into()));

    let spec: serde_json::Value = http.get(format!("{base}/openapi.json")).send().await.unwrap().json().await.unwrap();
    for path in [
        "/messages/{id}/resend",
        "/messages/resend",
        "/messages/{id}/edit",
        "/messages/{id}/dismiss",
        "/audit",
        "/quarantine",
    ] {
        assert!(spec["paths"][path].is_object(), "{path} missing from the OpenAPI document");
    }
}

/// Every operation does what its `ACCESS` row says (ASVS 8.2.1): each one is called by the caller
/// just below what the row asks for, and must be refused: no credentials → 401; a viewer's token
/// for `operator` rows, and for `user` rows (a token isn't a person); an operator's for `admin`,
/// and, without the permission, for `audit`, `deploy` and `download`. Only refusals are asked
/// for, so a passing run changes nothing; a handler that forgets its check fails here (with
/// whatever it answered instead), and so does one that answers 404 or 400 before checking who
/// asks (which tells a stranger what exists).
#[tokio::test(flavor = "multi_thread")]
async fn every_operation_refuses_whoever_its_access_row_leaves_out() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let api = free_port();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("access-test-{nanos}");
    let dir = project(&[(
        format!("interfaces/{name}/interface.yaml").as_str(),
        format!("name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n", free_port()).as_str(),
    )]);
    let token = |role: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["token", "create", &format!("{name}-{role}"), "--role", role])
            .env("DUCTUS_DATABASE_URL", &db)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().next().unwrap().trim().to_string()
    };
    let _tokens = Tokens::new(["viewer", "operator"].map(|role| format!("{name}-{role}")));
    let (viewer, operator) = (token("viewer"), token("operator"));
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "the API never came up");

    let mut wrong = Vec::new();
    let mut asked = 0;
    for (method, path, access) in ductus_runtime::api::ACCESS {
        // Real names where the path has them (a 404 must not come first), a plausible id elsewhere.
        let url = format!("{base}{}", path.replace("{name}", &name).replace("{destination}", "files"))
            .replace("{id}", "1")
            .replace("{check}", "1");
        let below = match *access {
            "public" => continue,
            "signed" => vec![(None, 401)],
            "user" => vec![(None, 401), (Some(&viewer), 403)],
            "operator" => vec![(None, 401), (Some(&viewer), 403)],
            "admin" | "audit" | "deploy" | "download" => vec![(None, 401), (Some(&operator), 403)],
            other => panic!("{method} {path}: unknown access `{other}`"),
        };
        for (who, expected) in below {
            let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
            let mut request = http.request(method.clone(), &url);
            if method != reqwest::Method::GET && method != reqwest::Method::DELETE {
                request = request.json(&serde_json::json!({}));
            }
            if let Some(token) = who {
                request = request.bearer_auth(token);
            }
            let answer = request.send().await.unwrap();
            asked += 1;
            if answer.status().as_u16() != expected {
                let caller = if who.is_some() { "a token below it" } else { "nobody" };
                let status = answer.status();
                let body = answer.text().await.unwrap_or_default();
                wrong.push(format!("{method} {path} ({access}) by {caller}: {status} {body}"));
            }
        }
    }
    assert!(asked > 100, "only {asked} calls made: did ACCESS change shape?");
    assert!(wrong.is_empty(), "operations that don't refuse as their ACCESS row says:\n{}", wrong.join("\n"));
}

/// The web UI comes with the engine: any path outside `/api` is the app (its router shows the
/// page), with a CSP and the right caching. A browser signs in with a token and gets a session
/// cookie that stands in for it; changes made with the cookie need the `X-Ductus` header (so
/// other sites can't use someone's session); signing out or revoking the token ends it.
#[tokio::test(flavor = "multi_thread")]
async fn the_ui_is_served_and_a_browser_signs_in_with_a_session() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let api = free_port();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("session-test-{nanos}");
    let dir = project(&[(
        format!("interfaces/{name}/interface.yaml").as_str(),
        format!("name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n", free_port()).as_str(),
    )]);
    let run = |args: &[&str]| {
        let out =
            Command::new(env!("CARGO_BIN_EXE_ductus")).args(args).env("DUCTUS_DATABASE_URL", &db).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    // Revoked by the test itself (its session ends with it); this covers a failure before that.
    let _tokens = Tokens::new([format!("{name}-ops")]);
    let (ok, token) = run(&["token", "create", &format!("{name}-ops"), "--role", "operator"]);
    assert!(ok, "{token}");
    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let url = format!("http://127.0.0.1:{api}");
    let base = format!("{url}/api/v1");
    let http = reqwest::Client::new();
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "the API never came up");

    // The app, at every path its router knows (or doesn't: it shows "nothing here" itself).
    for path in ["/", "/interfaces/adt", "/messages/12"] {
        let page = http.get(format!("{url}{path}")).send().await.unwrap();
        assert_eq!(page.status(), 200, "{path}");
        let h = page.headers();
        assert!(h["content-type"].to_str().unwrap().starts_with("text/html"), "{path}");
        assert_eq!(h["cache-control"], "no-cache", "{path}: an upgrade must show at once");
        assert!(h["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"), "{path}");
        assert!(page.text().await.unwrap().contains("<title>Ductus</title>"), "{path}");
    }
    // A hashed file of another version is a 404, never HTML; unknown API paths answer in JSON.
    assert_eq!(http.get(format!("{url}/assets/index-gone.js")).send().await.unwrap().status(), 404);
    let missing = http.get(format!("{base}/nope")).send().await.unwrap();
    assert_eq!(missing.status(), 404);
    assert!(missing.text().await.unwrap().contains("\"error\""));
    assert_eq!(http.post(format!("{url}/interfaces")).send().await.unwrap().status(), 405);
    // axum's own refusals answer in JSON too (1.0.1): a method a path doesn't take, a body that
    // isn't JSON, JSON of the wrong shape.
    let wrong_method = http.put(format!("{base}/interfaces")).send().await.unwrap();
    assert_eq!(wrong_method.status(), 405);
    assert!(wrong_method.headers().contains_key("allow"), "{:?}", wrong_method.headers());
    let body: serde_json::Value = wrong_method.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("doesn't take PUT"), "{body}");
    let session = |body: &'static str, json: bool| {
        let request = http.post(format!("{base}/session")).header("X-Ductus", "1").body(body);
        (if json { request.header("content-type", "application/json") } else { request }).send()
    };
    for (body, json, status, says) in [
        ("{not json", true, 400, "Failed to parse"),
        ("{\"token\": 5}", true, 422, "invalid type"),
        ("{\"token\": \"x\"}", false, 415, "Content-Type"),
    ] {
        let refused = session(body, json).await.unwrap();
        assert_eq!(refused.status(), status, "{body}");
        assert!(refused.headers()["content-type"].to_str().unwrap().starts_with("application/json"), "{body}");
        let answer: serde_json::Value = refused.json().await.unwrap();
        assert!(answer["error"].as_str().unwrap().contains(says), "{body}: {answer}");
    }

    // Signing in: needs the header, and a live token.
    let sign_in = |token: &str, header: bool| {
        let request = http.post(format!("{base}/session")).json(&serde_json::json!({ "token": token }));
        (if header { request.header("X-Ductus", "1") } else { request }).send()
    };
    assert_eq!(sign_in(&token, false).await.unwrap().status(), 403);
    assert_eq!(sign_in("dux_wrong", true).await.unwrap().status(), 401);
    let signed_in = sign_in(&token, true).await.unwrap();
    assert_eq!(signed_in.status(), 200);
    let set_cookie = signed_in.headers()["set-cookie"].to_str().unwrap().to_string();
    for part in ["__Host-ductus_session=dus_", "HttpOnly", "Secure", "SameSite=Strict", "Path=/;", "Max-Age=6047"] {
        assert!(set_cookie.contains(part), "{part} missing from {set_cookie}");
    }
    // Every API answer, signed in or not, tells the browser not to keep, sniff, frame or run it.
    let refused = http.get(format!("{base}/interfaces")).send().await.unwrap();
    assert_eq!(refused.status(), 401);
    for answer in [&signed_in, &refused] {
        let h = answer.headers();
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h["cache-control"], "no-store");
        let csp = h["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("default-src 'none'") && csp.contains("sandbox"), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    }
    let me: serde_json::Value = signed_in.json().await.unwrap();
    assert_eq!((&me["name"], &me["role"]), (&format!("{name}-ops").into(), &"operator".into()), "{me}");
    assert!(me["ends_at"].is_string(), "{me}");
    let cookie = set_cookie.split(';').next().unwrap().to_string();

    // The cookie reads like the token; a change also needs the header.
    let get = |path: &str| http.get(format!("{base}{path}")).header("cookie", &cookie).send();
    let interfaces: serde_json::Value = get("/interfaces").await.unwrap().json().await.unwrap();
    assert!(interfaces.to_string().contains(&name), "{interfaces}");
    let pause = format!("{base}/interfaces/{name}/destinations/files/pause");
    let refused = http.post(&pause).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(refused.status(), 403);
    assert!(refused.text().await.unwrap().contains("X-Ductus"));
    let paused = http.post(&pause).header("cookie", &cookie).header("X-Ductus", "1").send().await.unwrap();
    assert_eq!(paused.status(), 200);
    http.delete(&pause).header("cookie", &cookie).header("X-Ductus", "1").send().await.unwrap();
    // Live updates take the cookie too (a browser's EventSource sends it).
    let events = get("/events").await.unwrap();
    assert_eq!(events.status(), 200);
    assert_eq!(events.headers()["content-type"], "text/event-stream");
    drop(events);

    // Signing out ends it at once, and has the browser drop what it cached; so does revoking the
    // token.
    let out = http.delete(format!("{base}/session")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(out.status(), 204);
    assert!(out.headers()["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
    assert_eq!(out.headers()["clear-site-data"], "\"cache\"");
    assert_eq!(get("/interfaces").await.unwrap().status(), 401);
    let again = sign_in(&token, true).await.unwrap();
    let cookie = again.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(http.get(format!("{base}/session")).header("cookie", &cookie).send().await.unwrap().status(), 200);
    // Signing in again from a browser that has a session ends that one (no session left behind).
    let request = http.post(format!("{base}/session")).header("X-Ductus", "1").header("cookie", &cookie);
    let third = request.json(&serde_json::json!({ "token": token })).send().await.unwrap();
    assert_eq!(third.status(), 200);
    assert_eq!(http.get(format!("{base}/session")).header("cookie", &cookie).send().await.unwrap().status(), 401);
    let cookie = third.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(http.get(format!("{base}/session")).header("cookie", &cookie).send().await.unwrap().status(), 200);
    run(&["token", "revoke", &format!("{name}-ops")]);
    let ended = http.get(format!("{base}/session")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(ended.status(), 401);
    assert!(ended.text().await.unwrap().contains("sign in again"));
}

/// RFC 4648 base32, as an authenticator app reads the key typed in (spaces ignored).
fn from_base32(text: &str) -> Vec<u8> {
    let (mut out, mut buffer, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        let value = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".find(c).expect("base32") as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push((buffer >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    out
}

/// A second factor where one is required (1.0.2), as the web UI does it: a person without one
/// signs in and can do nothing but set it up (with their password again, then a code from the
/// app), gets ten recovery codes once, and from then on signs in with the password and a code.
/// A code works once, wrong ones count towards the lockout, each recovery code works once, it
/// can't be removed where it's required, and an admin (on the API or the server's command line)
/// resets it. Without `DUCTUS_SECRET_KEY` it can't be set up, and says why.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_factor_is_set_up_and_asked_for_at_sign_in() {
    use ductus_core::totp;
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let api = free_port();
    let people = TestUsers::new(&db);
    let admin = people.name("test-user-cli-2fa");
    let dir = project(&[
        ("ductus.yaml", "auth: { second_factor: required, lockout: { attempts: 3 } }\n"),
        (
            "interfaces/codes/interface.yaml",
            format!("name: codes\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n", free_port()).as_str(),
        ),
    ]);
    let root = dir.path().to_string_lossy().to_string();
    let sealing = ductus_core::secrets::generate_key();
    let run = |args: &[&str], stdin: Option<&str>| {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(args)
            .env("DUCTUS_DATABASE_URL", &db)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text.trim().to_string())
    };
    let (ok, out) = run(
        &["user", "create", &admin, "--role", "admin", "--password-stdin", "--root", &root],
        Some("tulip river lantern\n"),
    );
    assert!(ok, "{out}");
    let (ok, out) = run(&["user", "reset-second-factor", &admin, "--root", &root], None);
    assert!(!ok && out.contains("has no second factor"), "{out}");

    let engine = |api: u16, key: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command
            .args(["run", "--root", &root, "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env_remove("DUCTUS_SECRET_KEY")
            .stdout(std::process::Stdio::null());
        if let Some(key) = key {
            command.env("DUCTUS_SECRET_KEY", key);
        }
        Child(command.spawn().unwrap())
    };
    let http = reqwest::Client::new();
    let up = |base: String| {
        let http = http.clone();
        async move {
            for _ in 0..100 {
                if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            panic!("the API never came up");
        }
    };
    let sign_in = |base: &str, body: serde_json::Value| {
        http.post(format!("{base}/session")).header("X-Ductus", "1").json(&body).send()
    };
    let cookie_of =
        |r: &reqwest::Response| r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let call = |method: reqwest::Method, base: &str, cookie: &str, path: &str, body: Option<serde_json::Value>| {
        let mut r = http.request(method, format!("{base}{path}")).header("cookie", cookie).header("X-Ductus", "1");
        if let Some(b) = body {
            r = r.json(&b);
        }
        r.send()
    };
    use reqwest::Method as M;
    let password = serde_json::json!({ "username": admin, "password": "tulip river lantern" });
    let with_code =
        |code: &str| serde_json::json!({ "username": admin, "password": "tulip river lantern", "code": code });

    // Without DUCTUS_SECRET_KEY: signed in, told to set one up, and told why it can't be.
    {
        let base = format!("http://127.0.0.1:{api}/api/v1");
        let _engine = engine(api, None);
        up(base.clone()).await;
        let signed = sign_in(&base, password.clone()).await.unwrap();
        assert_eq!(signed.status(), 200);
        let cookie = cookie_of(&signed);
        let me: serde_json::Value = signed.json().await.unwrap();
        assert_eq!(me["second_factor_required"], true, "{me}");
        let state: serde_json::Value =
            call(M::GET, &base, &cookie, "/me/second-factor", None).await.unwrap().json().await.unwrap();
        assert!(state["unavailable"].as_str().unwrap().contains("DUCTUS_SECRET_KEY"), "{state}");
        let refused = call(
            M::POST,
            &base,
            &cookie,
            "/me/second-factor",
            Some(serde_json::json!({"password": "tulip river lantern"})),
        )
        .await
        .unwrap();
        assert_eq!(refused.status(), 409);
        assert!(refused.text().await.unwrap().contains("ductus secret init"));
    }

    let api = free_port();
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let _engine = engine(api, Some(&sealing));
    up(base.clone()).await;
    let signed = sign_in(&base, password.clone()).await.unwrap();
    assert_eq!(signed.status(), 200);
    let cookie = cookie_of(&signed);

    // Nothing but setting it up works.
    let blocked = call(M::GET, &base, &cookie, "/interfaces", None).await.unwrap();
    assert_eq!(blocked.status(), 403);
    assert!(blocked.text().await.unwrap().contains("second_factor_setup_required"));
    assert_eq!(call(M::GET, &base, &cookie, "/session", None).await.unwrap().status(), 200);
    let wrong_password =
        call(M::POST, &base, &cookie, "/me/second-factor", Some(serde_json::json!({"password": "nope"})))
            .await
            .unwrap();
    assert_eq!(wrong_password.status(), 400);
    let enrolment: serde_json::Value = call(
        M::POST,
        &base,
        &cookie,
        "/me/second-factor",
        Some(serde_json::json!({"password": "tulip river lantern"})),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(enrolment["qr_svg"].as_str().unwrap().starts_with("<?xml"), "{enrolment}");
    assert!(enrolment["uri"].as_str().unwrap().starts_with("otpauth://totp/Ductus%20"), "{enrolment}");
    let key = from_base32(enrolment["key"].as_str().unwrap());
    assert_eq!(key.len(), 20);
    let now = || totp::step_of(chrono::Utc::now().timestamp());
    let bad = call(M::POST, &base, &cookie, "/me/second-factor/confirm", Some(serde_json::json!({"code": "000000"})))
        .await
        .unwrap();
    assert_eq!(bad.status(), 400, "a wrong code confirms nothing");
    let confirmed_at = now();
    let recovery: serde_json::Value = call(
        M::POST,
        &base,
        &cookie,
        "/me/second-factor/confirm",
        Some(serde_json::json!({"code": totp::code(&key, confirmed_at)})),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    let recovery: Vec<String> =
        recovery["codes"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().to_string()).collect();
    assert_eq!(recovery.len(), 10);
    assert_eq!(call(M::GET, &base, &cookie, "/interfaces", None).await.unwrap().status(), 200, "set up: all works");
    let state: serde_json::Value =
        call(M::GET, &base, &cookie, "/me/second-factor", None).await.unwrap().json().await.unwrap();
    assert_eq!((&state["recovery_codes_left"], &state["required"]), (&10.into(), &true.into()), "{state}");
    let removal = call(
        M::DELETE,
        &base,
        &cookie,
        "/me/second-factor",
        Some(serde_json::json!({"password": "tulip river lantern"})),
    )
    .await
    .unwrap();
    assert_eq!(removal.status(), 403, "required here: only an admin resets it");

    // Sign-in now asks for the code; the password alone isn't enough.
    let asked = sign_in(&base, password.clone()).await.unwrap();
    assert_eq!(asked.status(), 401);
    assert!(asked.text().await.unwrap().starts_with(r#"{"error":"second_factor_required"#));
    let next = totp::code(&key, confirmed_at + 1);
    let signed = sign_in(&base, with_code(&next)).await.unwrap();
    assert_eq!(signed.status(), 200, "the next step's code");
    let cookie = cookie_of(&signed);
    let again = sign_in(&base, with_code(&next)).await.unwrap();
    assert_eq!(again.status(), 401);
    assert!(again.text().await.unwrap().contains("used already"), "a code works once");

    // A recovery code works once (any case, with or without its dash); the sign-in clears the
    // count of wrong ones.
    let first = recovery[0].to_uppercase().replace('-', "");
    assert_eq!(sign_in(&base, with_code(&first)).await.unwrap().status(), 200);
    assert_eq!(sign_in(&base, with_code(&recovery[0])).await.unwrap().status(), 401, "used");
    // Wrong codes count like wrong passwords: the third locks the account, even for a right code.
    assert_eq!(sign_in(&base, with_code("not-a-code")).await.unwrap().status(), 401);
    assert_eq!(sign_in(&base, with_code("000000")).await.unwrap().status(), 401);
    let locked = sign_in(&base, with_code(&recovery[1])).await.unwrap();
    assert_eq!(locked.status(), 429, "locked");
    assert!(locked.text().await.unwrap().contains("wrong passwords or codes"));
    let (ok, out) = run(&["user", "unlock", &admin], None);
    assert!(ok, "{out}");
    assert_eq!(sign_in(&base, with_code(&recovery[1])).await.unwrap().status(), 200);

    // New recovery codes replace the old.
    let fresh: serde_json::Value = call(
        M::POST,
        &base,
        &cookie,
        "/me/second-factor/recovery-codes",
        Some(serde_json::json!({"password": "tulip river lantern"})),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(fresh["codes"].as_array().unwrap().len(), 10);
    assert_eq!(sign_in(&base, with_code(&recovery[2])).await.unwrap().status(), 401, "the old ones stopped");

    // An admin resets someone's on the API; the server's command line resets the admin's own.
    let other = people.name("test-user-cli-2fb");
    let (ok, out) = run(
        &["user", "create", &other, "--role", "viewer", "--password-stdin", "--root", &root],
        Some("orchid canal pebble\n"),
    );
    assert!(ok, "{out}");
    let other_id = call(M::GET, &base, &cookie, &format!("/users?q={other}"), None)
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap()["users"][0]["id"]
        .as_i64()
        .unwrap();
    let none = call(M::DELETE, &base, &cookie, &format!("/users/{other_id}/second-factor"), None).await.unwrap();
    assert_eq!(none.status(), 404, "nothing to reset");
    let (ok, out) = run(&["user", "list"], None);
    assert!(ok && out.lines().any(|l| l.starts_with(&admin) && l.contains("second factor")), "{out}");
    let (ok, out) = run(&["user", "reset-second-factor", &admin, "--root", &root], None);
    assert!(ok && out.contains("leads them to set it up again"), "{out}");
    let signed = sign_in(&base, password.clone()).await.unwrap();
    assert_eq!(signed.status(), 200, "the password alone again");
    assert_eq!(signed.json::<serde_json::Value>().await.unwrap()["second_factor_required"], true);

    // Each change is in the audit log.
    let (ok, out) = run(&["audit", "export", "--actor", &admin], None);
    assert!(ok, "{out}");
    for action in ["second_factor.enrol", "second_factor.recovery_codes", "session.failed"] {
        assert!(out.contains(action), "no {action} in\n{out}");
    }
    let (ok, out) = run(&["audit", "export", "--action", "user.reset_second_factor"], None);
    assert!(ok && out.contains(&admin), "{out}");
    people.forget().await.unwrap();
}

/// People sign in with a username and password: wrong ones are refused the same way whoever
/// they name, too many lock the account until an admin unlocks it, a password an admin chose has
/// to be changed before anything else works, users make tokens that never go above them,
/// appearance is kept per user, and disabling a user ends their sessions.
#[tokio::test(flavor = "multi_thread")]
async fn people_sign_in_with_passwords_and_are_kept_in_check() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let api = free_port();
    // Declared before the engine, so a failed run drops it after the engine has stopped.
    let people = TestUsers::new(&db);
    let admin = people.name("test-user-cli");
    let dir = project(&[(
        "interfaces/people/interface.yaml",
        format!("name: people\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n", free_port()).as_str(),
    )]);
    let root = dir.path().to_string_lossy().to_string();
    let run = |args: &[&str], stdin: Option<&str>| {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(args)
            .env("DUCTUS_DATABASE_URL", &db)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text.trim().to_string())
    };

    // The first admin is made on the server, with a password the policy accepts.
    let (ok, out) =
        run(&["user", "create", &admin, "--role", "admin", "--password-stdin", "--root", &root], Some("short\n"));
    assert!(!ok && out.contains("at least 12"), "{out}");
    let (ok, out) = run(
        &["user", "create", &admin, "--role", "admin", "--email", "a@example.org", "--password-stdin", "--root", &root],
        Some("tulip river lantern\n"),
    );
    assert!(ok, "{out}");
    let (ok, out) = run(
        &["user", "create", &admin.to_uppercase(), "--password-stdin", "--root", &root],
        Some("tulip river lantern\n"),
    );
    assert!(!ok && out.contains("already a user"), "names ignore case: {out}");
    let (ok, out) = run(&["user", "list"], None);
    assert!(ok && out.contains(&admin) && out.contains("admin"), "{out}");

    let _engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &root, "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{api}/api/v1");
    let http = reqwest::Client::new();
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/health")).send().await.is_ok_and(|r| r.status().is_success()) {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "the API never came up");

    let sign_in =
        |body: serde_json::Value| http.post(format!("{base}/session")).header("X-Ductus", "1").json(&body).send();
    let password = |user: &str, password: &str| sign_in(serde_json::json!({ "username": user, "password": password }));
    let cookie_of =
        |r: &reqwest::Response| r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let call = |method: reqwest::Method, cookie: &str, path: &str, body: Option<serde_json::Value>| {
        let mut r = http.request(method, format!("{base}{path}")).header("cookie", cookie).header("X-Ductus", "1");
        if let Some(b) = body {
            r = r.json(&b);
        }
        r.send()
    };
    use reqwest::Method as M;

    // Wrong passwords: the same answer for a real name and one nobody has.
    let wrong = password(&admin, "not the password").await.unwrap();
    assert_eq!(wrong.status(), 401);
    let wrong = wrong.text().await.unwrap();
    let nobody = password("nobody-has-this-name", "not the password").await.unwrap();
    assert_eq!(nobody.status(), 401);
    assert_eq!(nobody.text().await.unwrap(), wrong, "no hint which names exist");
    assert_eq!(sign_in(serde_json::json!({})).await.unwrap().status(), 400);

    let ok = password(&admin.to_uppercase(), "tulip river lantern").await.unwrap();
    assert_eq!(ok.status(), 200, "usernames ignore case");
    let cookie = cookie_of(&ok);
    let me: serde_json::Value = ok.json().await.unwrap();
    assert_eq!(
        (&me["kind"], &me["name"], &me["role"]),
        (&"user".into(), &admin.clone().into(), &"admin".into()),
        "{me}"
    );
    assert_eq!(
        me["permissions"],
        serde_json::json!(["payloads", "audit", "deploy", "download"]),
        "admins have them all"
    );
    assert_eq!(me["must_change_password"], false);

    // An admin makes a viewer with a temporary password; the viewer can do nothing until they change it.
    let viewer = people.name("test-user-cli-v");
    let bad = call(M::POST, &cookie, "/users", Some(serde_json::json!({"username": viewer, "password": "weak"})))
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let made: serde_json::Value = call(
        M::POST,
        &cookie,
        "/users",
        Some(serde_json::json!({"username": viewer, "display_name": "Vi Ewer", "email": "v@example.org", "password": "temporary pass phrase"})),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!((&made["role"], &made["must_change_password"]), (&"viewer".into(), &true.into()), "{made}");
    let viewer_id = made["id"].as_i64().unwrap();

    let signed = password(&viewer, "temporary pass phrase").await.unwrap();
    assert_eq!(signed.status(), 200);
    let vcookie = cookie_of(&signed);
    assert_eq!(signed.json::<serde_json::Value>().await.unwrap()["must_change_password"], true);
    let blocked = call(M::GET, &vcookie, "/interfaces", None).await.unwrap();
    assert_eq!(blocked.status(), 403);
    assert!(blocked.text().await.unwrap().contains("password_change_required"));
    assert_eq!(call(M::GET, &vcookie, "/session", None).await.unwrap().status(), 200, "who am I still works");
    let change = |current: &str, new: &str| {
        call(M::POST, &vcookie, "/me/password", Some(serde_json::json!({"current": current, "new": new})))
    };
    assert_eq!(change("wrong current", "a brand new phrase").await.unwrap().status(), 400);
    let weak = change("temporary pass phrase", "short").await.unwrap();
    assert_eq!(weak.status(), 400);
    assert!(weak.text().await.unwrap().contains("at least 12"));
    assert_eq!(change("temporary pass phrase", "a brand new phrase").await.unwrap().status(), 204);
    assert_eq!(call(M::GET, &vcookie, "/interfaces", None).await.unwrap().status(), 200, "now it works");

    // What a viewer may not do.
    assert_eq!(call(M::GET, &vcookie, "/users", None).await.unwrap().status(), 403);
    assert_eq!(
        call(M::POST, &vcookie, "/interfaces/people/destinations/files/pause", None).await.unwrap().status(),
        403
    );

    // Their own tokens never go above them.
    let too_high = call(M::POST, &vcookie, "/me/tokens", Some(serde_json::json!({"name": "ci", "role": "operator"})))
        .await
        .unwrap();
    assert_eq!(too_high.status(), 400);
    let no_perm =
        call(M::POST, &vcookie, "/me/tokens", Some(serde_json::json!({"name": "ci", "permissions": ["payloads"]})))
            .await
            .unwrap();
    assert_eq!(no_perm.status(), 400, "a viewer without payloads can't hand it to a token");
    let token: serde_json::Value = call(M::POST, &vcookie, "/me/tokens", Some(serde_json::json!({"name": "ci"})))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(token["token"]["name"], format!("{viewer}/ci"), "{token}");
    assert_eq!(token["token"]["owner"], viewer.as_str());
    let secret = token["secret"].as_str().unwrap().to_string();
    let with_token = http.get(format!("{base}/interfaces")).bearer_auth(&secret).send().await.unwrap();
    assert_eq!(with_token.status(), 200);

    // Appearance follows the user.
    let fresh: serde_json::Value = call(M::GET, &vcookie, "/me/settings", None).await.unwrap().json().await.unwrap();
    assert_eq!((&fresh["theme"], &fresh["saved"]), (&"system".into(), &false.into()), "{fresh}");
    let colors = serde_json::json!({"colors": {"accent": "#112233"}, "scheme": "dark"});
    let saved = call(M::PUT, &vcookie, "/me/settings", Some(serde_json::json!({"theme": "custom", "colors": colors})))
        .await
        .unwrap();
    assert_eq!(saved.status(), 200);
    assert_eq!(
        call(M::PUT, &vcookie, "/me/settings", Some(serde_json::json!({"theme": "neon"}))).await.unwrap().status(),
        400
    );
    let again: serde_json::Value =
        call(M::GET, &cookie_of(&password(&viewer, "a brand new phrase").await.unwrap()), "/me/settings", None)
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    assert_eq!(
        (&again["theme"], &again["colors"], &again["saved"]),
        (&"custom".into(), &colors, &true.into()),
        "{again}"
    );
    // Tokens have no account to keep settings on.
    let tokens_me = http.get(format!("{base}/me/settings")).bearer_auth(&secret).send().await.unwrap();
    assert_eq!(tokens_me.status(), 403);

    // Too many wrong passwords lock the account, and an admin unlocks it.
    for _ in 0..5 {
        password(&viewer, "guess guess guess").await.unwrap();
    }
    let locked = password(&viewer, "a brand new phrase").await.unwrap();
    assert_eq!(locked.status(), 429, "even the right password waits");
    assert!(locked.text().await.unwrap().contains("try again in"));
    let listed: serde_json::Value =
        call(M::GET, &cookie, &format!("/users?q={viewer}"), None).await.unwrap().json().await.unwrap();
    let row = listed["users"].as_array().unwrap().iter().find(|u| u["username"] == viewer.as_str()).unwrap();
    assert!(row["locked_until"].is_string(), "{row}");
    assert_eq!(call(M::POST, &cookie, &format!("/users/{viewer_id}/unlock"), None).await.unwrap().status(), 204);
    let back = password(&viewer, "a brand new phrase").await.unwrap();
    assert_eq!(back.status(), 200);
    let vcookie = cookie_of(&back);

    // Disabling ends sessions and stops their tokens; they can't sign in; enabling brings them back.
    let off = call(M::PATCH, &cookie, &format!("/users/{viewer_id}"), Some(serde_json::json!({"disabled": true})))
        .await
        .unwrap();
    assert_eq!(off.status(), 200);
    assert_eq!(call(M::GET, &vcookie, "/interfaces", None).await.unwrap().status(), 401);
    assert_eq!(http.get(format!("{base}/interfaces")).bearer_auth(&secret).send().await.unwrap().status(), 401);
    assert_eq!(password(&viewer, "a brand new phrase").await.unwrap().status(), 401);
    call(M::PATCH, &cookie, &format!("/users/{viewer_id}"), Some(serde_json::json!({"disabled": false})))
        .await
        .unwrap();
    assert_eq!(password(&viewer, "a brand new phrase").await.unwrap().status(), 200);

    // Sessions: list, and sign out everywhere else.
    let second = cookie_of(&password(&admin, "tulip river lantern").await.unwrap());
    let sessions: serde_json::Value = call(M::GET, &cookie, "/me/sessions", None).await.unwrap().json().await.unwrap();
    assert!(sessions["total"].as_u64().unwrap() >= 2, "{sessions}");
    let sessions = sessions["sessions"].as_array().unwrap();
    assert_eq!(sessions.iter().filter(|s| s["current"] == true).count(), 1);
    assert_eq!(sessions[0]["current"], true, "this one first: {sessions:?}");
    assert_eq!(call(M::DELETE, &cookie, "/me/sessions", None).await.unwrap().status(), 204);
    assert_eq!(call(M::GET, &second, "/interfaces", None).await.unwrap().status(), 401, "the other one ended");
    assert_eq!(call(M::GET, &cookie, "/interfaces", None).await.unwrap().status(), 200, "this one stays");

    // The audit log: admins read it (viewers don't), and it has all of the above.
    let audit = async |cookie: &str, query: &str| -> serde_json::Value {
        let r = call(M::GET, cookie, &format!("/audit?{query}&limit=100"), None).await.unwrap();
        assert_eq!(r.status(), 200, "{query}");
        r.json::<serde_json::Value>().await.unwrap()["entries"].clone()
    };
    let rows = |entries: &serde_json::Value| entries.as_array().unwrap().clone();
    let vcookie = cookie_of(&password(&viewer, "a brand new phrase").await.unwrap());
    assert_eq!(call(M::GET, &vcookie, "/audit", None).await.unwrap().status(), 403, "a viewer can't read the log");
    let failed = rows(&audit(&cookie, &format!("action=session.failed&actor={viewer}")).await);
    assert!(failed.len() >= 5, "{failed:?}");
    assert!(failed.iter().any(|e| e["detail"]["locked"] == true), "the fifth wrong password locked it");
    assert!(failed.iter().all(|e| e["outcome"] == "failed" && e["via"] == "session" && e["ip"] == "127.0.0.1"));
    let everything = audit(&cookie, "action=session").await;
    let anonymous: Vec<_> = rows(&everything).into_iter().filter(|e| e["actor_kind"] == "anonymous").collect();
    assert!(!anonymous.is_empty() && anonymous.iter().all(|e| e["actor"] == "(unknown username)"));
    assert!(!everything.to_string().contains("nobody-has-this-name"), "what a stranger typed isn't kept");
    let made = rows(&audit(&cookie, "action=user.create").await);
    let first = made.iter().find(|e| e["subject"] == admin.as_str()).expect("the first admin");
    assert_eq!((&first["via"], &first["actor_kind"]), (&"cli".into(), &"system".into()), "made at the command line");
    let viewer_made = made.iter().find(|e| e["subject"] == viewer.as_str()).expect("the viewer");
    assert_eq!((&viewer_made["actor"], &viewer_made["via"]), (&admin.clone().into(), &"session".into()));
    for action in ["user.disable", "user.unlock", "user.update"] {
        let found = rows(&audit(&cookie, &format!("action={action}")).await);
        assert!(found.iter().any(|e| e["subject"] == viewer.as_str() && e["actor"] == admin.as_str()), "{action}");
    }
    let tokens = rows(&audit(&cookie, "action=token.create").await);
    assert!(tokens.iter().any(|e| e["subject"] == format!("{viewer}/ci") && e["actor"] == viewer.as_str()));
    let passwords = rows(&audit(&cookie, &format!("actor={viewer}&action=password")).await);
    assert!(passwords.iter().any(|e| e["action"] == "password.change"), "{passwords:?}");
    // Everyone sees their own activity, and only that.
    let mine: serde_json::Value = call(M::GET, &vcookie, "/me/activity", None).await.unwrap().json().await.unwrap();
    let mine = rows(&mine["entries"]);
    assert!(mine.iter().any(|e| e["action"] == "password.change"));
    assert!(mine.iter().all(|e| e["actor"] == viewer.as_str() || e["actor"].as_str().unwrap().starts_with(&viewer)));
    assert!(mine.iter().any(|e| e["action"] == "token.create"), "their token's creation is theirs");

    // A token can't be an account, and `auth.token_sign_in` isn't touched here.
    let bearer_me = http.get(format!("{base}/me")).bearer_auth(&secret).send().await.unwrap();
    assert!(bearer_me.status().is_client_error());
    drop(_engine);
    people.forget().await.unwrap();
}

const DOCS_SCHEMA: &str = r#"
fields:
  data_classification: { type: enum, values: [PHI, Internal, Public], required: true, label: Data classification }
  baa_signed: { type: enum, values: ["yes", "no", n/a], required: true, applies_to: [interface, resource] }
  go_live: { type: date }
  runbook: { type: url, applies_to: [interface, destination] }
"#;

/// `ductus validate` reads `alerts:` with each environment's values and says what is wrong or
/// won't reach anyone; `ductus alerts test` sends a test notification without an engine (here to
/// `ductus sink --http`).
#[test]
fn validate_checks_alerts_and_a_channel_can_be_tested() {
    let dir = hospital();
    let root = dir.path();
    let port = free_port();
    std::fs::create_dir_all(root.join("environments")).unwrap();
    std::fs::write(root.join("environments/dev.yaml"), "variables: {}\n").unwrap();
    std::fs::write(root.join("environments/prod.yaml"), format!("variables:\n  HOOK: http://127.0.0.1:{port}/chat\n"))
        .unwrap();
    let settings = |smtp: &str| {
        format!(
            "alerts:\n{smtp}  channels:\n    chat: {{ webhook: {{ url: \"${{HOOK}}\", format: teams }} }}\n  rules:\n    - {{ when: [error, stalled], severity: critical, to: [chat, owner] }}\nowners:\n  Lab team: {{ email: lab@hospital.example }}\n"
        )
    };
    std::fs::write(root.join("ductus.yaml"), settings("")).unwrap();
    let (ok, out) = ductus(root, &["validate", "--env", "prod"]);
    assert!(!ok && out.contains("✗ in ductus.yaml: alerts: email channels and `owner` need `smtp:`"), "{out}");

    std::fs::write(
        root.join("ductus.yaml"),
        settings("  smtp: { host: smtp.hospital.example, from: ductus@hospital.example }\n"),
    )
    .unwrap();
    let (ok, out) = ductus(root, &["validate", "--env", "dev"]);
    assert!(!ok && out.contains("missing in environment `dev`: HOOK"), "{out}");
    let (ok, out) = ductus(root, &["validate", "--env", "prod"]);
    assert!(ok, "{out}");
    assert!(out.contains("✓ alerts: 1 channel(s), 1 rule(s)"), "{out}");
    assert!(out.contains("⚠ alerts: no rule names behind, stopped, silent, missed"), "{out}");
    // Without a database it can only say the text isn't a team or an address; with one (check.sh
    // and CI set it) it's matched to the accounts, as `ductus owners` does.
    let said = if std::env::var("DUCTUS_DATABASE_URL").is_ok_and(|u| !u.trim().is_empty()) {
        "⚠ owner `Integration team`: not an account, a team in `owners:` or an email address: write their email"
    } else {
        "⚠ owner `Integration team`: not in `owners:`"
    };
    assert!(out.contains(said), "{out}");
    assert!(!out.contains("owner `Lab team`"), "it is in `owners:`: {out}");

    edit(&root.join("interfaces/results/interface.yaml"), "source:", "alert: { to: [pager] }\nsource:");
    let (ok, out) = ductus(root, &["validate", "--env", "prod"]);
    assert!(!ok && out.contains("✗ results: alert.to names `pager`, but alerts.channels has no such channel"), "{out}");

    // A test notification, straight from ductus.yaml.
    let requests = root.join("requests");
    let sink = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["sink", "--http", &port.to_string(), "--dir"])
        .arg(&requests)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _sink = Child(sink);
    let (ok, out) = ductus(root, &["alerts", "test", "nope", "--env", "prod"]);
    assert!(!ok && out.contains("no channel named `nope` (defined: chat)"), "{out}");
    let mut sent = (false, String::new());
    for _ in 0..50 {
        sent = ductus(root, &["alerts", "test", "chat", "--env", "prod"]);
        if sent.0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100)); // the sink is starting
    }
    assert!(sent.0 && sent.1.contains("sent a test notification to `chat`"), "{}", sent.1);
    let request = std::fs::read_to_string(requests.join("request-1.txt")).unwrap();
    assert!(request.starts_with("POST /chat"), "{request}");
    assert!(request.contains("AdaptiveCard") && request.contains("[Ductus prod] test notification"), "{request}");
}

fn edit(path: &std::path::Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from} not in {}", path.display());
    std::fs::write(path, text.replacen(from, to, 1)).unwrap();
}

#[test]
fn validate_checks_company_defined_fields_and_docs_lists_them() {
    let dir = hospital();
    let root = dir.path();
    let (ok, out) = ductus(root, &["validate"]);
    assert!(ok, "no schema, no values: nothing to say: {out}");
    let (ok, out) = ductus(root, &["docs"]);
    assert!(ok && out.contains("no fields are declared"), "{out}");

    // A value with no schema is undeclared.
    edit(&root.join("interfaces/adt-in/interface.yaml"), "source:", "custom: { go_live: 2026-10-13 }\nsource:");
    let (ok, out) = ductus(root, &["validate"]);
    assert!(!ok && out.contains("✗ adt-in: custom.go_live isn't declared in docs-schema.yaml"), "{out}");

    // With the schema: required fields are missing everywhere they apply.
    std::fs::write(root.join("docs-schema.yaml"), DOCS_SCHEMA).unwrap();
    let (ok, out) = ductus(root, &["validate"]);
    assert!(!ok, "{out}");
    for line in [
        "✗ adt-in: custom.data_classification is required (one of: PHI, Internal, Public)",
        "✗ adt-in: custom.baa_signed is required (one of: yes, no, n/a)",
        "✗ results: custom.baa_signed is required (one of: yes, no, n/a)",
        "✗ resources.yaml api empi: custom.baa_signed is required (one of: yes, no, n/a)",
        "✗ resources.yaml sftp server quest: custom.baa_signed is required",
    ] {
        assert!(out.contains(line), "{line}\n{out}");
    }
    assert!(!out.contains("adt-in.receiver: custom.baa"), "a destination isn't asked for interface fields: {out}");

    // Wrong values say what's allowed; typos get a hint; fields stay where they apply.
    let adt = root.join("interfaces/adt-in/interface.yaml");
    edit(
        &adt,
        "custom: { go_live: 2026-10-13 }",
        "custom: { data_classification: phi, baa_signed: \"yes\", go_live: 13/10/2026, runbok: \"https://w/x\" }",
    );
    edit(
        &adt,
        "destinations: { receiver: { mllp: { host: 10.50.0.7, port: 6662 } } }",
        "destinations: { receiver: { mllp: { host: 10.50.0.7, port: 6662 }, custom: { go_live: 2026-10-13, runbook: wiki } } }",
    );
    let (ok, out) = ductus(root, &["validate"]);
    assert!(!ok, "{out}");
    for line in [
        "✗ adt-in: custom.data_classification is `phi`; allowed: PHI, Internal, Public (case matters: write `PHI`)",
        "✗ adt-in: custom.go_live `13/10/2026` isn't a date; write it as 2026-10-13",
        "✗ adt-in: custom.runbok isn't declared in docs-schema.yaml (did you mean `runbook`?)",
        "✗ adt-in.receiver: custom.go_live doesn't apply to a destination (it applies to: interface)",
        "✗ adt-in.receiver: custom.runbook `wiki` isn't an http(s) address",
    ] {
        assert!(out.contains(line), "{line}\n{out}");
    }

    // Fix everything: validate passes, `docs` shows the values, --missing is quiet.
    edit(
        &adt,
        "custom: { data_classification: phi, baa_signed: \"yes\", go_live: 13/10/2026, runbok: \"https://w/x\" }",
        "custom: { data_classification: PHI, baa_signed: \"yes\", go_live: 2026-10-13, runbook: \"https://w/x\" }",
    );
    edit(&adt, "custom: { go_live: 2026-10-13, runbook: wiki }", "custom: { runbook: \"https://w/mllp\" }");
    edit(
        &root.join("interfaces/results/interface.yaml"),
        "source:",
        "custom: { data_classification: Internal, baa_signed: n/a }\nsource:",
    );
    let resources = root.join("resources.yaml");
    edit(
        &resources,
        "application: EMPI, vendor: Rhapsody }",
        "application: EMPI, vendor: Rhapsody, custom: { baa_signed: \"yes\" } }",
    );
    edit(&resources, "vendor: Experian }", "vendor: Experian, custom: { baa_signed: \"no\" } }");
    edit(&resources, "vendor: Quest }", "vendor: Quest, custom: { baa_signed: \"yes\" } }");
    edit(&resources, "vendor: Epic Systems } }", "vendor: Epic Systems, custom: { baa_signed: \"yes\" } } }");
    let (ok, out) = ductus(root, &["validate"]);
    assert!(ok && !out.contains("custom."), "{out}");

    let (ok, out) = ductus(root, &["docs"]);
    assert!(ok, "{out}");
    assert!(out.contains("adt-in (interface)") && out.contains("Data classification  PHI"), "{out}");
    assert!(
        out.contains("go_live                2026-10-13") || out.contains("go_live              2026-10-13"),
        "{out}"
    );
    assert!(out.contains("results (interface)") && out.contains("go_live") && out.contains("–"), "{out}");
    let (ok, out) = ductus(root, &["docs", "--missing"]);
    assert!(ok && out.contains("every required field has a value"), "{out}");

    // --missing lists what's not there and exits 1; --json is for scripts.
    edit(&root.join("interfaces/results/interface.yaml"), "baa_signed: n/a", "baa_signed: ' '");
    let (ok, out) = ductus(root, &["docs", "--missing"]);
    assert!(
        !ok && out.contains("results (interface)") && out.contains("⚠ missing") && !out.contains("adt-in"),
        "{out}"
    );
    // `--limit`: the first entries, how many more, and the exit code still over all of them.
    let (ok, out) = ductus(root, &["docs", "--limit", "1"]);
    assert!(!ok && out.matches(" (interface)").count() == 1 && out.contains("more entries (--limit 0"), "{out}");
    let (ok, out) = ductus(root, &["docs", "--json"]);
    assert!(!ok);
    let rows: serde_json::Value = parse_json(&out);
    let results = rows.as_array().unwrap().iter().find(|r| r["name"] == "results").unwrap();
    assert_eq!(results["missing"], serde_json::json!(["baa_signed"]));
    assert_eq!(results["custom"]["data_classification"], "Internal");

    // A broken schema is reported by name.
    std::fs::write(root.join("docs-schema.yaml"), "fields: { owner: { type: text } }").unwrap();
    let (ok, out) = ductus(root, &["validate"]);
    assert!(!ok && out.contains("✗ docs-schema.yaml:") && out.contains("ductus already uses that name"), "{out}");
}

/// TLS on listeners: `ductus cert self-signed` makes a pair, validate reads it, a key that isn't
/// the certificate's stops the start before the database, and with a database the MLLP listener
/// takes only TLS and the API answers over HTTPS (with HSTS).
#[tokio::test(flavor = "multi_thread")]
async fn listeners_speak_tls_with_the_certificates_resources_yaml_names() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("tls-test-{nanos}");
    let (mllp, http, api) = (free_port(), free_port(), free_port());
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp}, tls: {{ certificate: engine }} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
    );
    let orders = format!(
        "name: {name}-orders\nsource: {{ http: {{ host: 127.0.0.1, port: {http}, path: /orders, tls: {{ certificate: engine }} }} }}\nformat: json\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
    );
    let dir = project(&[
        (format!("interfaces/{name}/interface.yaml").as_str(), config.as_str()),
        (format!("interfaces/{name}-orders/interface.yaml").as_str(), orders.as_str()),
        (
            "resources.yaml",
            "certificates:\n  engine: { certificate_file: tls/engine.pem, key_file: tls/engine.key, owner: Infrastructure }\n",
        ),
        ("ductus.yaml", "api: { tls: { certificate: engine } }\n"),
    ]);
    let root = dir.path();
    let (ok, out) = ductus(root, &["cert", "self-signed", "tls/engine", "--name", "localhost", "--name", "127.0.0.1"]);
    assert!(ok && out.contains("certificate_file: tls/engine.pem"), "{out}");
    let (ok, out) = ductus(root, &["cert", "self-signed", "tls/engine", "--name", "localhost"]);
    assert!(!ok && out.contains("exists already"), "never overwrites: {out}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join("tls/engine.key")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the key is readable by its owner only");
    }

    let (ok, out) = without_a_database(root, &["validate"]);
    assert!(ok && out.contains("✓ certificate `engine`: CN=localhost (localhost, 127.0.0.1), expires"), "{out}");
    edit(&root.join("ductus.yaml"), "certificate: engine", "certificate: nope");
    let (ok, out) = without_a_database(root, &["validate"]);
    assert!(!ok && out.contains("✗ api (ductus.yaml): tls.certificate: no certificate named `nope`"), "{out}");
    edit(&root.join("ductus.yaml"), "certificate: nope", "certificate: engine");

    // Another pair's key: refused at start, before the database (this one doesn't exist).
    let (_, _) = ductus(root, &["cert", "self-signed", "other", "--name", "localhost"]);
    std::fs::rename(root.join("tls/engine.key"), root.join("engine.key.good")).unwrap();
    std::fs::copy(root.join("other.key"), root.join("tls/engine.key")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["run", "--root", &root.to_string_lossy(), "--api-listen", "off"])
        .env("DUCTUS_DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("certificate `engine` (resources.yaml)"), "{text}");
    assert!(text.contains("the private key isn't this certificate's key"), "{text}");
    std::fs::rename(root.join("engine.key.good"), root.join("tls/engine.key")).unwrap();

    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (_engine, log) = start_engine(root, &db, Some(api), "engine.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let pem = std::fs::read(root.join("tls/engine.pem")).unwrap();

    // MLLP over TLS: stored and ACKed.
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls::pki_types::pem::PemObject::pem_slice_iter(&pem) {
        roots.add(cert.unwrap()).unwrap();
    }
    let tls =
        rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", mllp)).await.unwrap();
    let server = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let mut stream = tokio_rustls::TlsConnector::from(std::sync::Arc::new(tls)).connect(server, tcp).await.unwrap();
    let ack = mllp_exchange(&mut stream, "MSH|^~\\&|A|B|C|D|20261020||ADT^A01|TLS1|P|2.5\rPID|1||123\r").await;
    assert!(ack.contains("MSA|AA|TLS1"), "{ack}");

    // A plain sender on the TLS port gets no answer, and the log says why (once).
    let mut plain = tokio::net::TcpStream::connect(("127.0.0.1", mllp)).await.unwrap();
    let ack = mllp_exchange(&mut plain, "MSH|^~\\&|A|B|C|D|20261020||ADT^A01|PLAIN1|P|2.5\r").await;
    assert!(!ack.contains("MSA"), "{ack}");
    assert!(wait_for_log(&log, "isn't speaking TLS", 5), "{}", std::fs::read_to_string(&log).unwrap());

    // The API over HTTPS, with HSTS; plain HTTP isn't served.
    let https =
        reqwest::Client::builder().tls_certs_only([reqwest::Certificate::from_pem(&pem).unwrap()]).build().unwrap();
    let health = https.get(format!("https://localhost:{api}/api/v1/health")).send().await.unwrap();
    assert!(health.status().is_success());
    assert_eq!(health.headers()["strict-transport-security"], "max-age=31536000; includeSubDomains");
    assert!(reqwest::get(format!("http://127.0.0.1:{api}/api/v1/health")).await.is_err());

    // An HTTPS source in queue mode stores what it's sent.
    let posted = https.post(format!("https://localhost:{http}/orders")).body(r#"{"order": 1}"#).send().await.unwrap();
    assert_eq!(posted.status(), reqwest::StatusCode::ACCEPTED);
    assert!(reqwest::Client::new().post(format!("http://127.0.0.1:{http}/orders")).body("{}").send().await.is_err());
}

/// Outbound TLS through the engine: an MLLP destination sends over TLS, trusting the receiver's
/// certificate through `ca` and presenting a client certificate, to a listener that requires
/// one (the same engine's). Wrong names and kinds are refused by validate and at start.
#[tokio::test(flavor = "multi_thread")]
async fn mllp_destinations_send_over_tls_with_a_client_certificate() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("tls-out-{nanos}");
    let (inbound, relay) = (free_port(), free_port());
    let sender = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {inbound} }} }}\ndestinations: {{ receiver: {{ mllp: {{ host: localhost, port: {relay}, tls: {{ ca: engine-ca, certificate: client }} }} }} }}\n"
    );
    let receiver = format!(
        "name: {name}-relay\nsource: {{ mllp: {{ host: 127.0.0.1, port: {relay}, tls: {{ certificate: engine, clients: {{ ca: client-ca, subjects: ['CN=ductus-client'] }} }} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
    );
    let dir = project(&[
        (format!("interfaces/{name}/interface.yaml").as_str(), sender.as_str()),
        (format!("interfaces/{name}-relay/interface.yaml").as_str(), receiver.as_str()),
        (
            "resources.yaml",
            "certificates:\n  engine: { certificate_file: tls/engine.pem, key_file: tls/engine.key }\n  engine-ca: { ca_file: tls/engine.pem }\n  client: { certificate_file: tls/client.pem, key_file: tls/client.key }\n  client-ca: { ca_file: tls/client.pem }\n",
        ),
    ]);
    let root = dir.path();
    for (file, cn) in [("tls/engine", "localhost"), ("tls/client", "ductus-client")] {
        let (ok, out) = ductus(root, &["cert", "self-signed", file, "--name", cn]);
        assert!(ok, "{out}");
    }
    let (ok, out) = without_a_database(root, &["validate"]);
    assert!(ok, "{out}");

    // A CA where the client certificate belongs, a pair where the CA belongs, a name that isn't there.
    let iface = root.join(format!("interfaces/{name}/interface.yaml"));
    edit(&iface, "ca: engine-ca, certificate: client", "ca: client, certificate: engine-ca");
    let (ok, out) = without_a_database(root, &["validate"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(&format!(
            "✗ interface `{name}` destination `receiver`: ca: `client` is a certificate with its key"
        )),
        "{out}"
    );
    assert!(out.contains("certificate: `engine-ca` is a CA; a client certificate needs its key"), "{out}");
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["run", "--root", &root.to_string_lossy(), "--api-listen", "off"])
        .env("DUCTUS_DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && text.contains("ca: `client` is a certificate with its key"),
        "refused before the database: {text}"
    );
    edit(&iface, "ca: client, certificate: engine-ca", "ca: nope, certificate: client");
    let (ok, out) = without_a_database(root, &["validate"]);
    assert!(!ok && out.contains("ca: no certificate named `nope` in resources.yaml"), "{out}");
    edit(&iface, "ca: nope, certificate: client", "ca: engine-ca, certificate: client");

    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (_engine, log) = start_engine(root, &db, None, "engine.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", inbound)).await.unwrap();
    let ack = mllp_exchange(&mut tcp, "MSH|^~\\&|A|B|C|D|20261020||ADT^A01|OUT1|P|2.5\rPID|1||123\r").await;
    assert!(ack.contains("MSA|AA|OUT1"), "{ack}");
    let out = root.join(format!("interfaces/{name}-relay/out"));
    let arrived = || std::fs::read_dir(&out).map(|d| d.count()).unwrap_or(0) >= 1;
    let started = std::time::Instant::now();
    while !arrived() && started.elapsed() < std::time::Duration::from_secs(20) {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(arrived(), "relayed over TLS: {}", std::fs::read_to_string(&log).unwrap());
}

/// `ductus cert request` writes a private key and a CSR and never overwrites them; `cert show`
/// judges a file or a resources.yaml entry and exits 1 when the engine would refuse the pair.
#[test]
fn cert_request_writes_a_key_and_a_request_and_show_judges_what_comes_back() {
    let dir = project(&[(
        "resources.yaml",
        "certificates:\n  engine: { certificate_file: tls/engine.pem, key_file: tls/engine.key }\n  lab-ca: { ca_file: tls/engine.pem }\n",
    )]);
    let root = dir.path();
    let (ok, out) = ductus(root, &["cert", "request", "tls/mllp", "--name", "mllp.hospital.org", "--name", "10.1.2.3"]);
    assert!(ok, "{out}");
    assert!(out.contains("Send tls/mllp.csr to the hospital's CA"), "{out}");
    assert!(out.contains("a certificate for mllp.hospital.org, 10.1.2.3"), "{out}");
    assert!(out.contains("Never send tls/mllp.key"), "{out}");
    assert!(out.contains("certificate_file: tls/mllp.pem\n      key_file: tls/mllp.key"), "{out}");
    let csr = std::fs::read_to_string(root.join("tls/mllp.csr")).unwrap();
    assert!(csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----"), "{csr}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join("tls/mllp.key")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the key is readable by its owner only");
    }
    let key = std::fs::read(root.join("tls/mllp.key")).unwrap();
    let (ok, out) = ductus(root, &["cert", "request", "tls/mllp", "--name", "other"]);
    assert!(!ok && out.contains("tls/mllp.key exists already"), "never overwrites: {out}");
    assert_eq!(std::fs::read(root.join("tls/mllp.key")).unwrap(), key, "the key is as it was");
    // Addresses and names in any order: the first DNS name is still the subject's CN.
    let (ok, out) = ductus(root, &["cert", "request", "tls/x", "--name", "10.0.0.1", "--name", "x.hospital.org"]);
    assert!(ok && out.contains("a certificate for x.hospital.org, 10.0.0.1"), "{out}");
    let (ok, out) = ductus(root, &["cert", "self-signed", "tls/y", "--name", "localhost", "--valid-for", "36h"]);
    assert!(!ok && out.contains("--valid-for is whole days"), "{out}");

    // What comes back, judged: here a self-signed pair stands in for the CA's answer.
    let (ok, out) = ductus(root, &["cert", "self-signed", "tls/engine", "--name", "localhost"]);
    assert!(ok, "{out}");
    let (ok, out) = ductus(root, &["cert", "show", "tls/engine.pem"]);
    assert!(ok, "{out}");
    assert!(out.contains("subject  CN=localhost"), "{out}");
    assert!(out.contains("chain    self-signed: senders must trust this very certificate"), "{out}");
    assert!(out.contains("key      matches (tls/engine.key)"), "the .key beside it: {out}");
    let (ok, out) = ductus(root, &["cert", "show", "engine"]);
    assert!(ok && out.starts_with("✓ certificate `engine` (resources.yaml)"), "{out}");
    let (ok, out) = ductus(root, &["cert", "show", "lab-ca"]);
    assert!(ok && out.contains("a CA"), "{out}");
    let (ok, out) = ductus(root, &["cert", "show", "tls/engine.pem", "--key", "tls/mllp.key"]);
    assert!(!ok && out.contains("✗ key      the private key isn't this certificate's key (tls/mllp.key)"), "{out}");
    let (ok, out) = ductus(root, &["cert", "show", "tls/mllp.csr"]);
    assert!(!ok && out.contains("a certificate signing request (CSR), not a certificate"), "{out}");
    let (ok, out) = ductus(root, &["cert", "show", "nope"]);
    assert!(!ok && out.contains("no `certificates:` entry by that name in resources.yaml (engine, lab-ca)"), "{out}");
}

/// `ductus sink --tls` takes MLLP over TLS only, asking for a client certificate its CA issued
/// with an allowed subject; `ductus gen --tls` trusts `--ca` and presents `--certificate`. A sender
/// without a certificate is told why, and nothing it sends arrives.
#[tokio::test(flavor = "multi_thread")]
async fn gen_and_sink_speak_tls_with_client_certificates() {
    let dir = project(&[]);
    let root = dir.path();
    // 127.0.0.1, not localhost: in WSL localhost is only ::1, and the sink listens on IPv4.
    for (file, name) in [("sink", "127.0.0.1"), ("sender", "sender.hospital.org"), ("stranger", "stranger")] {
        let (ok, out) = ductus(root, &["cert", "self-signed", file, "--name", name]);
        assert!(ok, "{out}");
    }
    let port = free_port().to_string();
    let log = root.join("sink.log");
    let file = std::fs::File::create(&log).unwrap();
    let sink = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["sink", "--port", &port, "--tls", "--certificate", "sink.pem", "--key", "sink.key"])
        .args(["--clients-ca", "sender.pem", "--subject", "CN=sender.hospital.org"])
        .current_dir(root)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let _sink = Child(sink);
    assert!(wait_for_log(&log, "MLLP over TLS, senders need a certificate from sender.pem", 10));
    let to = format!("127.0.0.1:{port}");
    let (ok, out) = ductus(
        root,
        &[
            "gen",
            "--to",
            &to,
            "--count",
            "20",
            "--patients",
            "4",
            "--ca",
            "sink.pem",
            "--certificate",
            "sender.pem",
            "--key",
            "sender.key",
        ],
    );
    assert!(ok && out.contains("sent 20 messages over 1 connection(s)"), "{out}");
    assert!(wait_for_log(&log, "received 20 | unique 20 | duplicates 0 | out of order 0", 10));

    // Refused senders retry forever: each runs a moment and says why.
    let refused = |args: &[&str]| {
        let child = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["gen", "--to", &to, "--count", "1"])
            .args(args)
            .current_dir(root)
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let mut child = child;
        child.kill().unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stderr).into_owned()
    };
    let out = refused(&["--ca", "sink.pem"]);
    assert!(out.contains("TLS: the receiver wants a client certificate (name one in --certificate)"), "{out}");
    let out = refused(&["--tls"]);
    assert!(out.contains("isn't from a CA we trust (name its CA in --ca"), "{out}");
    let out = refused(&["--ca", "sink.pem", "--certificate", "stranger.pem", "--key", "stranger.key"]);
    assert!(out.contains("the receiver refused our client certificate"), "{out}");
    assert!(wait_for_log(&log, "reason=the sender presented no client certificate", 5));
    std::thread::sleep(std::time::Duration::from_millis(5500));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("received 21"), "nothing refused arrived: {text}");
}

/// `ductus sink --delay` answers each message after the delay, so one connection's messages take
/// at least that long each (a receiver's round trip, for measuring `workers`); it says so when it
/// starts. Only "never early" is checked: a loaded runner makes every wait longer.
#[test]
fn sink_delay_holds_each_ack() {
    let dir = project(&[]);
    let root = dir.path();
    let port = free_port().to_string();
    let log = root.join("sink.log");
    let file = std::fs::File::create(&log).unwrap();
    let sink = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["sink", "--port", &port, "--delay", "100ms"])
        .current_dir(root)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let _sink = Child(sink);
    assert!(wait_for_log(&log, "answering each after 100ms", 10));
    let started = std::time::Instant::now();
    let (ok, out) = ductus(root, &["gen", "--to", &format!("127.0.0.1:{port}"), "--count", "8", "--patients", "2"]);
    assert!(ok && out.contains("sent 8 messages over 1 connection(s)"), "{out}");
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(800),
        "8 ACKs at 100 ms each: {:?}",
        started.elapsed()
    );
    assert!(wait_for_log(&log, "received 8 | unique 8 | duplicates 0 | out of order 0", 10));
}

/// Send one MLLP frame and read until the end of a frame or the connection closes.
async fn mllp_exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: &mut S,
    message: &str,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut frame = vec![0x0b];
    frame.extend_from_slice(message.as_bytes());
    frame.extend_from_slice(&[0x1c, 0x0d]);
    if stream.write_all(&frame).await.is_err() {
        return String::new();
    }
    let mut got = Vec::new();
    let mut buf = [0u8; 1024];
    let read = async {
        while !got.ends_with(&[0x1c, 0x0d]) {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(15), read).await;
    String::from_utf8_lossy(&got).into_owned()
}

/// `ductus run` on `dir` with its log in a file next to the project (the API only if `api`).
fn start_engine(dir: &Path, db: &str, api: Option<u16>, log: &str) -> (Child, std::path::PathBuf) {
    let path = dir.join(log);
    let file = std::fs::File::create(&path).unwrap();
    let api = api.map_or("off".to_string(), |p| format!("127.0.0.1:{p}"));
    let child = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["run", "--root", &dir.to_string_lossy(), "--threads", "1", "--api-listen", &api])
        .env("DUCTUS_DATABASE_URL", db)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    (Child(child), path)
}

/// Wait up to `seconds` for `text` in a log file.
fn wait_for_log(path: &Path, text: &str, seconds: u64) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if std::fs::read_to_string(path).unwrap_or_default().contains(text) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// Wait up to `seconds` for `path` to exist (a control socket).
fn wait_for_path(path: &Path, seconds: u64) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < until {
        if path.exists() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// `ductus run` to its end; returns its exit code and output.
fn run_to_end(dir: &Path, db: &str) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["run", "--root", &dir.to_string_lossy(), "--threads", "1", "--api-listen", "off"])
        .env("DUCTUS_DATABASE_URL", db)
        .output()
        .unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// One engine per interface across engines on one database: a second engine with the same
/// interface is refused (exit 3) and told whose it is; one with a different interface runs
/// alongside and sees the first; once the first is killed, the refused one starts at once.
#[tokio::test(flavor = "multi_thread")]
async fn an_interface_runs_on_one_engine_at_a_time() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (name, other) = (format!("owner-test-{nanos}"), format!("owner-other-{nanos}"));
    let interface = |name: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n",
            free_port()
        )
    };
    let dir = project(&[(format!("interfaces/{name}/interface.yaml").as_str(), interface(&name).as_str())]);
    let second = project(&[(format!("interfaces/{other}/interface.yaml").as_str(), interface(&other).as_str())]);

    let api = free_port();
    let (mut first, log) = start_engine(dir.path(), &db, Some(api), "first.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let pid = first.0.id();

    // The same project again (a DR server booted with production's config, say): refused.
    let (code, out) = run_to_end(dir.path(), &db);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("another engine is running one of this engine's interfaces on this database"), "{out}");
    assert!(out.contains(&name) && out.contains(&format!("pid {pid}")), "{out}");
    assert!(out.contains("Stop that engine first"), "{out}");

    // Different interfaces share the database; each engine sees the other.
    let (_neighbour, neighbour_log) = start_engine(second.path(), &db, None, "neighbour.log");
    assert!(
        wait_for_log(&neighbour_log, "started interfaces=", 60),
        "{}",
        std::fs::read_to_string(&neighbour_log).unwrap()
    );
    let token_name = format!("{name}-viewer");
    let _ = ductus(dir.path(), &["token", "revoke", &token_name]);
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, token) = ductus(dir.path(), &["token", "create", &token_name, "--role", "viewer"]);
    assert!(ok, "{token}");
    let token = token.lines().next().unwrap().to_string();
    let engine: serde_json::Value = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{api}/api/v1/engine"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(engine["holds_interfaces"], true);
    let others = engine["others"].as_array().unwrap();
    assert!(others.iter().any(|e| e["interfaces"] == serde_json::json!([other])), "{engine}");

    // The first dies without a word (kill -9): its lock goes with it, so the next start takes over.
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    let (_again, log) = start_engine(dir.path(), &db, None, "again.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
}

/// A directory that is down never delays a start (0.6.7.3: the first refresh round runs right after
/// the start, in the background). Here one that takes connections and never answers, the worse
/// kind: the start is as quick as one without `auth.ldap`, and the round gives up after the
/// directory's timeout, logged, while the engine runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_directory_that_is_down_never_delays_the_start() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    // Connections land in its backlog; nothing ever answers them.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let make = |name: &str, ldap: bool| {
        // An owner email that reaches nobody: the round has someone to look up, so it connects.
        let interface = format!(
            "name: {name}\nabout: {{ owner: owner-{nanos}@example.org }}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n",
            free_port()
        );
        let mut files = vec![(format!("interfaces/{name}/interface.yaml"), interface)];
        if ldap {
            files.push((
                "ductus.yaml".into(),
                "auth:\n  ldap:\n    resource: corp\n    user_base: ou=people,dc=example,dc=org\n    user_filter: (uid={username})\n    groups: { viewer: 'cn=v,ou=groups,dc=example,dc=org' }\n".into(),
            ));
            files.push((
                "resources.yaml".into(),
                format!("ldap:\n  corp: {{ url: 'ldap://127.0.0.1:{port}', plaintext: true, timeout: 8s }}\n"),
            ));
        }
        let files: Vec<(&str, &str)> = files.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
        project(&files)
    };
    let without = make(&format!("dir-down-plain-{nanos}"), false);
    let with = make(&format!("dir-down-ldap-{nanos}"), true);
    let start = |dir: &Path, log: &str| {
        let t = std::time::Instant::now();
        let (child, path) = start_engine(dir, &db, None, log);
        assert!(wait_for_log(&path, "started interfaces=", 60), "{}", std::fs::read_to_string(&path).unwrap());
        (child, path, t.elapsed())
    };
    let (_plain, _, plain) = start(without.path(), "plain.log");
    let (_down, log, down) = start(with.path(), "down.log");
    println!("started in {plain:?} without auth.ldap, {down:?} with the directory down");
    assert!(down < std::time::Duration::from_secs(5), "the start waited for the directory: {down:?}");
    assert!(down < plain + std::time::Duration::from_secs(2), "{down:?} vs {plain:?}");
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("couldn't reach the directory"), "the round is still waiting for it: {text}");
    assert!(wait_for_log(&log, "couldn't reach the directory", 30), "{}", std::fs::read_to_string(&log).unwrap());
    drop(silent);
}

/// Lanes nothing recorded (an older version's, or messages stored under another `ordering`) are
/// adopted, never refused: lowering lanes over messages waiting in the upper ones starts, `ductus
/// validate` says what the start will do, the old lanes are sent first and settle once empty;
/// removing the key works the same way.
#[tokio::test(flavor = "multi_thread")]
async fn lanes_nothing_recorded_are_adopted_and_sent_first() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("lanes-test-{nanos}");
    let (mllp, receiver) = (free_port(), free_port()); // nothing listens on `receiver` yet: messages wait
    let config = |ordering: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\n{ordering}retry: {{ initial_backoff: 100ms, max_backoff: 200ms }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 200ms }} }} }}\n"
        )
    };
    let file = format!("interfaces/{name}/interface.yaml");
    let dir = project(&[(file.as_str(), config("ordering: { key: PID-3.1, partitions: 32 }\n").as_str())]);
    let yaml = dir.path().join(&file);

    // Waiting in lanes 5, 40 and 63, as an engine with 64 lanes left them; nothing recorded.
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let ids = store.destination_ids(&[(name.clone(), "receiver".to_string())]).await.unwrap();
    for lane in [5, 40, 63] {
        let payload = format!("MSH|^~\\&|waiting in lane {lane}");
        let m = ductus_store::NewMessage {
            interface: &name,
            partition_key: lane,
            ordering_key: Some("100001"),
            control_id: None,
            payload: payload.as_bytes(),
            relaxed: false,
            destinations: &ids,
            tier: 49,
        };
        store.insert(m).await.unwrap();
    }
    let (_, out) = without_a_database(dir.path(), &["validate"]);
    assert!(out.contains("note: not checked against a database"), "{out}");
    let (ok, out) = ductus(dir.path(), &["validate", "--database-url", &db]);
    assert!(ok, "a lane change is never an error: {out}");
    let line = format!(
        "{name}: lanes go to 32 (taking in lanes this version didn't record): the 3 messages waiting are sent first"
    );
    assert!(out.contains(&line), "{out}");

    let (mut engine, log) = start_engine(dir.path(), &db, None, "32.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    // Told beside the start (lanes.rs's `tell`), so it can land after "started".
    assert!(wait_for_log(&log, "lanes changed", 30), "{}", std::fs::read_to_string(&log).unwrap());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("waiting=3"), "{text}");
    let names = [name.clone()];
    let lanes = |rows: Vec<ductus_store::LaneGeneration>| -> Vec<(i32, i32, bool)> {
        rows.iter().map(|g| (g.first_lane, g.lanes, g.mixed)).collect()
    };
    // Every lane anything waits in, adopted (their lanes follow no key), then the new 32.
    assert_eq!(lanes(store.lane_generations(&names).await.unwrap()), [(0, 64, true), (64, 32, false)]);
    let (ok, out) = ductus(dir.path(), &["validate", "--database-url", &db]);
    assert!(
        ok && out.contains(&format!("{name}: still sending what waits in its old lanes (3 messages waiting)")),
        "{out}"
    );

    // The receiver comes up: the three go, and the old lanes settle.
    let bin = env!("CARGO_BIN_EXE_ductus");
    let sink_log = dir.path().join("sink.log");
    let sink = std::fs::File::create(&sink_log).unwrap();
    let _sink = Child(
        Command::new(bin)
            .args(["sink", "--port", &receiver.to_string()])
            .stdout(sink.try_clone().unwrap())
            .stderr(sink)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "lanes settled", 30), "{}", std::fs::read_to_string(&log).unwrap());
    assert!(store.waiting_by_interface(&names).await.unwrap().is_empty());
    assert_eq!(lanes(store.lane_generations(&names).await.unwrap()), [(64, 32, false)]);
    // The audit row follows the log line.
    let audit = async || -> Vec<String> {
        let filter = ductus_store::AuditFilter { interface: Some(&name), limit: 100, ..Default::default() };
        store.audit_log(&filter).await.unwrap().into_iter().map(|r| r.action).collect()
    };
    assert!(
        eventually(async || audit().await.contains(&"interface.lanes_settled".into())).await,
        "{:?}",
        audit().await
    );
    assert!(
        eventually(async || audit().await.contains(&"interface.lanes_changed".into())).await,
        "{:?}",
        audit().await
    );
    engine.0.kill().unwrap();
    engine.0.wait().unwrap();
    let (ok, out) = ductus(dir.path(), &["validate", "--database-url", &db]);
    assert!(ok && out.contains("✓ database: every interface's lanes are as configured"), "{out}");

    // The key removed: one lane after the 32, numbered on from them.
    std::fs::write(&yaml, config("")).unwrap();
    let (ok, out) = ductus(dir.path(), &["validate", "--database-url", &db]);
    assert!(
        ok && out.contains(&format!("{name}: lanes go from 32 to 1 (`ordering.key` changed): nothing waits")),
        "{out}"
    );
    let (mut engine, log) = start_engine(dir.path(), &db, None, "1.log");
    assert!(wait_for_log(&log, "lanes settled", 60), "{}", std::fs::read_to_string(&log).unwrap());
    engine.0.kill().unwrap();
    engine.0.wait().unwrap();
    assert_eq!(lanes(store.lane_generations(&names).await.unwrap()), [(96, 1, false)]);
}

/// Stops a process this test didn't start itself (an engine a handover started) when dropped.
#[cfg(target_os = "linux")]
struct Terminate(u32);

#[cfg(target_os = "linux")]
impl Terminate {
    fn alive(&self) -> bool {
        self.kill(&["-0"])
    }

    fn kill(&self, how: &[&str]) -> bool {
        let quiet = std::process::Stdio::null;
        let status = Command::new("kill").args(how).arg(self.0.to_string()).stderr(quiet()).status();
        status.is_ok_and(|s| s.success())
    }
}

#[cfg(target_os = "linux")]
impl Drop for Terminate {
    fn drop(&mut self) {
        self.kill(&[]);
        for _ in 0..100 {
            if !self.alive() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

/// The handover (`ductus handover`, which `systemctl reload` runs) under traffic: a new engine
/// takes over with no connection refused and every message delivered once, in order; `GET
/// /engine` says how. A project that can't start is refused: the running engine goes on and still
/// takes messages. (Lanes changed by a handover: `changing_lanes_under_traffic_keeps_every_patient_in_order`.)
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_handover_refuses_nothing_and_a_failed_one_leaves_the_engine_running() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("handover-test-{nanos}");
    let (mllp, receiver, api) = (free_port(), free_port(), free_port());
    let config = |lanes: u32| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\nordering: {{ key: PID-3.1, partitions: {lanes} }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {receiver} }} }} }}\n"
        )
    };
    let file = format!("interfaces/{name}/interface.yaml");
    let dir = project(&[(file.as_str(), config(8).as_str())]);
    let yaml = dir.path().join(&file);
    let control = dir.path().join("control");
    let control = control.to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_ductus");
    let output = |name: &str| std::fs::File::create(dir.path().join(name)).unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();

    let sink = Child(
        Command::new(bin)
            .args(["sink", "--port", &receiver.to_string()])
            .stdout(output("sink.log"))
            .stderr(output("sink.err"))
            .spawn()
            .unwrap(),
    );
    let log = dir.path().join("engine.log");
    let file_log = output("engine.log");
    let mut old = Child(
        Command::new(bin)
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", control)
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", read("engine.log"));
    let old_pid = old.0.id();

    // 600 messages at 200/s over two connections; the handover a second in.
    let sender = Command::new(bin)
        .args(["gen", "--to", &format!("127.0.0.1:{mllp}"), "--count", "600", "--patients", "60"])
        .args(["--connections", "2", "--rate", "200"])
        .stdout(output("gen.log"))
        .stderr(output("gen.err"))
        .spawn()
        .unwrap();
    let mut sender = Child(sender);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let (ok, out) = ductus(dir.path(), &["handover", "--control", control, "-m", "lab wants PV1-3"]);
    assert!(ok, "{out}\n{}", read("engine.log"));
    assert!(out.contains("is ready after") && out.contains("receiving never stopped, sending paused"), "{out}");
    let exited = tokio::task::spawn_blocking(move || old.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the old engine stops cleanly: {exited}");

    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let engines = store.live_engines().await.unwrap();
    let running = engines.iter().find(|e| e.interfaces.contains(&name)).expect("an engine runs it");
    let new = Terminate(running.pid as u32);
    assert_ne!(new.0, old_pid);

    sender.0.wait().unwrap();
    let sent = read("gen.log");
    assert!(sent.contains("rejected 0, refused 0,"), "{sent}");
    let mut drained = false;
    for _ in 0..200 {
        let waiting = store.waiting_by_interface(std::slice::from_ref(&name)).await.unwrap();
        if waiting.iter().all(|(_, n)| *n == 0) {
            drained = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(drained, "everything delivered");

    // How it took over, as the API tells.
    let token_name = format!("{name}-viewer");
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, token) = ductus(dir.path(), &["token", "create", &token_name, "--role", "viewer"]);
    assert!(ok, "{token}");
    let token = token.lines().next().unwrap().to_string();
    let get = async |path: &str| -> serde_json::Value {
        let url = format!("http://127.0.0.1:{api}/api/v1{path}");
        reqwest::Client::new().get(url).bearer_auth(&token).send().await.unwrap().json().await.unwrap()
    };
    // The deployment is recorded beside the start, not before it: under check.sh's load it can
    // come a moment after the API answers (2026-12-04), and until then the API shows the first
    // engine's (`start`). Wait for the handover's.
    let mut engine = get("/engine").await;
    for _ in 0..100 {
        if engine["deployment"]["how"] == "handover" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        engine = get("/engine").await;
    }
    let interface = get(&format!("/interfaces/{name}")).await;
    assert_eq!(engine["handover"]["from_pid"], old_pid, "{engine}");
    assert!(engine["handover"]["sending_paused_ms"].as_u64().is_some(), "{engine}");
    // What it runs, recorded (0.7.3): the handover by this account, with its reason; nothing
    // changed, so the interface's version came with the first engine's start.
    let deployment = &engine["deployment"];
    assert_eq!((deployment["how"].as_str(), deployment["changed"].as_u64()), (Some("handover"), Some(0)), "{engine}");
    assert_eq!(deployment["reason"], "lab wants PV1-3", "{engine}");
    let by = deployment["by"].as_str().unwrap_or_default();
    assert!(!by.is_empty() && !by.starts_with("unknown") && by != "systemd (systemctl reload)", "{engine}");
    assert!(deployment["git_commit"].is_null() && deployment["uncommitted"].is_null(), "not in git: {engine}");
    let code = &interface["code"];
    assert_eq!(code["version"].as_str().map(str::len), Some(12), "{interface}");
    assert!(code["hash"].as_str().unwrap().starts_with(code["version"].as_str().unwrap()), "{interface}");
    assert_eq!(code["since"]["reason"], serde_json::Value::Null, "the start's, not the handover's: {interface}");
    assert!(code["since"]["deployment"].as_i64() < deployment["id"].as_i64(), "{interface}\n{engine}");
    let logged = read("engine.log");
    let version = code["version"].as_str().unwrap();
    assert!(logged.contains(&format!("deployed: {name} {version} (new here)")), "the start: {logged}");
    assert!(logged.contains("deployed: nothing changed"), "the handover: {logged}");

    // A project that can't start: refused, and the running engine goes on.
    std::fs::write(&yaml, format!("{}bogus: true\n", config(8))).unwrap();
    let (ok, out) = ductus(dir.path(), &["handover", "--control", control]);
    assert!(!ok, "{out}");
    assert!(out.contains("the new engine can't take over") && out.contains("unknown field `bogus`"), "{out}");
    assert!(out.contains(&format!("This engine (pid {}", new.0)) && out.contains("goes on."), "{out}");
    assert!(new.alive());
    let (ok, out) =
        ductus(dir.path(), &["gen", "--to", &format!("127.0.0.1:{mllp}"), "--count", "1", "--offset", "1000"]);
    assert!(ok && out.contains("sent 1 messages") && out.contains("refused 0,"), "still takes messages: {out}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    drop(new); // SIGTERM: a clean stop
    // Its summary line comes at Ctrl-C.
    let _ = Command::new("kill").args(["-INT", &sink.0.id().to_string()]).status();
    for _ in 0..50 {
        if read("sink.log").contains("final:") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let received = read("sink.log");
    assert!(received.contains("| duplicates 0 | out of order 0 |"), "{received}");
    assert!(received.contains("unique 601 |"), "every message once (and the last one): {received}");
}

/// Changing lanes by handovers under traffic (0.7.4.4.4): 8 → 6 → 8 → 1 lane (the last removes
/// the key) on four workers, while the receiver is down, so every lane has a backlog and new lanes
/// are held behind old ones sharing their keys; then the receiver comes up. Nothing is refused or
/// held at the sender, every message arrives once and each patient's in order, and the old lanes
/// settle.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn changing_lanes_under_traffic_keeps_every_patient_in_order() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("lanes-handover-{nanos}");
    let (mllp, receiver) = (free_port(), free_port());
    let config = |ordering: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\n{ordering}isolation: dedicated\nworkers: 4\nretry: {{ initial_backoff: 50ms, max_backoff: 200ms }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 500ms }} }} }}\n"
        )
    };
    let keyed = |lanes: u32| format!("ordering: {{ key: PID-3.1, partitions: {lanes} }}\n");
    let file = format!("interfaces/{name}/interface.yaml");
    let dir = project(&[(file.as_str(), config(&keyed(8)).as_str())]);
    let yaml = dir.path().join(&file);
    let control = dir.path().join("control");
    let control = control.to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_ductus");
    let output = |name: &str| std::fs::File::create(dir.path().join(name)).unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();

    let log = dir.path().join("engine.log");
    let file_log = output("engine.log");
    let _first = Child(
        Command::new(bin)
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1", "--api-listen", "off"])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", control)
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", read("engine.log"));

    // 1,200 messages at 100/s over two connections, 40 patients: 12 s. The lanes change at 2, 5
    // and 8 s; the receiver comes up at 10 s.
    let started = std::time::Instant::now();
    let mut sender = Child(
        Command::new(bin)
            .args(["gen", "--to", &format!("127.0.0.1:{mllp}"), "--count", "1200", "--patients", "40"])
            .args(["--connections", "2", "--rate", "100"])
            .stdout(output("gen.log"))
            .stderr(output("gen.err"))
            .spawn()
            .unwrap(),
    );
    let at = async |seconds: u64| {
        let wait = std::time::Duration::from_secs(seconds).saturating_sub(started.elapsed());
        tokio::time::sleep(wait).await;
    };
    for (seconds, ordering) in [(2, keyed(6)), (5, keyed(8)), (8, String::new())] {
        at(seconds).await;
        std::fs::write(&yaml, config(&ordering)).unwrap();
        let (ok, out) = ductus(dir.path(), &["handover", "--control", control, "-m", "lanes"]);
        assert!(ok, "{out}\n{}", read("engine.log"));
    }
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let names = [name.clone()];
    let generations = store.lane_generations(&names).await.unwrap();
    let firsts: Vec<(i32, i32)> = generations.iter().map(|g| (g.first_lane, g.lanes)).collect();
    assert_eq!(firsts, [(0, 8), (8, 6), (14, 8), (22, 1)], "nothing could be sent, so nothing settled yet");
    at(10).await;
    let sink = Child(
        Command::new(bin)
            .args(["sink", "--port", &receiver.to_string()])
            .stdout(output("sink.log"))
            .stderr(output("sink.err"))
            .spawn()
            .unwrap(),
    );
    tokio::task::spawn_blocking(move || sender.0.wait()).await.unwrap().unwrap();
    let sent = read("gen.log");
    assert!(sent.contains("rejected 0, refused 0,"), "{sent}");

    let mut settled = false;
    for _ in 0..600 {
        let waiting = store.waiting_by_interface(&names).await.unwrap();
        let generations = store.lane_generations(&names).await.unwrap();
        if waiting.is_empty() && generations.len() == 1 {
            settled = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(settled, "everything delivered and the old lanes settled: {}", read("engine.log"));
    let changed = store
        .audit_log(&ductus_store::AuditFilter {
            interface: Some(&name),
            action: Some("interface.lanes_changed"),
            limit: 10,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(changed.len(), 3, "{changed:?}");

    let engines = store.live_engines().await.unwrap();
    let running = engines.iter().find(|e| e.interfaces.contains(&name)).expect("an engine runs it");
    drop(Terminate(running.pid as u32));
    let _ = Command::new("kill").args(["-INT", &sink.0.id().to_string()]).status();
    for _ in 0..50 {
        if read("sink.log").contains("final:") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let received = read("sink.log");
    assert!(received.contains("| duplicates 0 | out of order 0 |"), "{received}");
    assert!(received.contains("unique 1200 |"), "every message once: {received}");
}

/// One timeline of who changed what and why (0.7.3.3), folder mode with two people: Ann's commit
/// is deployed by a start; Bob's checkout rewrote it (his own commit in its place) and changes the
/// shared file and the owner; his handover says ⚠ that it replaces a version from a commit his
/// history doesn't have, deployed by someone else, and so do the log and `history`. `history`
/// lists git's commits on exactly the interface's files (an unrelated one isn't), the deployments
/// that changed it (`--all` adds the one that didn't), the documentation's change, in text, JSON,
/// through the API a page at a time, and git only without a database.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn history_tells_who_changed_what_and_why() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("history-test-{nanos}");
    let (mllp, api) = (free_port(), free_port());
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().join("integrations");
    let yaml = |owner: &str| {
        format!(
            "name: {name}\nabout: {{ owner: {owner} }}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {mllp} }} }}\nscript: transform.ts\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
        )
    };
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    // Each commit a minute after the last, hours ago: before every deployment, in a known order.
    let minute = std::sync::atomic::AtomicI64::new(nanos as i64 / 1_000_000_000 - 3 * 3600);
    let git = |who: &str, args: &[&str]| {
        let date = format!("@{} +0000", minute.fetch_add(60, std::sync::atomic::Ordering::Relaxed));
        let out = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", &format!("user.name={who}")])
            .args(["-c", &format!("user.email={}@example.org", who.to_lowercase())])
            .args(args)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .current_dir(repo.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let transform = "import { tag } from \"../../lib/codes.ts\";\nexport function transform(m: any) { m.set(\"MSH-8\", tag); return m; }\n";
    write(&format!("interfaces/{name}/interface.yaml"), &yaml("ann@example.org"));
    write(&format!("interfaces/{name}/transform.ts"), transform);
    write("lib/codes.ts", "export const tag = \"ann\";\n");
    write("lib/unrelated.ts", "export const nobody = 1;\n");
    std::fs::write(repo.path().join("README.md"), "the hospital's integrations\n").unwrap();
    git("Ann", &["init", "-q"]);
    git("Ann", &["add", "README.md"]);
    git("Ann", &["commit", "-qm", "a repository"]);
    git("Ann", &["add", "-A"]);
    git("Ann", &["commit", "-qm", "Ann's codes"]);

    let control = repo.path().join("control");
    let control = control.to_str().unwrap();
    let log = repo.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut old = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &root.to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", control)
            .env_remove("SUDO_USER")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(wait_for_log(&log, "deployed:", 60), "{}", read_log());
    // The socket opens just after that line: a handover asked for in between finds no engine.
    assert!(wait_for_path(Path::new(&control), 30), "no control socket:\n{}", read_log());

    // Bob's checkout: Ann's commit rewritten as his, the shared file and the owner changed, then
    // the code too in a commit of its own; and a commit elsewhere in the project.
    write("lib/codes.ts", "export const tag = \"bob\";\n");
    write(&format!("interfaces/{name}/interface.yaml"), &yaml("bob@example.org"));
    git("Bob", &["commit", "-qa", "--amend", "--reset-author", "-m", "Bob's codes"]);
    write(&format!("interfaces/{name}/transform.ts"), &transform.replace("MSH-8", "MSH-9"));
    git("Bob", &["commit", "-qam", "tag in MSH-9"]);
    write("lib/unrelated.ts", "export const nobody = 2;\n");
    git("Bob", &["commit", "-qam", "elsewhere"]);
    let handover = |reason: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["handover", "--control", control, "-m", reason])
            .env("SUDO_USER", "bob-test")
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (ok, out) = handover("Bob's codes");
    assert!(ok, "{out}\n{}", read_log());
    let warned = format!("⚠ {name}: replaces ");
    assert!(out.contains(&warned) && out.contains("which this project's history doesn't have"), "{out}");
    assert!(out.find(&warned) < out.find("is ready after"), "said before the old engine stops: {out}");
    tokio::task::spawn_blocking(move || old.0.wait()).await.unwrap().unwrap();
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    // The engine that runs it now (each handover replaces it: stopped at the end, or if the test fails).
    let running = async || {
        let engines = store.live_engines().await.unwrap();
        Terminate(engines.iter().find(|e| e.interfaces.contains(&name)).expect("an engine runs it").pid as u32)
    };
    let mut new = running().await;
    let deployed = |n: usize| read_log().matches("deployed:").count() >= n;
    // A handover's start under a parallel run can take a while: up to a minute each.
    let wait_deployed = async |n: usize| {
        for _ in 0..600 {
            if deployed(n) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("deployment {n} wasn't logged: {}", read_log());
    };
    wait_deployed(2).await;
    let logged = read_log();
    assert!(logged.contains("deployed over someone else's change"), "{logged}");
    // Nothing changed: a start that ran it as it was (`--all` only).
    let (ok, out) = handover("again");
    assert!(ok && !out.contains('⚠'), "{out}");
    // The second engine stopped; the third runs it (left running, it would hold the interface on
    // the shared database: CI's one-owner demo saw it).
    for _ in 0..600 {
        if !new.alive() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!new.alive(), "the second engine stopped after the handover: {}", read_log());
    new = running().await;
    wait_deployed(3).await;

    let history = |args: &[&str], database: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command.arg("history").arg(&name).args(args).arg("--root").arg(&root);
        command.env_remove("DUCTUS_PROJECT").env_remove("DUCTUS_ENV").env_remove("DUCTUS_DATABASE_URL");
        if database {
            command.args(["--database-url", &db]);
        }
        // Its output only: a log line on stderr (a slow statement under a parallel run) would
        // break `--json`'s.
        let out = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        stdout
    };
    let text = history(&[], true);
    let lines: Vec<&str> = text.lines().collect();
    let line = |all: &[&str]| {
        lines.iter().position(|l| all.iter().all(|w| l.contains(w))).unwrap_or_else(|| panic!("{all:?}: {text}"))
    };
    let (by_bob, tag, codes, by_ann) = (
        line(&["by a handover: Bob's codes"]),
        line(&["committed", "tag in MSH-9"]),
        line(&["committed", "Bob's codes"]),
        line(&["(new here)"]),
    );
    assert!(by_bob < by_ann && by_ann < tag && tag < codes, "newest first: {text}");
    assert!(lines[by_bob].contains("bob-test") && text.contains("⚠ replaces "), "{text}");
    assert!(lines[tag].contains("Bob  ") && lines[tag].contains(&format!("interfaces/{name}/transform.ts (modified)")));
    assert!(lines[codes].contains("lib/codes.ts (added)"), "{text}");
    assert!(!text.contains("Ann's codes") && !text.contains("elsewhere"), "not in its files' history: {text}");
    assert!(text.contains("documentation changed: owner: ann@example.org → bob@example.org"), "{text}");
    assert!(!text.contains("ran it unchanged"), "{text}");
    assert!(history(&["--all"], true).contains("ran it unchanged (handover): again"), "--all");

    let json: serde_json::Value = serde_json::from_str(&history(&["--json"], true)).unwrap();
    let entries = json["entries"].as_array().unwrap();
    let deployment = entries.iter().find(|e| e["kind"] == "deployment").unwrap();
    assert_eq!(deployment["deployment"]["how"], "handover", "{deployment}");
    assert!(deployment["deployment"]["warning"].as_str().unwrap().contains("by "), "{deployment}");
    let commit = entries.iter().find(|e| e["kind"] == "commit").unwrap();
    assert_eq!(commit["commit"]["email"], "bob@example.org", "{commit}");
    assert!(json["notes"].as_array().unwrap().is_empty(), "{json}");

    // Git only, without a database: the commits, and a note saying so.
    let git_only = history(&[], false);
    assert!(git_only.contains("tag in MSH-9") && !git_only.contains("deployed"), "{git_only}");
    assert!(git_only.contains("note: no database read"), "{git_only}");

    // The API, a page at a time.
    let token_name = format!("{name}-viewer");
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, token) = ductus(&root, &["token", "create", &token_name, "--role", "viewer"]);
    assert!(ok, "{token}");
    let token = token.lines().next().unwrap().to_string();
    let get = async |path: &str| {
        let url = format!("http://127.0.0.1:{api}/api/v1{path}");
        let response = reqwest::Client::new().get(url).bearer_auth(&token).send().await.unwrap();
        (response.status().as_u16(), response.json::<serde_json::Value>().await.unwrap_or_default())
    };
    let (status, all) = get(&format!("/interfaces/{name}/history")).await;
    assert_eq!(status, 200, "{all}");
    let count = all["entries"].as_array().unwrap().len();
    assert_eq!(count, entries.len(), "the API's timeline is the CLI's: {all}");
    let (_, first) = get(&format!("/interfaces/{name}/history?limit=2")).await;
    let next = first["next_before"].as_str().expect("more").to_string();
    let (_, second) = get(&format!("/interfaces/{name}/history?limit=50&before={next}")).await;
    let keys = |page: &serde_json::Value| -> Vec<String> {
        page["entries"].as_array().unwrap().iter().map(|e| e["key"].as_str().unwrap().to_string()).collect()
    };
    let mut paged = keys(&first);
    paged.extend(keys(&second));
    assert_eq!(paged, keys(&all), "two pages are the whole");
    assert_eq!(get("/interfaces/nobody-has-this/history").await.0, 404);
    assert_eq!(get(&format!("/interfaces/{name}/history?before=yesterday")).await.0, 400);
    drop(new);
}

/// History by source and destination (0.7.4.2): an interface whose `lab` and `billing` each have a
/// file of their own importing one shared file, and an `archive` without code. A deployment of
/// lab's code is lab's; one of billing's block in interface.yaml is billing's; a commit on the
/// shared file is both's, one on the source's port the source's; a pause is its destination's.
/// `--destination` / `--source` show only those (the interface's first deployment, new here, in
/// every one), in text and JSON and through the API; an unknown destination is refused naming the
/// ones there are. A version recorded before 0.7.4.2 (no parts) makes its code change show under
/// every part, marked, and a note says so.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn history_by_source_and_destination() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("parts-test-{nanos}");
    let (mllp, mllp2, api) = (free_port(), free_port(), free_port());
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().to_path_buf();
    let yaml = |port: u16, billing: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  \
             lab: {{ file: {{ dir: lab }}, script: lab.ts }}\n  billing: {{ file: {{ dir: {billing} }}, script: billing.ts }}\n  \
             archive: {{ file: {{ dir: archive }} }}\n"
        )
    };
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let minute = std::sync::atomic::AtomicI64::new(nanos as i64 / 1_000_000_000 - 3 * 3600);
    let git = |args: &[&str]| {
        let date = format!("@{} +0000", minute.fetch_add(60, std::sync::atomic::Ordering::Relaxed));
        let out = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "user.name=Ann", "-c", "user.email=ann@example.org"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let dir = format!("interfaces/{name}");
    let code = |who: &str| {
        format!(
            "import {{ tag }} from \"../../lib/shared.ts\";\nexport function transform(m: any) {{ m.set(\"MSH-8\", tag + \"{who}\"); return m; }}\n"
        )
    };
    write(&format!("{dir}/interface.yaml"), &yaml(mllp, "billing"));
    write(&format!("{dir}/lab.ts"), &code("lab"));
    write(&format!("{dir}/billing.ts"), &code("billing"));
    write("lib/shared.ts", "export const tag = \"x\";\n");
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "the interface"]);

    let control = repo.path().join("control");
    let control = control.to_str().unwrap().to_string();
    let log = repo.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let old = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &root.to_string_lossy(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    let read_log = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(wait_for_log(&log, "deployed:", 60), "{}", read_log());
    // The socket opens just after that line: a handover asked for in between finds no engine.
    assert!(wait_for_path(Path::new(&control), 30), "no control socket:\n{}", read_log());
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    // Each handover deploys what's in the folder; the engine that runs it then is stopped at the end.
    let mut deployments = 1;
    let mut engine: Option<Terminate> = None;
    let mut first = Some(old);
    let mut handover = async |reason: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["handover", "--control", &control, "-m", reason])
            .env("SUDO_USER", "ann-test")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}\n{}", read_log());
        if let Some(mut old) = first.take() {
            tokio::task::spawn_blocking(move || old.0.wait()).await.unwrap().unwrap();
        }
        if let Some(previous) = &engine {
            for _ in 0..100 {
                if !previous.alive() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
        deployments += 1;
        for _ in 0..100 {
            if read_log().matches("deployed:").count() >= deployments {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let engines = store.live_engines().await.unwrap();
        engine = Some(Terminate(
            engines.iter().find(|e| e.interfaces.contains(&name)).expect("an engine runs it").pid as u32,
        ));
    };

    write(&format!("{dir}/lab.ts"), &code("lab2"));
    git(&["commit", "-qam", "lab's code"]);
    handover("lab's code").await;
    write(&format!("{dir}/interface.yaml"), &yaml(mllp, "billing2"));
    git(&["commit", "-qam", "billing's folder"]);
    handover("billing's folder").await;
    write("lib/shared.ts", "export const tag = \"y\";\n");
    git(&["commit", "-qam", "the shared file"]);
    write(&format!("{dir}/interface.yaml"), &yaml(mllp2, "billing2"));
    git(&["commit", "-qam", "the source's port"]);

    // A pause of lab, through the API.
    let token_name = format!("{name}-operator");
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, token) = ductus(&root, &["token", "create", &token_name, "--role", "operator"]);
    assert!(ok, "{token}");
    let token = token.lines().next().unwrap().to_string();
    let client = reqwest::Client::new();
    let pause = format!("http://127.0.0.1:{api}/api/v1/interfaces/{name}/destinations/lab/pause");
    let response =
        client.post(&pause).bearer_auth(&token).json(&serde_json::json!({"reason": "lab down"})).send().await.unwrap();
    assert_eq!(response.status().as_u16(), 200);

    let history = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .arg("history")
            .arg(&name)
            .args(args)
            .arg("--root")
            .arg(&root)
            .args(["--database-url", &db])
            .env_remove("DUCTUS_PROJECT")
            .env_remove("DUCTUS_ENV")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    };
    let shows = |text: &str, all: &[&str], none: &[&str]| {
        for w in all {
            assert!(text.contains(w), "{w:?} missing: {text}");
        }
        for w in none {
            assert!(!text.contains(w), "{w:?} shown: {text}");
        }
    };
    let (ok, whole) = history(&[]);
    assert!(ok, "{whole}");
    let line = |w: &str| whole.lines().find(|l| l.contains(w)).unwrap_or_else(|| panic!("{w}: {whole}")).to_string();
    assert!(line("lab's code (").ends_with("[lab]"), "{whole}");
    assert!(line("the shared file").ends_with("[billing, lab]"), "{whole}");
    assert!(line("the source's port").ends_with("[source]"), "{whole}");
    assert!(line("by a handover: billing's folder").ends_with("[billing]"), "{whole}");
    assert!(line(&format!("paused {name}/lab")).ends_with("[lab]"), "{whole}");

    let (ok, lab) = history(&["--destination", "lab"]);
    assert!(ok && lab.starts_with(&format!("{name}, destination `lab`")), "{lab}");
    shows(&lab, &["lab's code", "the shared file", "paused", "(new here)"], &["billing's folder", "the source's port"]);
    let (_, billing) = history(&["--destination", "billing"]);
    shows(&billing, &["billing's folder", "the shared file", "(new here)"], &["lab's code", "paused", "source's port"]);
    let (_, archive) = history(&["--destination", "archive"]);
    shows(&archive, &["(new here)", "the interface"], &["lab's code", "billing's folder", "shared file", "port"]);
    let (_, source) = history(&["--source"]);
    shows(&source, &["the source's port", "(new here)"], &["lab's code", "billing's folder", "shared file", "paused"]);
    let (ok, nope) = history(&["--destination", "nope"]);
    assert!(!ok && nope.contains("has no destination `nope`: it has `archive`, `billing`, `lab`"), "{nope}");
    let (ok, both) = history(&["--source", "--destination", "lab"]);
    assert!(!ok && both.contains("cannot be used with"), "{both}");

    let (_, json) = history(&["--json", "--destination", "billing"]);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["destinations"], serde_json::json!(["archive", "billing", "lab"]), "{json}");
    let shared =
        json["entries"].as_array().unwrap().iter().find(|e| e["what"].as_str().unwrap().contains("shared")).unwrap();
    assert_eq!(shared["touches"]["destinations"], serde_json::json!(["billing", "lab"]), "{shared}");

    // The API narrows the same way.
    let get = async |query: &str| {
        let url = format!("http://127.0.0.1:{api}/api/v1/interfaces/{name}/history{query}");
        let response = client.get(url).bearer_auth(&token).send().await.unwrap();
        (response.status().as_u16(), response.json::<serde_json::Value>().await.unwrap_or_default())
    };
    let whats = |page: &serde_json::Value| -> Vec<String> {
        page["entries"].as_array().unwrap().iter().map(|e| e["what"].as_str().unwrap().to_string()).collect()
    };
    let (status, api_billing) = get("?destination=billing").await;
    assert_eq!(status, 200, "{api_billing}");
    let cli: Vec<String> = whats(&json);
    // The API reads only what was recorded: the CLI adds the project's files now (the same here).
    assert_eq!(whats(&api_billing), cli, "the API's billing history is the CLI's");
    assert_eq!(get("?destination=nope").await.0, 400);
    assert_eq!(get("?source=true&destination=lab").await.0, 400);

    // Versions recorded before 0.7.4.2 have no parts: lab's code change can't be placed, so it
    // shows under billing too, marked, and a note says why.
    assert!(ductus_store::testing::forget_version_parts(&store, &name).await.unwrap() >= 3);
    let (_, billing) = history(&["--destination", "billing"]);
    let deployed =
        billing.lines().find(|l| l.contains("by a handover: lab's code")).unwrap_or_else(|| panic!("{billing}"));
    assert!(deployed.contains("[may not be destination `billing`"), "{billing}");
    assert!(billing.contains("note: some of its versions were recorded before 0.7.4.2"), "{billing}");
    assert!(
        !billing.lines().any(|l| l.contains("committed") && l.contains("lab's code")),
        "commits: what runs now says: {billing}"
    );

    let _ = client.delete(&pause).bearer_auth(&token).send().await;
    drop(engine);
}

/// What the start doesn't need runs beside it (0.7.4.2's follow-up): with the database refusing
/// this interface's retention, the engine starts all the same, says so in an ERROR line, and takes
/// messages (before, the start stopped there).
#[tokio::test(flavor = "multi_thread")]
async fn a_start_runs_when_its_retention_is_refused() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("refused-retention-{nanos}");
    let port = free_port();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("interfaces").join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("interface.yaml"),
        format!("name: {name}\nretention: 3w\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations: {{ archive: {{ file: {{ dir: out }} }} }}\n"),
    )
    .unwrap();
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let refused = ductus_store::testing::RefusedRetention::new(&store, &name).await.unwrap();
    let (engine, log) = start_engine(dir.path(), &db, None, "engine.log");
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", read());
    assert!(wait_for_log(&log, "couldn't apply the interfaces' retention", 15), "{}", read());
    // It takes messages all the same.
    let (ok, out) = ductus(dir.path(), &["gen", "--to", &format!("127.0.0.1:{port}"), "--count", "3"]);
    assert!(ok && out.contains("sent 3"), "{out}\n{}", read());
    drop(engine);
    refused.allow(&store).await.unwrap();
}

/// `ductus upgrade --check` on a new database, on one a migration behind (the migration and what
/// it does are listed; ready), with a project whose test fails (exit 1, the failure shown, the same
/// in `--json`), and on one where an applied migration differs from this build's (exit 1).
#[tokio::test(flavor = "multi_thread")]
async fn upgrade_check_reads_the_database_and_the_project() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    ductus_store::Store::connect(&db, 1).await.unwrap(); // the shared database: this build's migrations
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("p");
    assert!(ductus(parent.path(), &["init", "p"]).0);
    let _ = std::fs::remove_dir_all(root.join(".ductus")); // the check must write nothing there
    let check = |url: &str, json: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command.args(["upgrade", "--check"]).current_dir(&root).env("DUCTUS_DATABASE_URL", url);
        command.env_remove("DUCTUS_PROJECT").env_remove("DUCTUS_ENV");
        if json {
            command.arg("--json");
        }
        let out = command.output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let last = ductus_store::migrations::embedded().unwrap().pop().unwrap();
    // ⚠ when its header names tables it works through (`Heavy:`), ✓ when it names none.
    let mark = if last.heavy.is_empty() { "✓" } else { "⚠" };
    let listed = format!("{mark} {:04} {}", last.version, last.what);

    // A schema of this test's own holds the migrations table (the shared one stays as it is).
    let schema = ductus_store::testing::TestSchema::new(&db, "upgrade").await.unwrap();
    let (ok, out) = check(&schema.url_alone(), false);
    assert!(ok, "{out}");
    assert!(out.contains("✓ a new database: the first start creates every table"), "{out}");
    assert!(out.contains("note: engines before 0.6.2 aren't recorded"), "{out}");
    assert!(out.contains("✓ validate: valid") && out.contains("✓ test: 1 passed, 0 failed"), "{out}");

    // A database 0.9 brought to 0040 (its migrations table, as sqlx makes it; the tables are
    // public's): 0041 is recorded, the rest applied.
    schema
        .run(
            "CREATE TABLE _sqlx_migrations (version bigint PRIMARY KEY, description text NOT NULL,
                 installed_on timestamptz NOT NULL DEFAULT now(), success boolean NOT NULL, checksum bytea NOT NULL,
                 execution_time bigint NOT NULL);
             INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 SELECT v, 'm' || v, true, '\\x00'::bytea, 0 FROM generate_series(1, 33) v",
        )
        .await
        .unwrap();
    // Before 0.9's last migration: refused, with the stop to make.
    let (ok, out) = check(&schema.url(), false);
    assert!(!ok, "{out}");
    assert!(out.contains("✗ database: this database was last migrated by a version before 0.9"), "{out}");
    assert!(out.contains("Install 0.9 and start it once"), "{out}");
    schema
        .run(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 SELECT v, 'm' || v, true, '\\x00'::bytea, 0 FROM generate_series(34, 40) v",
        )
        .await
        .unwrap();
    let (ok, out) = check(&schema.url(), false);
    assert!(ok, "{out}");
    assert!(out.contains("✓ migrations 0001-0040 (0.9's) are all here: the first start records 0041"), "{out}");
    assert!(out.contains(&format!("✓ migrations: the first start applies {} ", last.version - 41)), "{out}");
    assert!(out.contains(&listed), "{out}");
    assert!(out.contains("✓ required stops: 0.9") && out.contains("✓ deprecated settings: none used"), "{out}");
    assert!(out.contains(&format!("ready to upgrade to {}", env!("CARGO_PKG_VERSION"))), "{out}");

    // The new version's SDK fails one of the project's tests.
    let broken = root.join("interfaces/adt-in/broken.test.ts");
    std::fs::write(
        &broken,
        "import { expect, test } from \"@ductus/sdk\";\n\ntest(\"counts as before\", () => {\n  expect(1 + 1).toBe(3);\n});\n",
    )
    .unwrap();
    let (ok, out) = check(&schema.url(), false);
    assert!(!ok, "{out}");
    assert!(out.contains("✗ test: 1 passed, 1 failed") && out.contains("✗ counts as before"), "{out}");
    assert!(out.contains("1 problem(s): fix them before upgrading"), "{out}");
    let (ok, out) = check(&schema.url(), true);
    assert!(!ok);
    let report: serde_json::Value = parse_json(&out);
    assert_eq!((report["ok"].as_bool(), report["problems"].as_u64()), (Some(false), Some(1)), "{out}");
    let pending = report["migrations"]["pending"].as_array().unwrap();
    assert_eq!(pending.last().unwrap()["version"], last.version, "{out}");
    assert_eq!(report["project"]["test"]["ok"], false, "{out}");
    assert_eq!(report["project"]["validate"]["ok"], true, "{out}");
    std::fs::remove_file(&broken).unwrap();

    // An applied migration whose file this build carries differently: the start would refuse.
    schema
        .run(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (41, 'baseline', true, '\\x00'::bytea, 0)",
        )
        .await
        .unwrap();
    let (ok, out) = check(&schema.url(), false);
    assert!(!ok, "{out}");
    assert!(out.contains("✗ migration 0041 (baseline) was applied from a different file"), "{out}");
    schema.forget().await.unwrap();
    assert!(!root.join(".ductus").exists(), "the check wrote into the project");
}

/// `ductus replay` over a period that's partly past the hot store (1.3.7b): with another version of the
/// project beside it, archived and hot messages are compared alike, in arrival order; alone, the
/// archived ones are said not to be replayed (the archive has no record of what was done with them),
/// never passed over in silence.
#[tokio::test(flavor = "multi_thread")]
async fn replay_reads_the_archive_when_another_version_runs_beside() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("replay-archive-test-{nanos}");
    let yaml = format!(
        "name: {name}\nsource: {{ mllp: {{ port: 6799 }} }}\nscript: transform.ts\nretention: 7w\narchive: true\ndestinations:\n  lab: {{ file: {{ dir: out/lab }} }}\n"
    );
    let files = |code: &str| {
        project(&[
            (format!("interfaces/{name}/interface.yaml").as_str(), yaml.as_str()),
            (format!("interfaces/{name}/transform.ts").as_str(), code),
        ])
    };
    let code = "import { type Message } from \"@ductus/sdk\";\nexport function transform(m: Message) { m.set(\"PID-8\", \"U\"); return m; }\n";
    let (now, before) = (files(&code.replace("\"U\"", "m.PID[3][1] === \"2\" ? \"F\" : \"U\"")), files(code));

    // Five messages of 40 days ago, archived; 1, 2 and 4 then gone from the hot store, so the two
    // stores take turns in arrival order.
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let sql = async |text: String| ductus_store::testing::execute(&db, &text).await.unwrap();
    store.set_archiving(&[(name.clone(), true)]).await.unwrap();
    sql("SELECT ductus_create_tier_partition('messages', 49, current_date - 40)".into()).await;
    sql(format!(
        "INSERT INTO messages (received_at, interface, partition_key, payload, status, tier, control_id)
         SELECT current_date - 40 + interval '12 hours' + g * interval '1 second', '{name}', 0,
                convert_to('MSH|^~\\&|A|B|C|D|1||ADT^A08|C' || g || '|P|2.5' || chr(13) || 'PID|1||' || g || chr(13), 'UTF8'),
                1, 49, 'C' || g
         FROM generate_series(1, 5) g"
    ))
    .await;
    while !store.archive_step(&name, chrono::Utc::now(), ductus_store::ARCHIVE_FILL_FOR).await.unwrap().caught_up {}
    sql(format!("DELETE FROM messages WHERE interface = '{name}' AND control_id IN ('C1', 'C2', 'C4')")).await;

    let day = |back: i64| (chrono::Utc::now() - chrono::TimeDelta::days(back)).format("%Y-%m-%d").to_string();
    let (since, until) = (day(42), day(38));
    let replay = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["replay", "--since", &since, "--until", &until, "--root"])
            .arg(now.path())
            .args(args)
            .env("DUCTUS_DATABASE_URL", &db)
            .env_remove("DUCTUS_PROJECT")
            .env_remove("DUCTUS_ENV")
            .output()
            .unwrap();
        let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code(), format!("{text}{err}"))
    };
    let baseline = before.path().to_string_lossy().to_string();
    let (code, out) = replay(&["--baseline", &baseline]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains(&format!("{name}: 5 message(s) (3 from the archive) in")), "{out}");
    assert!(out.contains("✗ lab: 5 compared, 4 identical, 1 different"), "{out}");
    assert!(out.contains("PID-8 differs in 1 message(s)") && out.contains("\"U\" → \"F\""), "{out}");
    assert!(!out.contains("⚠ not replayed"), "{out}");
    // A sample takes the first in arrival order, whichever store they're in.
    let (code, out) = replay(&["--baseline", &baseline, "--limit", "3"]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains(&format!("{name}: 3 message(s) (2 from the archive) in")), "{out}");
    assert!(out.contains("✗ lab: 3 compared, 2 identical, 1 different"), "{out}");

    let (_, out) = replay(&["--against", "stored"]);
    assert!(out.contains(&format!("{name}: 2 message(s) in")), "{out}");
    assert!(out.contains("⚠ not replayed: 3 message(s) of the period are only in the archive"), "{out}");

    for table in ["archive_index", "archive_segments", "archive_months", "archive_progress", "messages"] {
        sql(format!("DELETE FROM {table} WHERE interface = '{name}'")).await;
    }
}

const REPLAYED: &str = r#"import { db, kill, type Message } from "@ductus/sdk";

export function transform(m: Message) {
  if (m.PID[3][1] === "SKIP") return kill("test patient");
  m.set("PID-8", "U");
  return m;
}

// The time and a random number: a replay pins the clock to the message's arrival and seeds the random.
export async function toBilling(m: Message) {
  return { mrn: m.PID[3][1], at: new Date().toISOString(), draw: Math.random() };
}
"#;

/// `ductus replay` over traffic an engine recorded: unchanged code is identical with the kept outputs
/// and the same decision where nothing kept them (`upgrade --check --replay` warns when that's all it
/// could compare); a changed field and a changed filter show against an older version of the
/// project (a folder, or a Git revision), field by field, with the clock and the random pinned on
/// both sides; a write isn't made and makes the message not comparable; the HTML and JSON reports.
#[tokio::test(flavor = "multi_thread")]
async fn replay_compares_a_change_with_the_record_kept_outputs_and_the_version_before() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("replay-test-{nanos}");
    let port = free_port();
    let yaml = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nscript: transform.ts\ndestinations:\n  lab: {{ file: {{ dir: out/lab }}, save_output: true }}\n  billing: {{ file: {{ dir: out/billing }}, transform: toBilling, output: json }}\n"
    );
    let interface = format!("interfaces/{name}");
    let dir = project(&[
        (format!("{interface}/interface.yaml").as_str(), yaml.as_str()),
        (format!("{interface}/transform.ts").as_str(), REPLAYED),
        (
            "resources.yaml",
            "databases:\n  billing: { postgres: { host: 127.0.0.1, port: 1, database: b, user: b, password: b } }\n",
        ),
    ]);
    let root = dir.path().to_string_lossy().to_string();

    let (_engine, log) = start_engine(dir.path(), &db, None, "engine.log");
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let mut sender = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    for (i, mrn) in ["1", "2", "3", "SKIP"].iter().enumerate() {
        let message =
            format!("MSH|^~\\&|EPIC|HOSP|LAB|HOSP|20261029120000||ADT^A01|{i}|P|2.5\rPID|1||{mrn}^^^MRN||DOE^JOHN\r");
        let ack = mllp_exchange(&mut sender, &message).await;
        assert!(ack.contains("MSA|AA"), "{ack}");
    }
    let store = ductus_store::Store::connect_read_only(&db).await.unwrap();
    let done = eventually(async || {
        let counts = store.counts().await.unwrap();
        let mine: Vec<_> = counts.iter().filter(|(i, ..)| *i == name).collect();
        mine.iter().map(|(_, _, n)| n).sum::<i64>() == 4
            && mine.iter().all(|(_, s, _)| *s != ductus_store::Status::Pending)
    });
    assert!(done.await, "{}", std::fs::read_to_string(&log).unwrap());

    let replay = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["replay", "--root", &root, "--since", "1h"])
            .args(args)
            .env("DUCTUS_DATABASE_URL", &db)
            .env_remove("DUCTUS_PROJECT")
            .env_remove("DUCTUS_ENV")
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // The code as it ran: the record and the kept outputs say the same. Billing keeps no output, so
    // only its decisions are known to match.
    let (code, out, err) = replay(&["--against", "stored"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("note: outputs compared with kept outputs only (--against stored)"), "{out}");
    assert!(
        out.contains("✓ lab: 4 compared, 4 identical")
            && out.contains("✓ billing: 4 compared, 4 same decision (outputs not compared)"),
        "{out}"
    );
    assert!(!out.contains("⚠ outputs not compared"), "lab's outputs were compared: {out}");
    assert!(!out.contains("decided by other code"), "the code replayed decided them all: {out}");

    // Each record names the code that decided it (0.7.3.2): the version `try` computes for the
    // project as it is (as a start does), with the deployment that brought it.
    let page = ductus_store::Browse { interface: &name, status: None, before: None, limit: 10 };
    let stored = store.browse(&page).await.unwrap();
    let first = stored.last().unwrap();
    let first_id = first.id.to_string();
    let try_stored = |json: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ductus"));
        command.args(["try", &name, "--message", &first_id, "--root", &root, "--database-url", &db]);
        command.env_remove("DUCTUS_PROJECT").env_remove("DUCTUS_ENV");
        if json {
            command.arg("--json");
        }
        let out = command.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), if json { String::from_utf8_lossy(&out.stdout).into_owned() } else { said })
    };
    let (ok, out) = try_stored(true);
    assert!(ok, "{out}");
    let tried: serde_json::Value = parse_json(&out);
    let version = tried["trial"]["code_version"].as_str().unwrap_or_else(|| panic!("{tried}")).to_string();
    // The start records its deployment beside the start, not before it: under load the row can
    // come after the first deliveries are read here (a flake in check.sh, 2026-12-04). Wait for it
    // on every message, as long as a deploy's answer waits for it (15 s; 5 s on one message was
    // too short under check.sh's load, 2026-12-05).
    for _ in 0..150 {
        let mut recorded = true;
        for m in &stored {
            let at = ductus_store::MessageRef { id: m.id, received_at: m.received_at };
            recorded &= store.deliveries(at).await.unwrap().iter().all(|d| d.deployed_by.is_some());
        }
        if recorded {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    for m in &stored {
        for d in store.deliveries(ductus_store::MessageRef { id: m.id, received_at: m.received_at }).await.unwrap() {
            let by = d.code_version.as_deref().map(ductus_runtime::code::hex);
            assert_eq!(by.as_deref(), Some(version.as_str()), "message {} to {}", m.id, d.destination);
            assert!(
                d.deployed_by.as_ref().is_some_and(|by| !by.is_empty()),
                "the deployment that brought it: message {} to {} (at {:?}, by {:?})",
                m.id,
                d.destination,
                d.deployed_at,
                d.deployed_by
            );
        }
    }
    let lab = tried["trial"]["destinations"].as_array().unwrap().iter().find(|d| d["destination"] == "lab").unwrap();
    assert_eq!(lab["recorded"]["code_version"], version.as_str(), "{tried}");

    // `upgrade --check --replay` over a project whose destinations keep no outputs: without an
    // installed version beside it, it passes with a ⚠ that says only decisions were compared, and how
    // to compare outputs.
    let billing_only = tempfile::tempdir().unwrap();
    let copy = billing_only.path().join(&interface);
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(dir.path().join(&interface).join("transform.ts"), copy.join("transform.ts")).unwrap();
    std::fs::copy(dir.path().join("resources.yaml"), billing_only.path().join("resources.yaml")).unwrap();
    std::fs::write(
        copy.join("interface.yaml"),
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nscript: transform.ts\ndestinations:\n  billing: {{ file: {{ dir: out/billing }}, transform: toBilling, output: json }}\n"
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["upgrade", "--check", "--replay", "1h", "--json", "--root"])
        .arg(billing_only.path())
        .env("DUCTUS_DATABASE_URL", &db)
        .env_remove("DUCTUS_PROJECT")
        .env_remove("DUCTUS_ENV")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let check: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {said}"));
    let replayed = &check["replay"];
    let warning = check["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text"].as_str().is_some_and(|t| t.starts_with("replay: outputs not compared")));
    if replayed["other"].is_null() {
        assert_eq!((replayed["identical"].as_u64(), replayed["same_decision"].as_u64()), (Some(0), Some(4)), "{said}");
        let warning = warning.unwrap_or_else(|| panic!("no ⚠ for outputs not compared: {said}"));
        assert_eq!(warning["level"], "warning", "{said}");
        assert!(warning["text"].as_str().unwrap().contains("--against PATH"), "{said}");
        let summary =
            check["checks"].as_array().unwrap().iter().find(|c| {
                c["text"].as_str().is_some_and(|t| t.starts_with("replay against the record and kept outputs"))
            });
        let summary = summary.unwrap_or_else(|| panic!("{said}"))["text"].as_str().unwrap();
        assert!(summary.ends_with("0 identical, 4 same decision (outputs not compared), 0 different"), "{summary}");
    } else {
        // An installed version ran beside it (a developer's machine with the package or MSI).
        assert!(warning.is_none(), "{said}");
    }
    assert!(err.contains(&format!("{name}: 4 message(s) replayed")), "{err}");

    // A new version of the code: PID-8 changes, MRN 2 is filtered now.
    let before = tempfile::tempdir().unwrap();
    for file in ["resources.yaml", &format!("{interface}/interface.yaml"), &format!("{interface}/transform.ts")] {
        let to = before.path().join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(dir.path().join(file), to).unwrap();
    }
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "user.name=t", "-c", "user.email=t@example.org"])
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "as it ran"]);
    let code_file = dir.path().join(&interface).join("transform.ts");
    edit(&code_file, "m.set(\"PID-8\", \"U\")", "m.set(\"PID-8\", \"F\")");
    edit(&code_file, "=== \"SKIP\")", "=== \"SKIP\" || m.PID[3][1] === \"2\")");
    // `try` says the record was decided by other code than the code it ran.
    let (ok, out) = try_stored(false);
    assert!(ok, "{out}");
    let then = format!("decided by code version {}, not this one (", &version[..12]);
    assert!(out.contains(&then), "{out}");

    let page = dir.path().join("replay.html");
    let baseline = before.path().to_string_lossy().to_string();
    let (code, out, err) = replay(&["--baseline", &baseline, "--report", &page.to_string_lossy()]);
    assert_eq!(code, Some(1), "{out}{err}");
    let other = format!("the project at {baseline}");
    assert!(out.contains(&format!("ductus replay: version {} against {other}", env!("CARGO_PKG_VERSION"))), "{out}");
    assert!(out.contains("✗ lab: 4 compared, 1 identical, 3 different"), "{out}");
    assert!(out.contains(&format!("vs {other}: PID-8 differs in 2 message(s) (e.g. message")), "{out}");
    assert!(out.contains("\"U\" → \"F\""), "{out}");
    assert!(out.contains(&format!("vs {other}: decision differs in 1 message(s)")), "{out}");
    assert!(out.contains("\"sent\" → \"filtered (killed: test patient)\""), "{out}");
    assert!(out.contains("vs the kept output: PID-8 differs in 2"), "{out}");
    let note = "note: 8 record(s) were decided by other code than this (";
    assert!(out.contains(note) && out.contains(&format!("{} (8)", &version[..12])), "{out}");
    assert!(
        out.contains("✓ billing: 4 compared, 4 identical"),
        "the clock and the random were pinned on both sides: {out}"
    );
    let html = std::fs::read_to_string(&page).unwrap();
    assert!(html.contains("<h1>Replay report</h1>") && html.contains("sha256:"), "{html}");
    assert!(out.contains(&format!("report: {}", page.display())), "{out}");

    // The same against a Git revision of the project, as JSON.
    let (code, out, err) = replay(&["--baseline", "HEAD", "--json", "--hide-values"]);
    assert_eq!(code, Some(1), "{out}{err}");
    let report: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    assert_eq!(report["other"]["label"], "the project at HEAD", "{report:#}");
    let destinations = &report["interfaces"][0]["destinations"];
    let lab = destinations.as_array().unwrap().iter().find(|d| d["name"] == "lab").unwrap();
    assert_eq!((lab["identical"].as_u64(), lab["different"].as_u64()), (Some(1), Some(3)), "{report:#}");
    let pid8 = lab["differences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["against"] == "other" && g["what"] == "PID-8")
        .unwrap();
    assert_eq!((pid8["count"].as_u64(), pid8["examples"][0]["before"].as_str()), (Some(2), Some("")), "values hidden");
    assert!(report["checksum"].as_str().unwrap().starts_with("sha256:"));

    // Another binary on the same (changed) project: both versions agree, so what differs from the
    // record is drift, not this version's doing; it passes.
    let binary = before.path().join(if cfg!(windows) { "other-ductus.exe" } else { "other-ductus" });
    std::fs::copy(env!("CARGO_BIN_EXE_ductus"), &binary).unwrap();
    let (code, out, err) = replay(&["--against", &binary.to_string_lossy()]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains(&format!("against version {} ({})", env!("CARGO_PKG_VERSION"), binary.display())), "{out}");
    assert!(out.contains("⚠ lab: 4 compared, 1 identical, 3 drift"), "{out}");
    assert!(out.contains("(drift: the other version does the same)"), "{out}");

    // A write isn't made in a replay: those messages can't be compared.
    edit(
        &code_file,
        "export async function toBilling(m: Message) {",
        "export async function toBilling(m: Message) {\n  await db(\"billing\").execute(\"INSERT INTO charges VALUES ($1)\", [m.PID[3][1]]);",
    );
    let (code, out, err) = replay(&["--against", "stored", "--interface", &name]);
    assert_eq!(code, Some(1), "lab still differs: {out}{err}");
    assert!(out.contains("⚠ billing: 4 compared, 4 not comparable"), "{out}");
    assert!(out.contains("writes to database `billing`: not made in a replay"), "{out}");
    let (code, out, _) = replay(&["--against", "stored", "--interface", "nope"]);
    assert_eq!(code, Some(1));
    assert!(out.is_empty());
}

/// `git` in `dir` as a test person, line ends as written.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "core.autocrlf=false", "-c", "user.name=Ann Example", "-c", "user.email=ann@example.org"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `ductus release …` in `dir`, as JSON; panics with its output when it fails.
fn release_json(dir: &Path, args: &[&str]) -> serde_json::Value {
    let (ok, out) = without_a_database(dir, &[&["release", "--json"], args].concat());
    assert!(ok, "{out}");
    let start = out.find("{\n").unwrap_or_else(|| panic!("no JSON: {out}"));
    serde_json::from_str(&out[start..]).unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// A release project in git: one interface (`rel-<nanos>`, so the shared test database has no
/// other) whose destination's code imports a shared file, with its tests and a fixture.
fn release_project(port: u16) -> (tempfile::TempDir, String) {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("rel-{nanos}");
    let yaml = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  lab: {{ file: {{ dir: out/lab }}, script: lab.ts }}\n"
    );
    let dir = project(&[
        (".gitignore", "out/\n*.key\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (format!("interfaces/{name}/interface.yaml").as_str(), yaml.as_str()),
        (
            format!("interfaces/{name}/lab.ts").as_str(),
            "import type { Message } from \"@ductus/sdk\";\nimport { LAB } from \"../../lib/codes.ts\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", LAB);\n  return m;\n}\n",
        ),
        (
            format!("interfaces/{name}/lab.test.ts").as_str(),
            "import { parseHl7, test, expect } from \"@ductus/sdk\";\nimport { transform } from \"./lab.ts\";\n\ntest(\"sends to the lab\", () => {\n  expect(transform(parseHl7(\"MSH|^~\\\\&|A|B|C|D|20260101||ADT^A01|1|P|2.5\\r\")).get(\"MSH-5\")).toBe(\"LAB\");\n});\n",
        ),
        (
            format!("interfaces/{name}/fixtures/a01.hl7").as_str(),
            "MSH|^~\\&|A|B|C|D|20260101||ADT^A01|1|P|2.5\rPID|1||42\r",
        ),
        ("lib/codes.ts", "export const LAB: string = \"LAB\";\n"),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    (dir, name)
}

/// `ductus release` (0.7.4.3.2): HEAD's files, every interface's code version, the project
/// version, the commit with its history, the tests' result, who and why; the same commit gives the
/// same id; uncommitted files, a private key and code from outside the project are refused.
#[test]
fn a_release_is_the_commit_with_its_versions_and_tests() {
    let (dir, name) = release_project(free_port());
    let made = release_json(dir.path(), &["-m", "first release"]);
    let id = made["id"].as_str().unwrap();
    assert_eq!(id.len(), 64);
    let file = std::path::PathBuf::from(made["file"].as_str().unwrap());
    // The project's real path without canonicalize's `\\?\` (Windows prints paths without it; the
    // temporary folder's path as given may use 8.3 names, `RUNNER~1`, where the printed one doesn't).
    let canonical = std::fs::canonicalize(dir.path()).unwrap();
    let canonical = canonical.to_string_lossy();
    let root = std::path::PathBuf::from(canonical.strip_prefix(r"\\?\").unwrap_or(&canonical));
    assert!(file.starts_with(root.join(".ductus").join("releases")), "{file:?} in {root:?}");
    assert!(file.to_string_lossy().ends_with(&format!("-{}.tar.gz", &id[..12])));
    assert_eq!(made["git"]["commit"], git(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(made["git"]["commits"], 1);
    assert_eq!(made["made"]["reason"], "first release");
    assert_eq!((made["tests"]["ran"].as_bool(), made["tests"]["passed"].as_u64()), (Some(true), Some(1)));
    let interface = &made["interfaces"][&name];
    let files: Vec<&str> = interface["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(
        files,
        [format!("interfaces/{name}/interface.yaml"), format!("interfaces/{name}/lab.ts"), "lib/codes.ts".into()]
    );
    assert_eq!(interface["parts"]["destinations"]["lab"].as_array().unwrap().len(), 2);
    assert_eq!(
        made["project_version"]["files"],
        serde_json::json!(["ductus.yaml", "environments/dev.yaml", "environments/prod.yaml"])
    );
    // The version is the one `try` (and so a start) computes from the project folder.
    let (_, tried) = without_a_database(dir.path(), &["try", &name, "--fixture", "a01.hl7", "--json"]);
    let tried: serde_json::Value = serde_json::from_str(&tried).unwrap_or_else(|e| panic!("{e}: {tried}"));
    assert_eq!(tried["trial"]["code_version"], interface["version"]);

    // Read back, it carries exactly the commit's files, texts as written.
    let bundle = ductus_runtime::release::read(&file).unwrap();
    let carried: Vec<&str> = bundle.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(carried.len(), 9, "{carried:?}");
    assert!(!carried.iter().any(|p| p.starts_with(".ductus")));
    assert_eq!(bundle.ancestry.len(), 20);

    // Made again, the same id (the manifest's time and the file's bytes may differ); `--out dist/`
    // makes the folder.
    let again = release_json(dir.path(), &["--no-tests", "--out", "dist/"]);
    assert_eq!(again["id"], id);
    assert!(again["file"].as_str().unwrap().starts_with("dist"), "{again:#}");
    std::fs::remove_dir_all(dir.path().join("dist")).unwrap();

    // A change not committed: refused, named; carried with --uncommitted, said.
    edit(&dir.path().join("lib/codes.ts"), "\"LAB\"", "\"LAB2\"");
    let (ok, out) = without_a_database(dir.path(), &["release"]);
    assert!(!ok && out.contains("1 file(s) in the project aren't committed") && out.contains("lib/codes.ts"), "{out}");
    assert!(out.contains("--uncommitted"), "{out}");
    let (ok, out) = without_a_database(dir.path(), &["release", "--uncommitted", "--no-tests"]);
    assert!(ok && out.contains("⚠ carries 1 uncommitted file(s)"), "{out}");
    let dirty = release_json(dir.path(), &["--uncommitted", "--no-tests"]);
    assert_ne!(dirty["id"], id);
    assert_eq!(dirty["uncommitted"], serde_json::json!(["lib/codes.ts"]));
    assert_ne!(dirty["interfaces"][&name]["version"], interface["version"]);
    git(dir.path(), &["checkout", "--", "lib/codes.ts"]);

    // A failing test: no release.
    edit(&dir.path().join(format!("interfaces/{name}/lab.test.ts")), "toBe(\"LAB\")", "toBe(\"X\")");
    git(dir.path(), &["commit", "-qam", "a failing test"]);
    let (ok, out) = without_a_database(dir.path(), &["release"]);
    assert!(!ok && out.contains("1 test(s) failed: no release made") && out.contains("sends to the lab"), "{out}");
    git(dir.path(), &["revert", "--no-edit", "HEAD"]);

    // A private key committed (forced past .gitignore): refused, named.
    std::fs::write(dir.path().join("client.pem"), "-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n")
        .unwrap();
    git(dir.path(), &["add", "client.pem"]);
    git(dir.path(), &["commit", "-qm", "oops"]);
    let (ok, out) = without_a_database(dir.path(), &["release"]);
    assert!(!ok && out.contains("private key in the clear") && out.contains("client.pem"), "{out}");
    git(dir.path(), &["rm", "-q", "client.pem"]);
    git(dir.path(), &["commit", "-qm", "no key"]);

    // A file the code imports, never added to git: new, so not committed; with --uncommitted it's
    // carried. Ignored instead, the release can't load the code, and says why.
    std::fs::write(dir.path().join("lib/extra.ts"), "export const E = 1;\n").unwrap();
    let lab = dir.path().join(format!("interfaces/{name}/lab.ts"));
    let original = std::fs::read_to_string(&lab).unwrap();
    std::fs::write(&lab, format!("import {{ E }} from \"../../lib/extra.ts\";\nexport const e = E;\n{original}"))
        .unwrap();
    git(dir.path(), &["commit", "-qam", "imports extra"]);
    let (ok, out) = without_a_database(dir.path(), &["release", "--no-tests"]);
    assert!(!ok && out.contains("aren't committed") && out.contains("lib/extra.ts"), "{out}");
    std::fs::write(dir.path().join(".gitignore"), "out/\n*.key\n*.log\nlib/extra.ts\n").unwrap();
    git(dir.path(), &["commit", "-qam", "ignore extra"]);
    let (ok, out) = without_a_database(dir.path(), &["release", "--no-tests"]);
    assert!(!ok && out.contains("a file it imports must be committed"), "{out}");
    assert!(!out.contains("ductus-release-"), "the temporary copy's path shows: {out}");
    std::fs::write(&lab, &original).unwrap();
    std::fs::remove_file(dir.path().join("lib/extra.ts")).unwrap();
    git(dir.path(), &["commit", "-qam", "no extra"]);

    // Code imported from outside the project (by an absolute path): refused as it loads (0.9.3;
    // before, it loaded and the release's check of the files refused it).
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().unwrap();
        let shared = elsewhere.path().join("shared.ts");
        std::fs::write(&shared, "export const X = 1;\n").unwrap();
        let lab = dir.path().join(format!("interfaces/{name}/lab.ts"));
        let text = std::fs::read_to_string(&lab).unwrap();
        std::fs::write(&lab, format!("import {{ X }} from \"{}\";\nexport const y = X;\n{text}", shared.display()))
            .unwrap();
        git(dir.path(), &["commit", "-qam", "shared from elsewhere"]);
        let (ok, out) = without_a_database(dir.path(), &["release", "--no-tests"]);
        assert!(!ok && out.contains("outside the project") && out.contains(&shared.display().to_string()), "{out}");
    }
}

/// Deploys (0.7.4.4.1): an engine in release mode starts with nothing deployed (no interfaces, its
/// API up); `ductus deploy` stores Ann's release, runs the gate and hands over to an engine running
/// it. Bob's release (Ann's commit in its history) deploys over hers. Ann's next release, from a
/// branch without Bob's commit, is refused naming his work; checked, then forced, it reuses that
/// check (the pre-run) and the new engine records the warning. Bob's release from a squashed
/// history is accepted over Ann's version once a deploy brought it from his (0.7.5). A
/// folder-mode engine refuses deploys, saying how to switch.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_release_deploys_through_the_handover_and_wont_undo_a_colleagues_work() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, api) = (free_port(), free_port());
    let (dir, name) = release_project(mllp);
    // An environment of its own: a check is reused only while nothing was deployed to its
    // environment on this database since, and other tests deploy to `prod` meanwhile.
    std::fs::write(dir.path().join("environments/colleagues.yaml"), "variables: {}\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "an environment of its own"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let work = tempfile::tempdir().unwrap();
    let (control, releases) = (work.path().join("control"), work.path().join("releases"));
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token = |who: &str| {
        let token_name = format!("{name}-{who}");
        let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
        let (ok, out) = ductus(dir.path(), &args);
        assert!(ok, "{out}");
        out.lines().next().unwrap().to_string()
    };
    let _tokens = Tokens::new(["ann", "bob"].map(|who| format!("{name}-{who}")));
    let (ann, bob) = (token("ann"), token("bob"));
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |token: &str, args: &[&str]| -> (bool, String) {
        let out = Command::new(bin)
            .arg("deploy")
            .args(args)
            .args(["--to", &to])
            .env("DUCTUS_API_TOKEN", token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    // The engine running the interface now (a deploy's handover started it, not this test).
    let running = async || -> Terminate {
        for _ in 0..100 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&name)) {
                return Terminate(e.pid as u32);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {name}");
    };

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "colleagues", "--threads", "1", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    assert!(read(&log).contains("nothing is deployed to this environment yet"), "{}", read(&log));

    // Ann's first release: stored, gated, handed over.
    let a = release_json(dir.path(), &["-m", "first"]);
    let a_file = a["file"].as_str().unwrap();
    let (ok, out) = deploy(&ann, &[a_file]);
    assert!(!ok && out.contains("say why"), "{out}");
    let (ok, out) = deploy(&ann, &[a_file, "-m", "first deploy"]);
    assert!(ok, "{out}\n{}", read(&log));
    assert!(out.contains("release ") && out.contains("was stored on the engine before"), "{out}");
    assert!(out.contains("gate: passed") && out.contains("✓ handed over to ductus"), "{out}");
    assert!(out.contains(&format!("  {name} new here")), "{out}");
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let engine = running().await;
    let a_id = a["id"].as_str().unwrap();
    assert!(releases.join(a_id).join(".ductus-release").is_file(), "unpacked, with its marker");
    let got: serde_json::Value = reqwest::Client::new()
        .get(format!("{to}/api/v1/engine"))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let d = &got["deployment"];
    assert_eq!((d["release"].as_str(), d["reason"].as_str()), (Some(a_id), Some("first deploy")), "{got}");
    assert_eq!(d["by"], format!("{name}-ann"), "{got}");
    assert_eq!(d["git_commit"], a["git"]["commit"], "the release's commit: {got}");

    // The engine running the interface is still `engine` (a deploy in place).
    let same = async |engine: &Terminate| {
        let now = running().await;
        let pid = now.0;
        std::mem::forget(now); // the same process: `engine` stops it
        assert_eq!(pid, engine.0, "the same engine runs it");
    };

    // Bob's change, on a branch from Ann's commit: deployed over hers, no warning. Code only, so
    // in place (0.7.5): the same engine, a deployment `deploy`.
    git(dir.path(), &["checkout", "-qb", "bob"]);
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // bob\n").unwrap();
    git(dir.path(), &["commit", "-qam", "bob's change"]);
    let b = release_json(dir.path(), &["-m", "bob"]);
    let (ok, out) = deploy(&bob, &[b["file"].as_str().unwrap(), "-m", "bob's change"]);
    assert!(ok && !out.contains("⚠"), "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {name}: code (in place)")) && out.contains("✓ applied in place"), "{out}");
    same(&engine).await;
    let got: serde_json::Value = reqwest::Client::new()
        .get(format!("{to}/api/v1/engine"))
        .bearer_auth(&bob)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let d = &got["deployment"];
    assert_eq!((d["how"].as_str(), d["release"].as_str()), (Some("deploy"), b["id"].as_str()), "{got}");
    assert_eq!((d["by"].as_str(), d["changed"].as_u64()), (Some(format!("{name}-bob").as_str()), Some(1)), "{got}");
    assert_eq!(got["releases"]["running"], b["id"], "{got}");

    // Ann's next release, from main without Bob's commit: refused, naming his work.
    git(dir.path(), &["checkout", "-q", "main"]);
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // ann\n").unwrap();
    git(dir.path(), &["commit", "-qam", "ann's change"]);
    let c = release_json(dir.path(), &["-m", "ann again"]);
    let c_file = c["file"].as_str().unwrap();
    let (ok, out) = deploy(&ann, &[c_file, "-m", "ann's change"]);
    assert!(!ok, "{out}");
    assert!(out.contains(&format!("✗ would undo {name}:")) && out.contains(&format!("by {name}-bob")), "{out}");
    assert!(out.contains("which this release's history doesn't have") && out.contains("✗ refused"), "{out}");
    assert!(!out.contains("gate:"), "refused before the gate runs: {out}");
    assert!(engine.alive(), "the engine goes on");

    // Checked, then forced: the check is reused, the warning recorded.
    let check: serde_json::Value = reqwest::Client::new()
        .post(format!("{to}/api/v1/releases/{}/check", c["id"].as_str().unwrap()))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(check["ok"], true, "{check:#}");
    let (ok, out) = deploy(&ann, &[c_file, "--force", "-m", "bob's change goes out next week", "--json"]);
    assert!(ok, "{out}\n{}", read(&log));
    let report: serde_json::Value = serde_json::from_str(&out[out.find("{\n").unwrap()..]).unwrap();
    assert_eq!(
        (report["forced"].as_bool(), report["gate"]["reused"].as_bool()),
        (Some(true), Some(true)),
        "{report:#}"
    );
    assert_eq!(report["gate"]["check"]["id"], check["id"], "{report:#}");
    let warning = report["changes"][0]["warning"].as_str().unwrap_or_default();
    assert!(warning.contains(&format!("by {name}-bob")), "{report:#}");
    assert_eq!(report["applied"], "in_place", "{report:#}");
    same(&engine).await;

    // A rewritten history (0.7.5): Bob squashes main into a new root commit. His first release
    // from it leaves the interface as it runs (only a note changed), so it's deployed without a
    // check and records his commit (in place, with nothing to apply: a note isn't code, nor one of
    // the project's own files); his next one changes it, over Ann's version from a commit the
    // squash doesn't have, and is accepted: a deploy brought that version from his history.
    git(dir.path(), &["checkout", "-q", "--orphan", "squashed"]);
    std::fs::write(dir.path().join("notes.md"), "squashed\n").unwrap();
    git(dir.path(), &["add", "notes.md"]);
    git(dir.path(), &["commit", "-qm", "one commit"]);
    let s = release_json(dir.path(), &["-m", "squashed"]);
    let (ok, out) = deploy(&bob, &[s["file"].as_str().unwrap(), "-m", "the squash"]);
    assert!(ok && !out.contains("⚠"), "{out}\n{}", read(&log));
    assert!(out.contains("✓ applied in place: no interface's code or settings changed"), "{out}");
    same(&engine).await;
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // bob, squashed\n").unwrap();
    git(dir.path(), &["commit", "-qam", "bob's change after the squash"]);
    let t = release_json(dir.path(), &["-m", "bob after the squash"]);
    let (ok, out) = deploy(&bob, &[t["file"].as_str().unwrap(), "-m", "bob's change again", "--json"]);
    assert!(ok, "{out}\n{}", read(&log));
    let report: serde_json::Value = serde_json::from_str(&out[out.find("{\n").unwrap()..]).unwrap();
    assert_eq!(report["replaces"], serde_json::json!({}), "{report:#}");
    assert_eq!(report["changes"][0]["warning"], serde_json::Value::Null, "{report:#}");
    same(&engine).await;
    drop(engine);
    let unpacked = std::fs::read_dir(&releases).unwrap().flatten().filter(|e| e.file_name().len() == 64).count();
    assert!(unpacked <= 3, "the running release and the two used last are kept: {unpacked}");

    // A folder-mode engine refuses deploys, saying how to switch.
    let (folder, folder_log) = start_engine(dir.path(), &db, Some(api), "folder.log");
    assert!(wait_for_log(&folder_log, "started interfaces=", 60), "{}", read(&folder_log));
    let (ok, out) = deploy(&ann, &[a_id, "-m", "again"]);
    assert!(!ok && out.contains("(folder mode)") && out.contains("DUCTUS_RELEASES"), "{out}");
    drop(folder);
}

/// A deploy in place under traffic (0.7.5.1): interfaces A and B both receive while a release
/// that changes only A's code is deployed. The same engine runs both after; neither sender is
/// refused, retried or dropped; every message is delivered once; B's deliveries were all decided
/// by the code B ran before (it was never replaced); A's switch to the new version, and every A
/// message received after the deploy answered is decided by it, recorded with the deploy's reason.
/// Then (0.7.5.2.1) an interface fed by a route from A is added in place and removed in place,
/// and two with sources of their own (MLLP, respond-mode HTTP) while B receives.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_deploy_in_place_changes_one_interface_while_another_sends() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (port_a, port_b, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (a, b) = (format!("ipa-{nanos}"), format!("ipb-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    // Outside the project: each release runs from its own unpacked folder.
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let interface = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  out: {{ file: {{ dir: '{}' }}, script: tag.ts }}\n",
            out_dir(name).display()
        )
    };
    let tag = "import type { Message } from \"@ductus/sdk\";\nimport { TAG } from \"./value.ts\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", TAG);\n  return m;\n}\n";
    let test = "import { parseHl7, test, expect } from \"@ductus/sdk\";\nimport { transform } from \"./tag.ts\";\nimport { TAG } from \"./value.ts\";\n\ntest(\"tags it\", () => {\n  expect(transform(parseHl7(\"MSH|^~\\\\&|A|B|C|D|20260101||ADT^A01|1|P|2.5\\r\")).get(\"MSH-5\")).toBe(TAG);\n});\n";
    let (a_yaml, b_yaml) = (interface(&a, port_a), interface(&b, port_b));
    let files = |name: &str, file: &str| format!("interfaces/{name}/{file}");
    let dir = project(&[
        (".gitignore", "out/\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (files(&a, "interface.yaml").as_str(), a_yaml.as_str()),
        (files(&a, "tag.ts").as_str(), tag),
        (files(&a, "tag.test.ts").as_str(), test),
        (files(&a, "value.ts").as_str(), "export const TAG = \"A1\";\n"),
        (files(&b, "interface.yaml").as_str(), b_yaml.as_str()),
        (files(&b, "tag.ts").as_str(), tag),
        (files(&b, "tag.test.ts").as_str(), test),
        (files(&b, "value.ts").as_str(), "export const TAG = \"B1\";\n"),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let (control, releases) = (work.path().join("control"), work.path().join("releases"));
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{a}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
    let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |args: &[&str]| -> (bool, String) {
        let out = Command::new(bin)
            .arg("deploy")
            .args(args)
            .args(["--to", &to])
            .env("DUCTUS_API_TOKEN", &token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let running = async || -> u32 {
        for _ in 0..600 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&a) && e.interfaces.contains(&b)) {
                return e.pid as u32;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {a} and {b}");
    };

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "2", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));

    // The first release: both new, by the handover (the engine before ran nothing).
    let one = release_json(dir.path(), &["-m", "first"]);
    let (ok, out) = deploy(&[one["file"].as_str().unwrap(), "-m", "both interfaces"]);
    assert!(ok && out.contains("✓ handed over"), "{out}\n{}", read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let engine = Terminate(running().await);

    // A's code changes; B's doesn't. Its release is made before the traffic (making it isn't what's
    // tested).
    std::fs::write(dir.path().join(files(&a, "value.ts")), "export const TAG = \"A2\";\n").unwrap();
    git(dir.path(), &["commit", "-qam", "A tags A2"]);
    let two = release_json(dir.path(), &["-m", "A2"]);

    // Both under traffic: 50 a second for 8 s each, A's numbered apart from B's. Under check.sh's
    // load the deploy (its gate runs at a lower priority) could answer after the last message, so
    // A also gets `EACH` of its own once it answered (2026-12-05).
    const COUNT: usize = 400;
    const EACH: usize = 20;
    const A_ALL: usize = COUNT + EACH;
    let send_n = |port: u16, offset: &str, count: usize| {
        Command::new(bin)
            .args(["gen", "--to", &format!("127.0.0.1:{port}"), "--count", &count.to_string(), "--rate", "50"])
            .args(["--patients", "20", "--offset", offset])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    // The later rounds: 400 each (8 s).
    let send = |port: u16, offset: &str| send_n(port, offset, 400);
    let (send_a, send_b) = (send_n(port_a, "0", COUNT), send_n(port_b, "100000", COUNT));
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    // Deployed in place, the same engine.
    let (ok, out) = deploy(&[two["file"].as_str().unwrap(), "-m", "A tags A2", "--in-place-only"]);
    let answered = chrono::Utc::now();
    assert!(ok, "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {a}: code (in place)")) && out.contains("✓ applied in place"), "{out}");
    assert!(!out.contains(&format!("· {b}")), "B isn't changed: {out}");
    assert_eq!(running().await, engine.0, "the same engine runs both");
    let more = send_n(port_a, "50000", EACH);
    let more = tokio::task::spawn_blocking(move || more.wait_with_output().unwrap()).await.unwrap();
    assert!(more.status.success(), "{}", String::from_utf8_lossy(&more.stderr));

    // Every message sent and delivered once; nothing refused, retried or dropped.
    let sent = |child: std::process::Child| {
        let out = child.wait_with_output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}");
        said
    };
    let (said_a, said_b) = tokio::task::spawn_blocking(move || (sent(send_a), sent(send_b))).await.unwrap();
    for said in [&said_a, &said_b] {
        assert!(said.contains(&format!("sent {COUNT} messages")), "{said}");
        assert!(said.contains("retries 0, rejected 0, refused 0, dropped 0"), "{said}");
    }
    let delivered = |name: &str| std::fs::read_dir(out_dir(name)).map_or(0, |d| d.count());
    for _ in 0..600 {
        if delivered(&a) >= A_ALL && delivered(&b) >= COUNT {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!((delivered(&a), delivered(&b)), (A_ALL, COUNT), "each message delivered once");

    // What decided each delivery: B one version throughout; A the old, then the new.
    let decided = async |name: &str| {
        let (mut rows, mut before) = (Vec::new(), None);
        loop {
            let page = ductus_store::Browse { interface: name, status: None, before, limit: 200 };
            let messages = store.browse(&page).await.unwrap();
            let Some(last) = messages.last() else { break };
            before = Some(last.id);
            for m in &messages {
                let at = ductus_store::MessageRef { id: m.id, received_at: m.received_at };
                let d = store.deliveries(at).await.unwrap().remove(0);
                assert_eq!(d.status, ductus_store::Status::Sent, "{name} message {}", m.id);
                let version = d.code_version.as_deref().map(ductus_runtime::code::hex).expect("decided by code");
                rows.push((m.id, m.received_at, version, d.deployed_reason));
            }
        }
        rows.sort_by_key(|r| r.0);
        rows
    };
    let versions = |rows: &[(i64, chrono::DateTime<chrono::Utc>, String, Option<String>)]| {
        let mut v: Vec<String> = rows.iter().map(|r| r.2.clone()).collect();
        v.dedup();
        v
    };
    let (rows_a, rows_b) = (decided(&a).await, decided(&b).await);
    assert_eq!(versions(&rows_b).len(), 1, "B was never replaced: {:?}", versions(&rows_b));
    assert!(rows_b.iter().all(|r| r.3.as_deref() == Some("both interfaces")), "B's version came with the first deploy");
    let switched = versions(&rows_a);
    assert!(switched.len() >= 2, "A ran the old code, then the new: {switched:?}");
    let new = switched.last().unwrap();
    // After the deploy answered, every message A receives is decided by the new code.
    let after: Vec<_> = rows_a.iter().filter(|r| r.1 > answered).collect();
    assert!(!after.is_empty(), "A received messages after the deploy");
    for r in &after {
        assert_eq!((&r.2, r.3.as_deref()), (new, Some("A tags A2")), "message {} after the deploy", r.0);
    }
    let tags = |name: &str, tag: &str| {
        std::fs::read_dir(out_dir(name))
            .unwrap()
            .flatten()
            .filter(|f| read(&f.path()).contains(&format!("|{tag}|")))
            .count()
    };
    assert_eq!(tags(&b, "B1"), COUNT, "B's code is what it was");
    assert_eq!(tags(&a, "A1") + tags(&a, "A2"), A_ALL, "A's messages: some A1, then A2");
    assert!(tags(&a, "A2") >= after.len(), "A2 from the new code");

    // An interface added in place (0.7.5.2.1): C, fed by a route from A (no source of its own),
    // claimed by this engine, receiving what A routes, recorded with the deploy; then removed in
    // place, its claim given back. The engine and B never restart.
    let c = format!("ipc-{nanos}");
    let routed = format!("{a_yaml}  {c}: {{ interface: {c} }}\n");
    let c_yaml = format!(
        "name: {c}\nsource: internal\ndestinations:\n  out: {{ file: {{ dir: '{}' }} }}\n",
        out_dir(&c).display()
    );
    std::fs::create_dir_all(dir.path().join(format!("interfaces/{c}"))).unwrap();
    std::fs::write(dir.path().join(files(&c, "interface.yaml")), &c_yaml).unwrap();
    std::fs::write(dir.path().join(files(&a, "interface.yaml")), &routed).unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "A routes to C"]);
    let three = release_json(dir.path(), &["-m", "C added"]);
    let (ok, out) = deploy(&[three["file"].as_str().unwrap(), "-m", "C added", "--in-place-only"]);
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {c}: added (in place)")), "{out}");
    assert_eq!(running().await, engine.0, "the same engine runs A and B");
    let owner = store.live_engines().await.unwrap().into_iter().find(|e| e.pid as u32 == engine.0).unwrap();
    assert!(owner.interfaces.contains(&c), "C is claimed by the engine that runs it: {:?}", owner.interfaces);
    let more = send(port_a, "200000");
    let said = tokio::task::spawn_blocking(move || sent(more)).await.unwrap();
    assert!(said.contains("sent 400 messages"), "{said}");
    for _ in 0..600 {
        if delivered(&c) >= 400 && delivered(&a) >= A_ALL + 400 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!((delivered(&a), delivered(&c)), (A_ALL + 400, 400), "A delivers, and routes each message to C once");
    let c_rows = decided(&c).await;
    assert!(c_rows.iter().all(|r| r.3.as_deref() == Some("C added")), "C's version came with its deploy");

    // C removed (and A's route to it): in place too; C's claim given back.
    std::fs::remove_dir_all(dir.path().join(format!("interfaces/{c}"))).unwrap();
    std::fs::write(dir.path().join(files(&a, "interface.yaml")), &a_yaml).unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "C gone"]);
    let four = release_json(dir.path(), &["-m", "C removed"]);
    let (ok, out) = deploy(&[four["file"].as_str().unwrap(), "-m", "C removed", "--in-place-only"]);
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {c}: removed (in place)")), "{out}");
    assert_eq!(running().await, engine.0, "the same engine still");
    let owner = store.live_engines().await.unwrap().into_iter().find(|e| e.pid as u32 == engine.0).unwrap();
    assert!(!owner.interfaces.contains(&c), "C's claim given back: {:?}", owner.interfaces);

    // Interfaces with sources of their own, added in place while B receives (0.7.5.2.1): D on an
    // MLLP port of its own, E answering HTTP in respond mode on a port of its own. Each takes
    // traffic at once; then both are removed in place and their ports close. B never notices.
    let (d, e) = (format!("ipd-{nanos}"), format!("ipe-{nanos}"));
    let (port_d, port_e) = (free_port(), free_port());
    let e_yaml = format!(
        "name: {e}\nsource: {{ http: {{ host: 127.0.0.1, port: {port_e}, path: /hello, method: GET, mode: respond }} }}\nformat: text\nscript: hello.ts\n"
    );
    let hello = "import type { HttpRequest } from \"@ductus/sdk\";\n\nexport function transform(req: HttpRequest) {\n  return `hello ${req.query.name ?? \"world\"}`;\n}\n";
    let new_files = [
        (&d, "interface.yaml", interface(&d, port_d)),
        (&d, "tag.ts", tag.to_string()),
        (&d, "value.ts", "export const TAG = \"D1\";\n".to_string()),
        (&e, "interface.yaml", e_yaml),
        (&e, "hello.ts", hello.to_string()),
    ];
    for (name, file, text) in &new_files {
        std::fs::create_dir_all(dir.path().join(format!("interfaces/{name}"))).unwrap();
        std::fs::write(dir.path().join(files(name, file)), text).unwrap();
    }
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "D and E"]);
    let five = release_json(dir.path(), &["-m", "D and E added"]);
    let during = send(port_b, "300000");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let (ok, out) = deploy(&[five["file"].as_str().unwrap(), "-m", "D and E added", "--in-place-only"]);
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    for name in [&d, &e] {
        assert!(out.contains(&format!("· {name}: added (in place)")), "{out}");
    }
    assert_eq!(running().await, engine.0, "the same engine runs A and B");
    let to_d = send(port_d, "400000");
    let answer = reqwest::get(format!("http://127.0.0.1:{port_e}/hello?name=Todd")).await.unwrap();
    assert_eq!(answer.text().await.unwrap(), "hello Todd", "E answers from its first request");
    let (said_d, said_b) = tokio::task::spawn_blocking(move || (sent(to_d), sent(during))).await.unwrap();
    for said in [&said_d, &said_b] {
        assert!(said.contains("sent 400 messages"), "{said}");
        assert!(said.contains("retries 0, rejected 0, refused 0, dropped 0"), "{said}");
    }
    for _ in 0..600 {
        if delivered(&d) >= 400 && delivered(&b) >= COUNT + 400 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!((delivered(&d), delivered(&b)), (400, COUNT + 400), "D delivers each message once; B went on");

    // Both removed in place: their ports closed by the time the deploy answers.
    for name in [&d, &e] {
        std::fs::remove_dir_all(dir.path().join(format!("interfaces/{name}"))).unwrap();
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "D and E gone"]);
    let six = release_json(dir.path(), &["-m", "D and E removed"]);
    let (ok, out) = deploy(&[six["file"].as_str().unwrap(), "-m", "D and E removed", "--in-place-only"]);
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    for name in [&d, &e] {
        assert!(out.contains(&format!("· {name}: removed (in place)")), "{out}");
    }
    assert_eq!(running().await, engine.0, "the same engine still");
    for port in [port_d, port_e] {
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "port {port} closed with its interface");
    }

    drop(engine);
}

/// Sources changed in place (0.7.5.2.2), one engine throughout. While a sender sends to M's
/// MLLP port and a caller posts to H1's HTTP route, one deploy moves M to another port, moves
/// F's pickup to another folder, moves H2's route on the port it shares with H1, and adds H3
/// beside them: M's sender gets an ACK for everything it sent to the old port, finds it closed,
/// and goes on at the new one (open before the old closed) without a refusal; every message is
/// delivered once; H1's caller never sees an error. A second deploy narrows M's `allow:` (its
/// open connection is closed after its message, a new one refused unread) and removes H2 from
/// the shared port (its route answers 404, H1's goes on).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn sources_change_in_place_while_their_senders_send() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (p0, p1, ph, api) = (free_port(), free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let [m, f, h1, h2, h3] = ["m", "f", "h1", "h2", "h3"].map(|n| format!("sc{n}-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let folder = |name: &str| work.path().join(name);
    let to_file = |name: &str| format!("destinations:\n  out: {{ file: {{ dir: '{}' }} }}\n", out_dir(name).display());
    let mllp = |port: u16, allow: &str| {
        format!("name: {m}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port}{allow} }} }}\n{}", to_file(&m))
    };
    let pickup = |dir: &str| {
        format!(
            "name: {f}\nsource: {{ file: {{ dir: '{}', poll: 100ms }} }}\nformat: text\n{}",
            folder(dir).display(),
            to_file(&f)
        )
    };
    let http = |name: &str, path: &str| {
        format!(
            "name: {name}\nsource: {{ http: {{ host: 127.0.0.1, port: {ph}, path: {path} }} }}\nformat: text\n{}",
            to_file(name)
        )
    };
    for dir in ["in1", "in2"] {
        std::fs::create_dir_all(folder(dir)).unwrap();
    }
    let yaml = |name: &str| format!("interfaces/{name}/interface.yaml");
    let dir = project(&[
        (".gitignore", "out/\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (yaml(&m).as_str(), mllp(p0, "").as_str()),
        (yaml(&f).as_str(), pickup("in1").as_str()),
        (yaml(&h1).as_str(), http(&h1, "/one").as_str()),
        (yaml(&h2).as_str(), http(&h2, "/two").as_str()),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{m}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
    let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |file: &serde_json::Value, why: &str| -> (bool, String) {
        let out = Command::new(bin)
            .args(["deploy", file["file"].as_str().unwrap(), "-m", why, "--in-place-only", "--to", &to])
            .env("DUCTUS_API_TOKEN", &token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let running = async || -> u32 {
        for _ in 0..600 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&m) && e.interfaces.contains(&h1)) {
                return e.pid as u32;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {m} and {h1}");
    };
    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let releases = work.path().join("releases");
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "2", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", work.path().join("control"))
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let one = release_json(dir.path(), &["-m", "first"]);
    let out = Command::new(bin)
        .args(["deploy", one["file"].as_str().unwrap(), "-m", "first", "--to", &to])
        .env("DUCTUS_API_TOKEN", &token)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let engine = Terminate(running().await);
    let delivered = |name: &str| std::fs::read_dir(out_dir(name)).map_or(0, |d| d.count());

    // M's sender: one message at a time to the old port until it closes, then to the new one,
    // 100 more there. A refusal at either port fails the test.
    let moved = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sender = {
        let moved = moved.clone();
        tokio::spawn(async move {
            let timeout = std::time::Duration::from_secs(5);
            let mut client = ductus_mllp::Client::new(format!("127.0.0.1:{p0}"), timeout);
            let (mut seq, mut on_old, mut on_new) = (0u64, 0u64, 0u64);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(90);
            while on_new < 100 {
                assert!(std::time::Instant::now() < until, "the port never moved");
                seq += 1;
                let message = format!("MSH|^~\\&|T|T|R|R|20260101||ADT^A01|SC{seq}|P|2.5\rPID|1||{seq}\r");
                match client.send(message.as_bytes()).await {
                    Ok(ack) => {
                        assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "message {seq}");
                        match moved.load(std::sync::atomic::Ordering::Relaxed) {
                            false => on_old += 1,
                            true => on_new += 1,
                        }
                    }
                    Err(e) if !moved.load(std::sync::atomic::Ordering::Relaxed) => {
                        // Closed after the ACK of the message before: this one wasn't stored.
                        assert_ne!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionRefused,
                            "the old port closed between messages: {e}"
                        );
                        moved.store(true, std::sync::atomic::Ordering::Relaxed);
                        client = ductus_mllp::Client::new(format!("127.0.0.1:{p1}"), timeout);
                        seq -= 1; // sent again
                    }
                    Err(e) => panic!("the new port: {e}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            (seq, on_old)
        })
    };
    // H1's caller: a POST every 10 ms until told to stop; any answer but 202 counts.
    let calling = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let caller = {
        let calling = calling.clone();
        tokio::spawn(async move {
            let client = reqwest::Client::new();
            let (mut sent, mut failed) = (0u32, Vec::new());
            while calling.load(std::sync::atomic::Ordering::Relaxed) {
                sent += 1;
                match client.post(format!("http://127.0.0.1:{ph}/one")).body(format!("call {sent}")).send().await {
                    Ok(r) if r.status() == 202 => {}
                    Ok(r) => failed.push(r.status().to_string()),
                    Err(e) => failed.push(e.to_string()),
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            (sent, failed)
        })
    };
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // M moves port, F folder, H2 path (on the shared port); H3 joins that port.
    std::fs::write(dir.path().join(yaml(&m)), mllp(p1, "")).unwrap();
    std::fs::write(dir.path().join(yaml(&f)), pickup("in2")).unwrap();
    std::fs::write(dir.path().join(yaml(&h2)), http(&h2, "/three")).unwrap();
    std::fs::create_dir_all(dir.path().join(format!("interfaces/{h3}"))).unwrap();
    std::fs::write(dir.path().join(yaml(&h3)), http(&h3, "/four")).unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "sources moved"]);
    let two = release_json(dir.path(), &["-m", "sources moved"]);
    let (ok, out) = deploy(&two, "sources moved");
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    for name in [&m, &f, &h2] {
        assert!(out.contains(&format!("· {name}: source (in place)")), "{out}");
    }
    assert!(out.contains(&format!("· {h3}: added (in place)")), "{out}");
    assert_eq!(running().await, engine.0, "the same engine");
    assert!(std::net::TcpStream::connect(("127.0.0.1", p0)).is_err(), "M's old port closed");
    let (sent_m, on_old) = sender.await.unwrap();
    assert!(on_old > 0, "some went to the old port before it moved");
    for _ in 0..300 {
        if delivered(&m) as u64 >= sent_m {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(delivered(&m) as u64, sent_m, "every message M's sender had an ACK for, delivered once");

    // F reads its new folder, not the old one.
    std::fs::write(folder("in1").join("old.txt"), "left alone").unwrap();
    std::fs::write(folder("in2").join("new.txt"), "picked up").unwrap();
    for _ in 0..100 {
        if delivered(&f) >= 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(delivered(&f), 1, "{}", read(&log));
    assert!(folder("in1").join("old.txt").exists(), "the old folder is no longer read");

    // H2 at its new path, H3 beside it, H1 throughout.
    let post = async |path: &str| -> u16 {
        let answer = reqwest::Client::new().post(format!("http://127.0.0.1:{ph}{path}")).body("x").send();
        answer.await.unwrap().status().as_u16()
    };
    assert_eq!((post("/three").await, post("/four").await, post("/two").await), (202, 202, 404));

    // M's `allow:` narrowed to an address the test doesn't connect from; H2 removed.
    let mut open = ductus_mllp::Client::new(format!("127.0.0.1:{p1}"), std::time::Duration::from_secs(5));
    assert!(open.send(b"MSH|^~\\&|T|T|R|R|20260101||ADT^A01|SCopen|P|2.5\r").await.is_ok(), "open before");
    std::fs::write(dir.path().join(yaml(&m)), mllp(p1, ", allow: [127.0.0.2]")).unwrap();
    std::fs::remove_dir_all(dir.path().join(format!("interfaces/{h2}"))).unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "M narrowed, H2 gone"]);
    let three = release_json(dir.path(), &["-m", "narrowed"]);
    let (ok, out) = deploy(&three, "narrowed");
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(
        out.contains(&format!("· {m}: source (in place)")) && out.contains(&format!("· {h2}: removed (in place)")),
        "{out}"
    );
    assert!(
        open.send(b"MSH|^~\\&|T|T|R|R|20260101||ADT^A01|SCclosed|P|2.5\r").await.is_err(),
        "its open connection closed"
    );
    let mut new = ductus_mllp::Client::new(format!("127.0.0.1:{p1}"), std::time::Duration::from_secs(5));
    assert!(new.send(b"MSH|^~\\&|T|T|R|R|20260101||ADT^A01|SCnew|P|2.5\r").await.is_err(), "a new one refused");
    assert!(read(&log).contains("allow: closing a connection its new list refuses"), "said in the log");
    assert_eq!(post("/three").await, 404, "H2's route is gone");
    calling.store(false, std::sync::atomic::Ordering::Relaxed);
    let (calls, failed) = caller.await.unwrap();
    assert!(calls > 50 && failed.is_empty(), "H1 answered every call ({calls}): {failed:?}");
    assert_eq!(running().await, engine.0, "the same engine still");

    drop(engine);
}

/// The isolate budget (0.7.5.3.3, `isolates.superseded_mb`), set tiny: one pool thread runs A and
/// B (MLLP, queued) and H (HTTP, respond mode); each reload of A passes the budget, so the thread is
/// renewed each time: its interfaces move to a fresh isolate on a new thread, between messages.
/// Under traffic to all three: no sender refused or retried, every message delivered once, H
/// answers every call, A runs each reload's code. H's module-level count starts over at each
/// renewal (it moved to a fresh isolate, its own code unchanged) and at nothing else, and one
/// thread named pool-0 is left (the old ones ended, their isolates with them).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_past_its_budget_of_replaced_code_is_renewed_under_traffic() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (port_a, port_b, port_h) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (a, b, h) = (format!("rna-{nanos}"), format!("rnb-{nanos}"), format!("rnh-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let interface = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  out: {{ file: {{ dir: '{}' }}, script: tag.ts }}\n",
            out_dir(name).display()
        )
    };
    let tag = |t: &str| {
        format!(
            "import type {{ Message }} from \"@ductus/sdk\";\n\nexport function transform(m: Message) {{\n  m.set(\"MSH-5\", \"{t}\");\n  return m;\n}}\n"
        )
    };
    let respond = format!(
        "name: {h}\nsource: {{ http: {{ host: 127.0.0.1, port: {port_h}, path: /h, method: GET, mode: respond }} }}\nformat: text\nscript: count.ts\n"
    );
    let count = "let n = 0;\n\nexport function transform() {\n  n += 1;\n  return `call ${n}`;\n}\n";
    let file = |name: &str, f: &str| format!("interfaces/{name}/{f}");
    let (a_yaml, b_yaml, a_tag, b_tag) = (interface(&a, port_a), interface(&b, port_b), tag("A0"), tag("B1"));
    let dir = project(&[
        (".gitignore", "*.log\n"),
        ("ductus.yaml", "isolates: { superseded_mb: 0.01 }\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (file(&a, "interface.yaml").as_str(), a_yaml.as_str()),
        (file(&a, "tag.ts").as_str(), a_tag.as_str()),
        (file(&b, "interface.yaml").as_str(), b_yaml.as_str()),
        (file(&b, "tag.ts").as_str(), b_tag.as_str()),
        (file(&h, "interface.yaml").as_str(), respond.as_str()),
        (file(&h, "count.ts").as_str(), count),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let control = work.path().join("control");
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let engine = Child(
        Command::new(bin)
            .args(["run", "--root", &dir.path().to_string_lossy(), "--env", "prod", "--threads", "1"])
            .args(["--api-listen", "off"])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "deployed:", 60), "{}", read(&log));
    // The control socket opens at the end of the start; `deployed:` is logged beside it, maybe first.
    assert!(wait_for_path(&control, 30), "no control socket:\n{}", read(&log));
    let pid = engine.0.id();
    let renewed = || read(&log).matches("renewed: its interfaces run in a fresh isolate").count();

    // 12 s each, under which A is reloaded three times.
    let send_n = |port: u16, offset: &str, count: usize| {
        Command::new(bin)
            .args(["gen", "--to", &format!("127.0.0.1:{port}"), "--count", &count.to_string(), "--rate", "50"])
            .args(["--patients", "20", "--offset", offset])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (send_a, send_b) = (send_n(port_a, "0", 600), send_n(port_b, "100000", 600));
    // After each reload, a few more of A's own, waited for: each reload's code takes messages
    // however long the reloads take (under check.sh's load the third came after the 12 s, and
    // A3's code took none: 2026-12-05).
    const EACH: usize = 20;
    // H's caller: a GET every 10 ms until told to stop; each answer's count kept.
    let calling = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let caller = {
        let calling = calling.clone();
        tokio::spawn(async move {
            let client = reqwest::Client::new();
            let (mut counts, mut failed) = (Vec::new(), Vec::new());
            while calling.load(std::sync::atomic::Ordering::Relaxed) {
                match client.get(format!("http://127.0.0.1:{port_h}/h")).send().await {
                    Ok(r) if r.status() == 200 => {
                        let body = r.text().await.unwrap_or_default();
                        counts.push(body.trim_start_matches("call ").parse::<u32>().unwrap_or(0));
                    }
                    Ok(r) => failed.push(r.status().to_string()),
                    Err(e) => failed.push(e.to_string()),
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            (counts, failed)
        })
    };
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // Three reloads of A, each followed by its thread's renewal.
    for round in 1..=3 {
        std::fs::write(dir.path().join(file(&a, "tag.ts")), tag(&format!("A{round}"))).unwrap();
        let out = Command::new(bin)
            .args(["reload", "--json", "-m", &format!("A{round}"), "--control"])
            .arg(&control)
            .env("SUDO_USER", "ann-test")
            .env_remove("RUNTIME_DIRECTORY")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("in_place"), "{said}\n{}", read(&log));
        for _ in 0..100 {
            if renewed() >= round {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(renewed(), round, "renewed after reload {round}:\n{}", read(&log));
        let more = send_n(port_a, &(200_000 + round * 1000).to_string(), EACH);
        let out = tokio::task::spawn_blocking(move || more.wait_with_output().unwrap()).await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    let sent = |child: std::process::Child| {
        let out = child.wait_with_output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}");
        said
    };
    let (said_a, said_b) = tokio::task::spawn_blocking(move || (sent(send_a), sent(send_b))).await.unwrap();
    for said in [&said_a, &said_b] {
        assert!(said.contains("sent 600 messages"), "{said}");
        assert!(said.contains("retries 0, rejected 0, refused 0, dropped 0"), "{said}");
    }
    calling.store(false, std::sync::atomic::Ordering::Relaxed);
    let (counts, failed) = caller.await.unwrap();
    assert!(counts.len() > 100 && failed.is_empty(), "H answered every call ({}): {failed:?}", counts.len());
    let starts_over = counts.windows(2).filter(|w| w[1] < w[0]).count();
    assert_eq!(starts_over, 3, "H's count starts over at each renewal and only then: {counts:?}");

    let outputs = |name: &str| -> Vec<String> {
        std::fs::read_dir(out_dir(name))
            .map(|d| d.flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect())
            .unwrap_or_default()
    };
    for _ in 0..600 {
        if outputs(&a).len() >= 600 + 3 * EACH && outputs(&b).len() >= 600 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (out_a, out_b) = (outputs(&a), outputs(&b));
    assert_eq!((out_a.len(), out_b.len()), (600 + 3 * EACH, 600), "each message delivered once");
    assert!(out_b.iter().all(|m| m.contains("|B1|")), "B ran its code throughout");
    for round in 0..=3 {
        assert!(out_a.iter().any(|m| m.contains(&format!("|A{round}|"))), "A ran A{round}'s code");
    }

    // The old threads ended: one pool-0 is left.
    let pool_threads = || {
        std::fs::read_dir(format!("/proc/{pid}/task"))
            .unwrap()
            .flatten()
            .filter(|t| std::fs::read_to_string(t.path().join("comm")).unwrap_or_default().trim() == "pool-0")
            .count()
    };
    for _ in 0..50 {
        if pool_threads() == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(pool_threads(), 1, "the renewed threads ended");
    drop(engine);
}

/// `ductus reload` (0.7.5.3.1): an engine in folder mode applies the folder in place while A and B
/// receive. A's code imports a shared file (`lib/stamp.ts`); changing it reloads A alone (its
/// version and its output change, the same engine runs both, neither sender refused or retried,
/// every message delivered once, B decided by one version throughout). Over the API (no control
/// socket asked), an interface added in the folder starts and takes messages; removed, it stops.
/// A folder that doesn't load is refused with nothing changed; a changed ductus.yaml is refused
/// with `--in-place-only`, then applied by the handover (a new engine). `ductus history` says
/// "in place by a reload".
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_applies_the_folder_in_place_while_another_interface_sends() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (port_a, port_b, port_c, api) = (free_port(), free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (a, b, c) = (format!("rla-{nanos}"), format!("rlb-{nanos}"), format!("rlc-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let interface = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  out: {{ file: {{ dir: '{}' }}, script: tag.ts }}\n",
            out_dir(name).display()
        )
    };
    let shared = "import type { Message } from \"@ductus/sdk\";\nimport { TAG } from \"../../lib/stamp.ts\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", TAG);\n  return m;\n}\n";
    let own = "import type { Message } from \"@ductus/sdk\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", \"B1\");\n  return m;\n}\n";
    let files = |name: &str, file: &str| format!("interfaces/{name}/{file}");
    let (a_yaml, b_yaml) = (interface(&a, port_a), interface(&b, port_b));
    let dir = project(&[
        (".gitignore", "*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        ("lib/stamp.ts", "export const TAG = \"A1\";\n"),
        (files(&a, "interface.yaml").as_str(), a_yaml.as_str()),
        (files(&a, "tag.ts").as_str(), shared),
        (files(&b, "interface.yaml").as_str(), b_yaml.as_str()),
        (files(&b, "tag.ts").as_str(), own),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let control = work.path().join("control");
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{a}-reloader");
    let _tokens = Tokens::new([token_name.clone()]);
    let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
    let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Over the control socket, or (`api`) the engine's API with the token.
    let reload = |args: &[&str], api_only: bool| -> (bool, serde_json::Value, String) {
        let mut command = Command::new(bin);
        command.arg("reload").args(args).arg("--json").env("SUDO_USER", "ann-test").env_remove("RUNTIME_DIRECTORY");
        match api_only {
            true => command
                .env_remove("DUCTUS_CONTROL")
                .args(["--api", &format!("http://127.0.0.1:{api}")])
                .env("DUCTUS_API_TOKEN", &token),
            false => command.arg("--control").arg(&control),
        };
        let out = command.output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let report = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
        (out.status.success(), report, said)
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let running = async |name: &str| -> Option<u32> {
        let engines = store.live_engines().await.unwrap();
        engines.iter().find(|e| e.interfaces.iter().any(|i| i == name)).map(|e| e.pid as u32)
    };

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--root", &dir.path().to_string_lossy(), "--env", "prod", "--threads", "2"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "deployed:", 60), "{}", read(&log));
    // The control socket opens at the end of the start; `deployed:` is logged beside it, maybe first.
    assert!(wait_for_path(&control, 30), "no control socket:\n{}", read(&log));
    let pid = first.0.id();

    // Nothing changed yet: nothing to apply.
    let (ok, report, said) = reload(&[], false);
    assert!(ok && report["applied"] == "nothing", "{said}\n{}", read(&log));

    // Both under traffic; the shared file A imports changes: A alone, in place.
    let send = |port: u16, count: &str, offset: &str| {
        Command::new(bin)
            .args(["gen", "--to", &format!("127.0.0.1:{port}"), "--count", count, "--rate", "50"])
            .args(["--patients", "20", "--offset", offset])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (send_a, send_b) = (send(port_a, "600", "0"), send(port_b, "600", "100000"));
    // 12 s of traffic: the reload begins at 2 s and, under check.sh's load, can take several to answer.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    std::fs::write(dir.path().join("lib/stamp.ts"), "export const TAG = \"A2\";\n").unwrap();
    let (ok, report, said) = reload(&["-m", "A tags A2"], false);
    let answered = chrono::Utc::now();
    assert!(ok, "{said}\n{}", read(&log));
    assert_eq!(report["applied"], "in_place", "{said}");
    let changed: Vec<&str> =
        report["changes"].as_array().unwrap().iter().map(|c| c["interface"].as_str().unwrap()).collect();
    assert_eq!(changed, [a.as_str()], "A alone: {said}");
    assert!(report["deployment"].is_i64(), "recorded: {said}");
    assert_eq!(running(&b).await, Some(pid), "the same engine runs both");
    // A few more of A's own once it answered: under check.sh's load the reload could answer after
    // the 12 s of traffic, and nothing came after it (2026-12-05).
    const EACH: usize = 20;
    let more = send(port_a, &EACH.to_string(), "50000");
    let more = tokio::task::spawn_blocking(move || more.wait_with_output().unwrap()).await.unwrap();
    assert!(more.status.success(), "{}", String::from_utf8_lossy(&more.stderr));

    let sent = |child: std::process::Child| {
        let out = child.wait_with_output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}");
        said
    };
    let (said_a, said_b) = tokio::task::spawn_blocking(move || (sent(send_a), sent(send_b))).await.unwrap();
    for said in [&said_a, &said_b] {
        assert!(said.contains("sent 600 messages"), "{said}");
        assert!(said.contains("retries 0, rejected 0, refused 0, dropped 0"), "{said}");
    }
    let outputs = |name: &str| -> Vec<String> {
        std::fs::read_dir(out_dir(name))
            .map(|d| d.flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect())
            .unwrap_or_default()
    };
    for _ in 0..600 {
        if outputs(&a).len() >= 600 + EACH && outputs(&b).len() >= 600 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (out_a, out_b) = (outputs(&a), outputs(&b));
    assert_eq!((out_a.len(), out_b.len()), (600 + EACH, 600), "each message delivered once");
    assert!(out_b.iter().all(|m| m.contains("|B1|")), "B ran its code throughout");
    let a2 = out_a.iter().filter(|m| m.contains("|A2|")).count();
    assert!(a2 > 0 && a2 < out_a.len(), "A ran the old code, then the shared file's new text: {a2} of {}", out_a.len());
    // Every A message received after the reload answered: decided by the new version.
    let page = ductus_store::Browse { interface: &a, status: None, before: None, limit: 500 };
    let mut late = 0;
    for m in store.browse(&page).await.unwrap().iter().filter(|m| m.received_at > answered) {
        let at = ductus_store::MessageRef { id: m.id, received_at: m.received_at };
        let d = store.deliveries(at).await.unwrap().remove(0);
        assert_eq!(d.deployed_reason.as_deref(), Some("A tags A2"), "message {}", m.id);
        late += 1;
    }
    assert!(late > 0, "A received messages after the reload");

    // Over the API: C added in the folder starts; removed, it stops (its claim given back).
    let c_yaml = interface(&c, port_c);
    std::fs::create_dir_all(dir.path().join(format!("interfaces/{c}"))).unwrap();
    std::fs::write(dir.path().join(files(&c, "tag.ts")), own).unwrap();
    std::fs::write(dir.path().join(files(&c, "interface.yaml")), &c_yaml).unwrap();
    let (ok, report, said) = reload(&["-m", "C added"], true);
    assert!(ok && report["applied"] == "in_place", "{said}\n{}", read(&log));
    assert_eq!(running(&c).await, Some(pid), "C runs on the same engine");
    let send_c = send(port_c, "5", "200000");
    let said_c = tokio::task::spawn_blocking(move || sent(send_c)).await.unwrap();
    assert!(said_c.contains("sent 5 messages"), "{said_c}");
    std::fs::remove_dir_all(dir.path().join(format!("interfaces/{c}"))).unwrap();
    let (ok, report, said) = reload(&["-m", "C removed"], false);
    assert!(ok && report["applied"] == "in_place", "{said}");
    assert_eq!(running(&c).await, None, "C let go");

    // A folder that doesn't load: refused, nothing changed.
    std::fs::write(dir.path().join(files(&a, "interface.yaml")), "name: [broken\n").unwrap();
    let (ok, report, said) = reload(&[], false);
    assert!(!ok && report["applied"] == "refused", "{said}");
    assert!(report["outcome"].as_str().unwrap().contains("the folder doesn't load"), "{said}");
    std::fs::write(dir.path().join(files(&a, "interface.yaml")), &a_yaml).unwrap();

    // ductus.yaml: only a start reads it. Refused with --in-place-only; then by the handover.
    std::fs::write(dir.path().join("ductus.yaml"), "isolates: { heap_mb: 256 }\n").unwrap();
    let (ok, report, said) = reload(&["--in-place-only"], false);
    assert!(!ok && report["applied"] == "refused", "{said}");
    assert!(report["outcome"].as_str().unwrap().contains("ductus.yaml changed"), "{said}");
    assert_eq!(running(&a).await, Some(pid), "nothing changed");
    let (ok, report, said) = reload(&["-m", "a smaller heap"], false);
    assert!(ok && report["applied"] == "handover", "{said}\n{}", read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let mut new = None;
    for _ in 0..100 {
        new = running(&a).await.filter(|p| *p != pid);
        if new.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let engine = Terminate(new.expect("a new engine runs A"));

    let out = Command::new(bin)
        .args(["history", &a, "--root"])
        .arg(dir.path())
        .args(["--database-url", &db, "--env", "prod"])
        .env_remove("DUCTUS_PROJECT")
        .env_remove("DUCTUS_ENV")
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("in place by a reload: A tags A2"), "{said}");
    drop(engine);
}

/// What a start sets up for an interface, changed in place by restarting it alone (0.7.5.2.4),
/// one engine throughout. R and K listen on MLLP, a sender each sending one message at a time
/// throughout (never refused: every message ACKed AA, each delivered once). Deploy 2 gives R an
/// ordering key, 4 dedicated workers and dedupe, and turns A (HTTP, queue mode) into respond mode:
/// both restarted alone (said so), R's sender never noticing, A answering from its code at once
/// and no longer claimed. Deploy 3 adds a destination to R while its lanes still change (once
/// only the handover could): in place. Deploy 4 turns A back to queue mode: claimed, 202.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn what_a_start_sets_up_restarts_one_interface_alone_while_its_sender_sends() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (pr, pk, ph, api) = (free_port(), free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let [r, k, a] = ["r", "k", "a"].map(|n| format!("rs{n}-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let to_file = |name: &str| format!("  {name}: {{ file: {{ dir: '{}' }} }}\n", out_dir(name).display());
    let mllp = |name: &str, port: u16, more: &str| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\n{more}destinations:\n{}",
            to_file(name)
        )
    };
    let restarted_r =
        "ordering: { key: PID-3.1 }\nisolation: dedicated\nworkers: 4\ndedupe: { keys: [MSH-10], window: 1h }\n";
    let queue = || {
        format!(
            "name: {a}\nsource: {{ http: {{ host: 127.0.0.1, port: {ph}, path: /a }} }}\nformat: text\ndestinations:\n{}",
            to_file(&a)
        )
    };
    let respond = format!(
        "name: {a}\nsource: {{ http: {{ host: 127.0.0.1, port: {ph}, path: /a, method: GET, mode: respond }} }}\nformat: text\nscript: hello.ts\n"
    );
    let hello = "import type { HttpRequest } from \"@ductus/sdk\";\n\nexport function transform(req: HttpRequest) {\n  return `hello ${req.query.name ?? \"world\"}`;\n}\n";
    let yaml = |name: &str| format!("interfaces/{name}/interface.yaml");
    let dir = project(&[
        (".gitignore", "out/\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (yaml(&r).as_str(), mllp(&r, pr, "").as_str()),
        (yaml(&k).as_str(), mllp(&k, pk, "").as_str()),
        (yaml(&a).as_str(), queue().as_str()),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{r}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
    let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |file: &serde_json::Value, why: &str| -> (bool, String) {
        let out = Command::new(bin)
            .args(["deploy", file["file"].as_str().unwrap(), "-m", why, "--in-place-only", "--to", &to])
            .env("DUCTUS_API_TOKEN", &token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let release = |why: &str| {
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-qm", why]);
        release_json(dir.path(), &["-m", why])
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    // The engine running R, and whether it claims A.
    let running = async || -> (u32, bool) {
        for _ in 0..600 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&r)) {
                return (e.pid as u32, e.interfaces.contains(&a));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {r}");
    };
    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let releases = work.path().join("releases");
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "2", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", work.path().join("control"))
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let one = release_json(dir.path(), &["-m", "first"]);
    let out = Command::new(bin)
        .args(["deploy", one["file"].as_str().unwrap(), "-m", "first", "--to", &to])
        .env("DUCTUS_API_TOKEN", &token)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let (pid, claims_a) = running().await;
    assert!(claims_a, "A in queue mode is claimed");
    let engine = Terminate(pid);
    let delivered = |name: &str| std::fs::read_dir(out_dir(name)).map_or(0, |d| d.count());

    // A sender per MLLP interface: one message at a time (5 patients) until told to stop; any
    // error or answer but AA fails the test. Answers how many were ACKed.
    let sending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let sender = |port: u16, prefix: &'static str| {
        let sending = sending.clone();
        tokio::spawn(async move {
            let mut client = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
            let mut acked = 0u64;
            while sending.load(std::sync::atomic::Ordering::Relaxed) {
                let seq = acked + 1;
                let message = format!("MSH|^~\\&|T|T|R|R|20260101||ADT^A01|{prefix}{seq}|P|2.5\rPID|1||P{}\r", seq % 5);
                let ack = client.send(message.as_bytes()).await.unwrap_or_else(|e| panic!("{prefix}{seq}: {e}"));
                assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "{prefix}{seq}");
                acked += 1;
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            acked
        })
    };
    let (send_r, send_k) = (sender(pr, "RS"), sender(pk, "KS"));
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let get = async |name: &str| -> (u16, String) {
        let answer = reqwest::get(format!("http://127.0.0.1:{ph}/a?name={name}")).await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    };
    let post = async || -> u16 {
        let answer = reqwest::Client::new().post(format!("http://127.0.0.1:{ph}/a")).body("x").send();
        answer.await.unwrap().status().as_u16()
    };
    assert_eq!(post().await, 202);

    // Deploy 2: R's lanes, workers and dedupe; A to respond mode.
    std::fs::write(dir.path().join(yaml(&r)), mllp(&r, pr, restarted_r)).unwrap();
    std::fs::write(dir.path().join(yaml(&a)), &respond).unwrap();
    std::fs::write(dir.path().join(format!("interfaces/{a}/hello.ts")), hello).unwrap();
    let two = release("R and A restarted");
    let (ok, out) = deploy(&two, "R and A restarted");
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(
        out.contains(&format!("· {r}: dedupe, isolation, ordering, workers (in place, restarting alone: ")),
        "{out}"
    );
    assert!(out.contains(&format!("· {a}: ")) && out.contains("its mode (queue ↔ respond) changed"), "{out}");
    assert!(out.contains("2 interfaces were restarted alone on new settings"), "{out}");
    let (now, claims_a) = running().await;
    assert_eq!(now, engine.0, "the same engine");
    assert!(!claims_a, "A in respond mode isn't claimed");
    assert_eq!(get("ductus").await, (200, "hello ductus".to_string()), "A answers from its code");
    // Dedupe from now on: a message sent twice is delivered once.
    let mut again = ductus_mllp::Client::new(format!("127.0.0.1:{pr}"), std::time::Duration::from_secs(5));
    for _ in 0..2 {
        let ack = again.send(b"MSH|^~\\&|T|T|R|R|20260101||ADT^A01|RSDUP|P|2.5\rPID|1||P9\r").await.unwrap();
        assert!(String::from_utf8_lossy(&ack).contains("MSA|AA"), "a duplicate is ACKed too");
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    // Deploy 3: a destination added to R while its lanes change.
    let copy = format!("{}{}", mllp(&r, pr, restarted_r), to_file("copy"));
    std::fs::write(dir.path().join(yaml(&r)), copy).unwrap();
    let three = release("R copies");
    let (ok, out) = deploy(&three, "R copies");
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {r}: destination copy added (in place)")), "{out}");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    // Deploy 4: A back to queue mode.
    std::fs::write(dir.path().join(yaml(&a)), queue()).unwrap();
    std::fs::remove_file(dir.path().join(format!("interfaces/{a}/hello.ts"))).unwrap();
    let four = release("A queues again");
    let (ok, out) = deploy(&four, "A queues again");
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    let (now, claims_a) = running().await;
    assert_eq!(now, engine.0, "the same engine still");
    assert!(claims_a, "A claimed again");
    assert_eq!(post().await, 202, "A stores again");

    sending.store(false, std::sync::atomic::Ordering::Relaxed);
    let (acked_r, acked_k) = (send_r.await.unwrap(), send_k.await.unwrap());
    assert!(acked_r > 50 && acked_k > 50, "R {acked_r}, K {acked_k}");
    // Every ACKed message delivered once (R: and the duplicate once); R's copy got some.
    let want = async |name: &str, n: u64| -> u64 {
        for _ in 0..300 {
            if delivered(name) as u64 >= n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        delivered(name) as u64
    };
    assert_eq!(want(&r, acked_r + 1).await, acked_r + 1, "{}", read(&log));
    assert_eq!(want(&k, acked_k).await, acked_k, "{}", read(&log));
    assert!(delivered("copy") > 0, "the destination added reached");
    assert_eq!(want(&a, 2).await, 2, "A's two stored calls");
    let restarts = read(&log).matches("restarted alone on its new settings").count();
    assert_eq!(restarts, 4, "R, A, R (its lanes changing), A again: {}", read(&log));
    assert_eq!(read(&log).matches("handover: handed over to").count(), 1, "only the first: {}", read(&log));

    drop(engine);
}

/// A variable's new value applied in place (0.7.5.2.3), one engine throughout. M listens on
/// `${M_PORT}` and its code reads `env("STAMP")` once and keeps it; K listens on a port of its
/// own, its sender sending throughout. A deploy that changes only `environments/prod.yaml` (both
/// values) moves M's port (the old closed, the new taking messages) and reloads M's code (what
/// it sends after carries the new stamp); K's sender is never refused. The answer names the
/// environment file's change and M's, and M's history has the deployment with both values, K's
/// doesn't. A deploy changing only another environment's file goes in place and changes nothing.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_variable_s_new_value_moves_a_port_and_reloads_the_code_that_reads_it_in_place() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (p0, p1, pk, api) = (free_port(), free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let [m, k] = ["m", "k"].map(|n| format!("vv{n}-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let out_dir = |name: &str| work.path().join(format!("out-{name}"));
    let to_file = |name: &str| format!("destinations:\n  out: {{ file: {{ dir: '{}' }} }}\n", out_dir(name).display());
    let yaml_m = format!(
        "name: {m}\nsource: {{ mllp: {{ host: 127.0.0.1, port: ${{M_PORT}} }} }}\nscript: stamp.ts\n{}",
        to_file(&m)
    );
    let yaml_k = format!("name: {k}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {pk} }} }}\n{}", to_file(&k));
    let code = "import { env, type Message } from \"@ductus/sdk\";\n\n// Read once, at the first message, and kept.\nlet stamp: string | undefined;\n\nexport function transform(m: Message) {\n  stamp ??= env(\"STAMP\");\n  m.set(\"MSH-5\", stamp);\n  return m;\n}\n";
    let variables = |port: u16, stamp: &str| format!("variables: {{ M_PORT: {port}, STAMP: {stamp} }}\n");
    let dir = project(&[
        (".gitignore", "out/\n*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", variables(p0, "DEV").as_str()),
        ("environments/test.yaml", variables(p0, "TESTING").as_str()),
        ("environments/prod.yaml", variables(p0, "ONE").as_str()),
        (format!("interfaces/{m}/interface.yaml").as_str(), yaml_m.as_str()),
        (format!("interfaces/{m}/stamp.ts").as_str(), code),
        (format!("interfaces/{k}/interface.yaml").as_str(), yaml_k.as_str()),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{m}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
    let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |file: &serde_json::Value, why: &str, only: bool| -> (bool, String) {
        let mut command = Command::new(bin);
        command.args(["deploy", file["file"].as_str().unwrap(), "-m", why, "--to", &to]);
        if only {
            command.arg("--in-place-only");
        }
        let out = command.env("DUCTUS_API_TOKEN", &token).current_dir(dir.path()).output().unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let running = async || -> u32 {
        for _ in 0..600 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&m) && e.interfaces.contains(&k)) {
                return e.pid as u32;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {m} and {k}");
    };
    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let releases = work.path().join("releases");
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "2", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", work.path().join("control"))
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let one = release_json(dir.path(), &["-m", "first"]);
    let (ok, out) = deploy(&one, "first", false);
    assert!(ok, "{out}\n{}", read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let engine = Terminate(running().await);
    let outputs = |name: &str| -> Vec<String> {
        std::fs::read_dir(out_dir(name)).map_or(Vec::new(), |d| d.flatten().map(|f| read(&f.path())).collect())
    };
    let send = async |port: u16, id: &str| -> std::io::Result<()> {
        let mut client = ductus_mllp::Client::new(format!("127.0.0.1:{port}"), std::time::Duration::from_secs(5));
        client.send(format!("MSH|^~\\&|T|T|R|R|20260101||ADT^A01|{id}|P|2.5\rPID|1||1\r").as_bytes()).await.map(drop)
    };
    assert!(send(p0, "before").await.is_ok());

    // K's sender, throughout: every message ACKed.
    let sending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let sender = {
        let sending = sending.clone();
        tokio::spawn(async move {
            let mut client = ductus_mllp::Client::new(format!("127.0.0.1:{pk}"), std::time::Duration::from_secs(5));
            let (mut sent, mut failed) = (0u32, Vec::new());
            while sending.load(std::sync::atomic::Ordering::Relaxed) {
                sent += 1;
                match client
                    .send(format!("MSH|^~\\&|T|T|R|R|20260101||ADT^A01|K{sent}|P|2.5\rPID|1||1\r").as_bytes())
                    .await
                {
                    Ok(ack) if String::from_utf8_lossy(&ack).contains("MSA|AA") => {}
                    other => failed.push(format!("{other:?}")),
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            (sent, failed)
        })
    };
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;

    // Only the environment file changes: M's port and the stamp its code reads.
    std::fs::write(dir.path().join("environments/prod.yaml"), variables(p1, "TWO")).unwrap();
    git(dir.path(), &["commit", "-qam", "M moves, new stamp"]);
    let two = release_json(dir.path(), &["-m", "M moves"]);
    let (ok, out) = deploy(&two, "M moves", true);
    assert!(ok && out.contains("✓ applied in place"), "{out}\n{}", read(&log));
    assert!(out.contains(&format!("· {m}: source (M_PORT), code reads STAMP (in place)")), "{out}");
    assert!(
        out.contains(&format!("· environments/prod.yaml: M_PORT \"{p0}\" → \"{p1}\", STAMP \"ONE\" → \"TWO\"")),
        "{out}"
    );
    assert!(out.contains(&format!("  {m} new values: M_PORT \"{p0}\" → \"{p1}\", STAMP \"ONE\" → \"TWO\"")), "{out}");
    assert!(!out.contains(&format!("· {k}")), "K isn't reached: {out}");
    assert_eq!(running().await, engine.0, "the same engine");
    assert!(std::net::TcpStream::connect(("127.0.0.1", p0)).is_err(), "M's old port closed");
    assert!(send(p1, "after").await.is_ok(), "M's new port takes messages");
    for _ in 0..100 {
        if outputs(&m).len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let stamps: Vec<bool> = ["|before|", "|after|"]
        .iter()
        .map(|id| outputs(&m).iter().any(|o| o.contains(id) && o.contains("|T|T|TWO|")))
        .collect();
    assert_eq!(stamps, [false, true], "the code loaded again with the new stamp: {:?}", outputs(&m));

    // M's history has the values; K's doesn't name the deployment as a change.
    let page = |interface| ductus_store::HistoryPage { interface, until: None, limit: 10, below: None };
    let history = store.history_deployments(page(&m), false).await.unwrap();
    let values = history[0].variables.as_deref().unwrap_or_default();
    assert!(values.contains("M_PORT") && values.contains("\"TWO\"") && history[0].to_version.is_none(), "{history:?}");
    let k_history = store.history_deployments(page(&k), false).await.unwrap();
    assert!(k_history.iter().all(|d| d.variables.is_none()), "{k_history:?}");

    // Another environment's file alone: in place, nothing applied.
    std::fs::write(dir.path().join("environments/test.yaml"), variables(p0, "TESTING-2")).unwrap();
    git(dir.path(), &["commit", "-qam", "test's stamp"]);
    let three = release_json(dir.path(), &["-m", "test's stamp"]);
    let (ok, out) = deploy(&three, "test's stamp", true);
    assert!(ok && out.contains("· environments/test.yaml: another environment's file, nothing changes here"), "{out}");
    assert_eq!(running().await, engine.0, "the same engine still");

    sending.store(false, std::sync::atomic::Ordering::Relaxed);
    let (sent, failed) = sender.await.unwrap();
    assert!(sent > 50 && failed.is_empty(), "K's sender was never refused ({sent}): {failed:?}");
    drop(engine);
}

/// What waits for an interface removed in place stays (0.7.5.2.1): F, a file pickup whose
/// receiver is down, is added in place beside K and stores what lands in its folder; removed in
/// place, its claim is given back and its messages wait, stored, while its folder fills (no one
/// picks up). A deploy adding it again with G, which another engine runs, is refused whole: F
/// isn't claimed either. Added again once G's engine stops, F picks up what landed meanwhile and
/// sends everything, old and new, once its receiver is up. One engine throughout.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn an_interface_removed_in_place_keeps_what_waits_and_sends_it_when_added_again() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (api, receiver, port_g) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (k, f, g) = (format!("rak-{nanos}"), format!("raf-{nanos}"), format!("rag-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let (inbox, staging) = (work.path().join("in"), work.path().join("staging"));
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&staging).unwrap();
    let k_yaml = format!(
        "name: {k}\nsource: internal\ndestinations:\n  out: {{ file: {{ dir: '{}' }} }}\n",
        work.path().join("out-k").display()
    );
    let f_yaml = format!(
        "name: {f}\nsource: {{ file: {{ dir: '{}', poll: 200ms }} }}\nretry: {{ initial_backoff: 100ms, max_backoff: 200ms }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {receiver}, timeout: 200ms }} }} }}\n",
        inbox.display()
    );
    let g_yaml = format!(
        "name: {g}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port_g} }} }}\ndestinations: {{ files: {{ file: {{ dir: out }} }} }}\n"
    );
    let dir = project(&[
        (".gitignore", "*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        (format!("interfaces/{k}/interface.yaml").as_str(), k_yaml.as_str()),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "K"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{k}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, out) =
        ductus(dir.path(), &["token", "create", &token_name, "--role", "operator", "--permission", "deploy"]);
    assert!(ok, "{out}");
    let token = out.lines().next().unwrap().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |args: &[&str]| -> (bool, String) {
        let out = Command::new(bin)
            .arg("deploy")
            .args(args)
            .args(["--to", &to])
            .env("DUCTUS_API_TOKEN", &token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    };
    // The project as the next release has it: F and G in or out.
    let with = |name: &str, yaml: Option<&str>, why: &str| {
        let folder = dir.path().join(format!("interfaces/{name}"));
        match yaml {
            Some(yaml) => {
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join("interface.yaml"), yaml).unwrap();
            }
            None => std::fs::remove_dir_all(&folder).unwrap(),
        }
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-qm", why]);
    };
    // Files land whole (written beside the folder, then moved in), as a sender's should.
    let land = |n: u32| {
        let file = staging.join(format!("{n}.hl7"));
        std::fs::write(&file, format!("MSH|^~\\&|A|B|C|D|20260101||ADT^A01|{nanos}-{n}|P|2.5\r")).unwrap();
        std::fs::rename(&file, inbox.join(format!("{n}.hl7"))).unwrap();
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let engine_of = async |name: &str| {
        store.live_engines().await.unwrap().into_iter().find(|e| e.interfaces.iter().any(|i| i == name))
    };
    let stored = async |name: &str| {
        let page = ductus_store::Browse { interface: name, status: None, before: None, limit: 100 };
        store.browse(&page).await.unwrap().len()
    };
    let waiting = async |name: &str| -> i64 {
        store.waiting_by_interface(&[name.to_string()]).await.unwrap().first().map_or(0, |w| w.1)
    };

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &work.path().join("releases").to_string_lossy()])
            .args(["--release-project", &project_name, "--env", "prod", "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", work.path().join("control"))
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let mut released = Vec::new();
    let mut release = |why: &str| {
        let r = release_json(dir.path(), &["-m", why]);
        released.push(r["id"].as_str().unwrap().to_string());
        r["file"].as_str().unwrap().to_string()
    };

    // K by the handover (the engine before ran nothing); then F added in place.
    let (ok, out) = deploy(&[&release("K"), "-m", "K"]);
    assert!(ok && out.contains("✓ handed over"), "{out}\n{}", read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let mut pid = None;
    for _ in 0..600 {
        if let Some(e) = engine_of(&k).await {
            pid = Some(e.pid as u32);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let engine = Terminate(pid.expect("an engine runs K"));
    let same = async || assert_eq!(engine_of(&k).await.map(|e| e.pid as u32), Some(engine.0), "one engine throughout");

    with(&f, Some(&f_yaml), "F");
    let (ok, out) = deploy(&[&release("F added"), "-m", "F added", "--in-place-only"]);
    assert!(ok && out.contains(&format!("· {f}: added (in place)")), "{out}\n{}", read(&log));
    same().await;
    assert_eq!(engine_of(&f).await.map(|e| e.pid as u32), Some(engine.0), "F is claimed by the engine that runs it");
    for n in 1..=5 {
        land(n);
    }
    assert!(within(30.0, async || stored(&f).await == 5).await, "F picks up what lands: {}", read(&log));
    assert!(within(30.0, async || waiting(&f).await == 5).await, "its receiver is down: all five wait");

    // F removed in place: its claim given back, its five still waiting; its folder no longer read.
    with(&f, None, "F gone");
    let (ok, out) = deploy(&[&release("F removed"), "-m", "F removed", "--in-place-only"]);
    assert!(ok && out.contains(&format!("· {f}: removed (in place)")), "{out}\n{}", read(&log));
    same().await;
    assert!(engine_of(&f).await.is_none(), "F's claim given back");
    land(6);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!((stored(&f).await, waiting(&f).await), (5, 5), "what waits for F stays; no one picks up");
    assert!(inbox.join("6.hl7").exists(), "the sixth waits in the folder");

    // F again, with G, which another engine runs: refused whole, nothing claimed.
    let neighbour = project(&[(format!("interfaces/{g}/interface.yaml").as_str(), g_yaml.as_str())]);
    let (mut other, other_log) = start_engine(neighbour.path(), &db, None, "neighbour.log");
    assert!(wait_for_log(&other_log, "started interfaces=1", 60), "{}", read(&other_log));
    with(&f, Some(&f_yaml), "F again");
    with(&g, Some(&g_yaml), "G too");
    let (ok, out) = deploy(&[&release("F and G"), "-m", "F and G", "--in-place-only"]);
    assert!(!ok, "{out}");
    assert!(out.contains("another engine is running one of this engine's interfaces"), "{out}");
    assert!(out.contains(&g) && out.contains(&format!("pid {}", other.0.id())), "names G and its engine: {out}");
    assert!(out.contains("Nothing changed"), "{out}");
    same().await;
    assert!(engine_of(&f).await.is_none(), "F isn't claimed either: the deploy was refused whole");
    assert!(inbox.join("6.hl7").exists(), "nor did F start reading its folder");
    other.0.kill().unwrap();
    other.0.wait().unwrap();

    // F alone again: it resumes what waited and picks up the sixth; all six go once the
    // receiver is up.
    with(&g, None, "G gone");
    let (ok, out) = deploy(&[&release("F again"), "-m", "F again", "--in-place-only"]);
    assert!(ok && out.contains(&format!("· {f}: added (in place)")), "{out}\n{}", read(&log));
    same().await;
    assert!(within(30.0, async || stored(&f).await == 6).await, "F picks up what landed while it was gone");
    let _sink = Child(
        Command::new(bin)
            .args(["sink", "--port", &receiver.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!(within(30.0, async || waiting(&f).await == 0).await, "all six sent: {}", read(&log));
    let page = ductus_store::Browse { interface: &f, status: None, before: None, limit: 100 };
    for m in store.browse(&page).await.unwrap() {
        let at = ductus_store::MessageRef { id: m.id, received_at: m.received_at };
        let d = store.deliveries(at).await.unwrap();
        assert_eq!(d.len(), 1, "one delivery per message {}", m.id);
        assert_eq!(d[0].status, ductus_store::Status::Sent, "message {}", m.id);
    }

    drop(engine);
}

/// Deploys without a control socket (0.7.4.4.2): Windows, a container, a plain `ductus run`. The
/// handover runs in the engine's own process: the same process before and after, `GET /engine`
/// says so, and a sender sending through a deploy is refused nothing, whether it's applied in
/// place (code only, 0.7.5) or by the handover (a project file). A release that can't start here
/// (its port is taken) is refused and the engine goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_deploy_without_a_control_socket_hands_over_in_the_engine_s_own_process() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, api) = (free_port(), free_port());
    let (dir, name) = release_project(mllp);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let work = tempfile::tempdir().unwrap();
    let releases = work.path().join("releases");
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let token_name = format!("{name}-deployer");
    let _tokens = Tokens::new([token_name.clone()]);
    let (ok, out) =
        ductus(dir.path(), &["token", "create", &token_name, "--role", "operator", "--permission", "deploy"]);
    assert!(ok, "{out}");
    let token = out.lines().next().unwrap().to_string();
    let to = format!("http://127.0.0.1:{api}");
    let deploy = |args: &[&str]| -> (bool, String) {
        let out = Command::new(bin)
            .arg("deploy")
            .args(args)
            .args(["--to", &to])
            .env("DUCTUS_API_TOKEN", &token)
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let runner = async || -> ductus_store::EngineRow {
        for _ in 0..100 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.into_iter().find(|e| e.interfaces.contains(&name)) {
                return e;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {name}");
    };

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut engine = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "1", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env_remove("DUCTUS_CONTROL")
            .env_remove("RUNTIME_DIRECTORY")
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let pid = engine.0.id();

    // The first release: handed over in this process.
    let a = release_json(dir.path(), &["-m", "first"]);
    let (ok, out) = deploy(&[a["file"].as_str().unwrap(), "-m", "first deploy"]);
    assert!(ok, "{out}\n{}", read(&log));
    assert!(out.contains("✓ handed over to a new engine in this process"), "{out}");
    assert!(engine.0.try_wait().unwrap().is_none(), "the same process goes on");
    assert_eq!(runner().await.pid as u32, pid, "the engine running it is in the same process");

    // Under traffic (a sender at 200 a second while it deploys): refused nothing.
    let output = |name: &str| std::fs::File::create(work.path().join(name)).unwrap();
    let under_traffic = async |release: &serde_json::Value, reason: &str| -> String {
        let mut sender = Child(
            Command::new(bin)
                .args(["gen", "--to", &format!("127.0.0.1:{mllp}"), "--count", "400", "--patients", "40"])
                .args(["--connections", "2", "--rate", "200"])
                .stdout(output("gen.log"))
                .stderr(output("gen.err"))
                .spawn()
                .unwrap(),
        );
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let (ok, out) = deploy(&[release["file"].as_str().unwrap(), "-m", reason]);
        assert!(ok, "{out}\n{}", read(&log));
        sender.0.wait().unwrap();
        let sent = read(&work.path().join("gen.log"));
        assert!(sent.contains("rejected 0, refused 0,"), "{sent}\n{}", read(&work.path().join("gen.err")));
        out
    };
    let engine_now = async || -> serde_json::Value {
        let answer = reqwest::Client::new().get(format!("{to}/api/v1/engine")).bearer_auth(&token).send();
        answer.await.unwrap().json().await.unwrap()
    };

    // Code only: in place (0.7.5), the same engine, recorded as a deploy.
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // second\n").unwrap();
    git(dir.path(), &["commit", "-qam", "second"]);
    let b = release_json(dir.path(), &["-m", "second"]);
    let out = under_traffic(&b, "second deploy").await;
    assert!(out.contains("✓ applied in place"), "{out}");
    let got = engine_now().await;
    assert_eq!((got["deployment"]["how"].as_str(), &got["deployment"]["release"]), (Some("deploy"), &b["id"]), "{got}");
    let in_place = runner().await;

    // One of the project's own files changed (the engine's settings): by the handover, in this
    // process. (A new value in the environment file goes in place since 0.7.5.2.3.)
    std::fs::write(dir.path().join("ductus.yaml"), "# third\n{}\n").unwrap();
    git(dir.path(), &["commit", "-qam", "third"]);
    let b2 = release_json(dir.path(), &["-m", "third"]);
    let out = under_traffic(&b2, "third deploy").await;
    assert!(
        out.contains("needs the handover: ductus.yaml changed (the engine's settings are read at a start)"),
        "{out}"
    );
    assert!(out.contains("✓ handed over to a new engine in this process"), "{out}");
    let got = engine_now().await;
    assert_eq!(got["handover"]["in_process"], true, "{got}");
    assert_eq!(got["handover"]["from_pid"], pid, "{got}");
    assert_eq!(got["deployment"]["release"], b2["id"], "{got}");
    let running = runner().await;
    assert_ne!(running.instance, in_place.instance, "a new engine, in the same process");

    // A release whose port another program holds: refused, the engine goes on as it was.
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let held_port = held.local_addr().unwrap().port();
    edit(
        &dir.path().join(format!("interfaces/{name}/interface.yaml")),
        &format!("port: {mllp}"),
        &format!("port: {held_port}"),
    );
    git(dir.path(), &["commit", "-qam", "a port that's taken"]);
    let c = release_json(dir.path(), &["-m", "taken port"]);
    // Only in place (a moved port goes in place since 0.7.5.2.2): the new port can't be bound, so
    // it's refused and everything runs what it ran.
    let (ok, out) = deploy(&[c["file"].as_str().unwrap(), "-m", "taken port", "--in-place-only"]);
    assert!(!ok && out.contains("couldn't apply it in place") && out.contains("`in_place_only` was asked"), "{out}");
    assert!(out.contains(&format!(":{held_port}")) && out.contains("changing its source"), "{out}");
    // Without it: in place fails the same way, then the handover is tried and refused too.
    let (ok, out) = deploy(&[c["file"].as_str().unwrap(), "-m", "taken port"]);
    assert!(!ok, "{out}");
    assert!(out.contains("can't take over") && out.contains(&format!("port {held_port} is in use")), "{out}");
    assert!(out.contains("goes on."), "{out}");
    assert!(engine.0.try_wait().unwrap().is_none(), "the process goes on");
    assert_eq!(runner().await.instance, running.instance, "the engine running it goes on");
    drop(held);

    drop(engine);
}

/// Promotion and rollback (0.7.4.4.3), in the engines' own processes (so on every system): a file
/// deployed to test gets test's record; `--from test --to prod` brings it, but prod requires `uat`
/// too and refuses; with a `uat` record (hand-added: it's unsigned) it deploys. A release made on a
/// feature branch is refused, `--force` or not. Rolled back: to the release before, not held to
/// the rules, naming whose work it undoes; again: nothing earlier (the release left is skipped); to
/// a release that never ran there: refused. The file from the engine carries every record.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_is_promoted_by_its_record_and_rolled_back() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (mllp, test_api, prod_api) = (free_port(), free_port(), free_port());
    let (dir, name) = release_project(mllp);
    std::fs::write(dir.path().join("environments/test.yaml"), "variables: {}\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "a test environment"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let work = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let _tokens = Tokens::new(["ann", "bob", "pull"].map(|who| format!("{name}-{who}")));
    let (ann, bob) = {
        let token = |who: &str| {
            let token_name = format!("{name}-{who}");
            let args = ["token", "create", &token_name, "--role", "operator", "--permission", "deploy"];
            let (ok, out) = ductus(dir.path(), &args);
            assert!(ok, "{out}");
            out.lines().next().unwrap().to_string()
        };
        (token("ann"), token("bob"))
    };
    let (test_url, prod_url) = (format!("http://127.0.0.1:{test_api}"), format!("http://127.0.0.1:{prod_api}"));
    let deploy = |token: &str, args: &[&str]| -> (bool, String) {
        let out = Command::new(bin)
            .arg("deploy")
            .args(args)
            .env("DUCTUS_API_TOKEN", token)
            .env_remove("DUCTUS_FROM_TOKEN")
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let engine = |env: &str, api: u16, rules: &[&str]| -> (Child, std::path::PathBuf) {
        let log = work.path().join(format!("{env}.log"));
        let file_log = std::fs::File::create(&log).unwrap();
        let releases = work.path().join(format!("{env}-releases"));
        let child = Child(
            Command::new(bin)
                .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
                .args(["--env", env, "--threads", "1", "--api-listen", &format!("127.0.0.1:{api}")])
                .args(rules)
                .env("DUCTUS_DATABASE_URL", &db)
                .env_remove("DUCTUS_CONTROL")
                .env_remove("RUNTIME_DIRECTORY")
                .env_remove("DUCTUS_PROJECT")
                .stdout(file_log.try_clone().unwrap())
                .stderr(file_log)
                .spawn()
                .unwrap(),
        );
        assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
        (child, log)
    };
    let (test_engine, test_log) = engine("test", test_api, &[]);
    // Prod pulls from test with a token that can only download there (0.7.4.5.2).
    let pull = {
        let args = ["token", "create", &format!("{name}-pull"), "--role", "viewer", "--permission", "download"];
        let (ok, out) = ductus(dir.path(), &args);
        assert!(ok, "{out}");
        out.lines().next().unwrap().to_string()
    };
    let (prod_engine, prod_log) = engine(
        "prod",
        prod_api,
        &[
            "--deploy-requires",
            "test,uat",
            "--deploy-branches",
            "main,release/*",
            "--promote-from",
            &test_url,
            "--promote-from-token",
            &pull,
        ],
    );
    let client = reqwest::Client::new();
    let get = async |url: String, token: &str| -> serde_json::Value {
        let answer = client.get(&url).bearer_auth(token).send().await.unwrap();
        let status = answer.status();
        let text = answer.text().await.unwrap();
        assert!(status.is_success(), "{url}: {status} {text}");
        serde_json::from_str(&text).unwrap()
    };
    // The page's view of prod: release mode, its rules, where it pulls from; nothing ran yet.
    let mode = get(format!("{prod_url}/api/v1/engine"), &ann).await["releases"].clone();
    assert_eq!(mode["requires"], serde_json::json!(["test", "uat"]), "{mode}");
    assert_eq!(mode["branches"], serde_json::json!(["main", "release/*"]), "{mode}");
    assert_eq!((mode["promote_from"].as_str(), mode["running"].as_str()), (Some(test_url.as_str()), None), "{mode}");
    assert_eq!(mode["reuse_check_seconds"], 3600, "{mode}");
    assert_eq!(get(format!("{prod_url}/api/v1/deployments"), &ann).await["runs"], serde_json::json!([]));

    // To test: the file gets test's record.
    let a = release_json(dir.path(), &["-m", "first"]);
    let (a_file, a_id) = (a["file"].as_str().unwrap(), a["id"].as_str().unwrap());
    assert_eq!(a["git"]["branch"], "main");
    let (ok, out) = deploy(&ann, &[a_file, "--to", &test_url, "-m", "to test"]);
    assert!(ok, "{out}\n{}", read(&test_log));
    assert!(out.contains("(project ") && out.contains(", branch main) to environment `test`"), "{out}");
    assert!(out.contains(&format!("recorded in {a_file}: deployed to test")), "{out}");
    let carried = ductus_runtime::release::read(Path::new(a_file)).unwrap().manifest;
    assert_eq!((carried.id.as_str(), carried.deployed.len()), (a_id, 1), "the same id, one record");
    assert_eq!(carried.deployed[0].environment, "test");

    // Prod's page lists test's releases (one database here, so it's stored on prod's already);
    // bringing it adds nothing; the pull token can download on test but not deploy there.
    let up = get(format!("{prod_url}/api/v1/upstream"), &ann).await;
    assert_eq!(up["environment"], "test", "{up:#}");
    let listed = up["releases"].as_array().unwrap().iter().find(|r| r["id"] == a_id).cloned().unwrap();
    assert_eq!((listed["stored_here"].as_bool(), &listed["environments"]), (Some(true), &serde_json::json!(["test"])));
    let pulled = client
        .post(format!("{prod_url}/api/v1/upstream/releases/{}", &a_id[..12]))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap();
    assert_eq!(pulled.status(), 200, "stored before");
    let pulled: serde_json::Value = pulled.json().await.unwrap();
    assert_eq!((pulled["new"].as_bool(), pulled["environment"].as_str()), (Some(false), Some("test")), "{pulled:#}");
    let refused =
        client.post(format!("{test_url}/api/v1/deployments")).bearer_auth(&pull).json(&serde_json::json!({})).send();
    assert_eq!(refused.await.unwrap().status(), 403, "download can't deploy");
    let file = client.get(format!("{test_url}/api/v1/releases/{a_id}/file")).bearer_auth(&pull).send();
    assert_eq!(file.await.unwrap().status(), 200, "download can download");
    let viewer = client.post(format!("{prod_url}/api/v1/upstream/releases/{a_id}")).bearer_auth(&pull).send();
    assert_eq!(viewer.await.unwrap().status(), 403, "bringing a release here needs deploy");

    // `--from test --to prod`: fetched with its record, stored, refused (prod requires uat too).
    let (ok, out) = deploy(&bob, &[&a_id[..12], "--from", &test_url, "--to", &prod_url, "-m", "promote"]);
    assert!(!ok, "{out}");
    assert!(out.contains(&format!("fetched release {} from {test_url}", &a_id[..12])), "{out}");
    assert!(out.contains("deployed to: test)") && out.contains("release ") && out.contains("on the engine"), "{out}");
    assert!(out.contains("✗ this environment takes only releases deployed to uat first"), "{out}");
    assert!(out.contains("it was deployed to test only") && !out.contains("gate:"), "{out}");
    drop(test_engine);

    // A uat record added by hand (unsigned: said in the docs), the file deployed: rules pass.
    let mut bundle = ductus_runtime::release::read(Path::new(a_file)).unwrap();
    let uat = ductus_runtime::release::Place { environment: "uat".into(), ..bundle.manifest.deployed[0].clone() };
    assert!(bundle.manifest.add_place(ductus_runtime::release::Place { deployment: 1, ..uat }));
    ductus_runtime::release::rewrite(Path::new(a_file), &bundle.manifest, &bundle.ancestry, &bundle.files).unwrap();
    let (ok, out) = deploy(&ann, &[a_file, "--to", &prod_url, "-m", "to prod"]);
    assert!(ok, "{out}\n{}", read(&prod_log));
    assert!(out.contains("was stored on the engine before (1 record of where it went added)"), "{out}");
    assert!(out.contains(&format!("recorded in {a_file}: deployed to prod")), "{out}");

    // A feature branch's release: refused, and `--force` doesn't change that.
    git(dir.path(), &["checkout", "-qb", "feature/x"]);
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // feature\n").unwrap();
    git(dir.path(), &["commit", "-qam", "feature"]);
    let b = release_json(dir.path(), &["-m", "feature"]);
    for extra in [&[][..], &["--force"][..]] {
        let args = [&[b["file"].as_str().unwrap(), "--to", &prod_url, "-m", "x"][..], extra].concat();
        let (ok, out) = deploy(&ann, &args);
        assert!(!ok && out.contains("made on `feature/x`: merge it, then release from there"), "{out}");
    }

    // Merged (fast-forward), released on main: the same files, so the same release, now made on
    // main too; Bob deploys it (records added by hand).
    git(dir.path(), &["checkout", "-q", "main"]);
    git(dir.path(), &["merge", "-q", "--ff-only", "feature/x"]);
    let c = release_json(dir.path(), &["-m", "merged"]);
    assert_eq!((&c["id"], &c["git"]["branch"]), (&b["id"], &serde_json::json!("main")));
    let c_file = c["file"].as_str().unwrap();
    let mut bundle = ductus_runtime::release::read(Path::new(c_file)).unwrap();
    for (environment, deployment) in [("test", 2), ("uat", 3)] {
        bundle.manifest.add_place(ductus_runtime::release::Place {
            environment: environment.into(),
            deployment,
            ..uat_place(&carried)
        });
    }
    ductus_runtime::release::rewrite(Path::new(c_file), &bundle.manifest, &bundle.ancestry, &bundle.files).unwrap();
    let (ok, out) = deploy(&bob, &[c_file, "--to", &prod_url, "-m", "merged feature"]);
    assert!(ok, "{out}\n{}", read(&prod_log));
    assert!(out.contains(", branches feature/x, main) to environment `prod`"), "{out}");

    // Rolled back (Ann): to A, not held to the rules, naming Bob's work it undoes.
    let (ok, out) = deploy(&ann, &["--rollback", "--to", &prod_url]);
    assert!(!ok && out.contains("say why") && out.contains("--rollback"), "{out}");
    let (ok, out) = deploy(&ann, &["--rollback", "--to", &prod_url, "-m", "the merge broke the lab feed"]);
    assert!(ok, "{out}\n{}", read(&prod_log));
    assert!(out.starts_with("rolling back") && out.contains(&format!("rollback to release {}", &a_id[..12])), "{out}");
    assert!(out.contains("· a rollback isn't held to this environment's rules"), "{out}");
    assert!(out.contains(&format!("⚠ undoes {name}:")) && out.contains(&format!("by {name}-bob")), "{out}");
    assert!(out.contains("gate: passed"), "the gate runs: {out}");
    let got: serde_json::Value = reqwest::Client::new()
        .get(format!("{prod_url}/api/v1/engine"))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["deployment"]["release"], a_id, "{got}");

    // What the Releases page shows: what ran in prod, newest first (A again, by a rollback; C; A),
    // no rollback target left (C was left by a rollback); A running, with what it changes here
    // (nothing) and its manifest only when asked.
    let ran = get(format!("{prod_url}/api/v1/deployments"), &ann).await;
    let ran: Vec<(&str, bool, bool, bool)> = ran["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                &r["short"].as_str().unwrap()[..4],
                r["running"].as_bool().unwrap(),
                r["rollback"].as_bool().unwrap(),
                r["rollback_target"].as_bool().unwrap(),
            )
        })
        .collect();
    let (a4, c4) = (&a_id[..4], &c["id"].as_str().unwrap()[..4]);
    assert_eq!(ran, [(a4, true, true, false), (c4, false, false, false), (a4, false, false, false)]);
    let list = get(format!("{prod_url}/api/v1/releases"), &ann).await;
    let a_listed = list.as_array().unwrap().iter().find(|r| r["id"] == a_id).unwrap();
    assert_eq!((a_listed["running"].as_bool(), &a_listed["branches"]), (Some(true), &serde_json::json!(["main"])));
    let page = get(format!("{prod_url}/api/v1/releases/{a_id}"), &ann).await;
    let here = &page["here"];
    assert_eq!((here["running"].as_bool(), here["ran_before"].as_bool()), (Some(true), Some(true)), "{page:#}");
    assert_eq!((here["changes"].as_array().map(Vec::len), here["unchanged"].as_u64()), (Some(0), Some(1)), "{page:#}");
    assert!(page["manifest"].is_null(), "the manifest only when asked");
    let page = get(format!("{prod_url}/api/v1/releases/{a_id}?manifest=true"), &ann).await;
    assert!(page["manifest"]["interfaces"][&name].is_object(), "{page:#}");
    // C, seen from prod now: it changes the interface back.
    let page = get(format!("{prod_url}/api/v1/releases/{}", c["id"].as_str().unwrap()), &ann).await;
    let change = &page["here"]["changes"][0];
    assert_eq!((change["interface"].as_str(), change["change"].as_str()), (Some(name.as_str()), Some("changed")));
    assert_eq!(page["here"]["project_files_change"], false, "{page:#}");
    // How it would apply, read from the stored releases: only code changes, so in place.
    let plan = &page["here"]["plan"];
    assert_eq!(plan["changes"][0]["what"], serde_json::json!(["code"]), "{page:#}");
    assert_eq!(
        (plan["changes"][0].get("restarts"), plan["handover_because"].as_array().map(Vec::len)),
        (None, Some(0)),
        "between two messages: {page:#}"
    );
    // A's page (it runs): nothing to plan.
    let running = get(format!("{prod_url}/api/v1/releases/{a_id}"), &ann).await;
    assert!(running["here"]["plan"].is_null(), "{running:#}");

    // Again: C was left by a rollback, A runs: nothing earlier. To D (stored, never ran here): refused.
    let (ok, out) = deploy(&ann, &["--rollback", "--to", &prod_url, "-m", "again"]);
    assert!(!ok && out.contains("no earlier release ran in `prod` to roll back to"), "{out}");
    std::fs::write(dir.path().join("lib/codes.ts"), "export const LAB = \"LAB\"; // d\n").unwrap();
    git(dir.path(), &["commit", "-qam", "d"]);
    let d = release_json(dir.path(), &["-m", "d"]);
    let stored = reqwest::Client::new()
        .post(format!("{prod_url}/api/v1/releases"))
        .bearer_auth(&ann)
        .header("Content-Type", "application/gzip")
        .body(std::fs::read(d["file"].as_str().unwrap()).unwrap())
        .send()
        .await
        .unwrap();
    assert!(stored.status().is_success(), "{}", stored.text().await.unwrap());
    let (ok, out) = deploy(&ann, &["--rollback", &d["id"].as_str().unwrap()[..12], "--to", &prod_url, "-m", "d"]);
    assert!(!ok && out.contains("never ran in `prod`, so it isn't a rollback"), "{out}");

    // The file from the engine carries every record; the release's page says where it went.
    let client = reqwest::Client::new();
    let bytes = client
        .get(format!("{prod_url}/api/v1/releases/{a_id}/file"))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let fetched = ductus_runtime::release::read_bytes(&bytes, "fetched").unwrap();
    let mut went: Vec<&str> = fetched.manifest.deployed.iter().map(|p| p.environment.as_str()).collect();
    went.sort();
    assert_eq!((fetched.manifest.id.as_str(), went), (a_id, vec!["prod", "test", "uat"]));
    let page: serde_json::Value = client
        .get(format!("{prod_url}/api/v1/releases/{a_id}"))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["branches"], serde_json::json!(["main"]), "{page:#}");
    assert_eq!(page["deployed"].as_array().map(Vec::len), Some(3), "{page:#}");

    drop(prod_engine);
}

/// Composed releases and deploys in turn (0.7.5.3.2). A and B share `lib/shared.ts`. Release 2
/// changes both; Ann deploys only A from it: the engine composes release 1 with A from 2 (B as
/// it ran, in place, recorded with 2's commit for A). Release 3 changes the shared file: taking A
/// alone is refused, naming B. Release 4 changes A and B again; Ann deploys A from it and Bob B,
/// both at once: one waits its turn, the second composes over the first, and what runs at the end
/// is release 4 itself.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_deploy_takes_one_interface_out_of_a_release_and_deploys_sent_at_once_wait_their_turn() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let (port_a, port_b, api) = (free_port(), free_port(), free_port());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let (a, b) = (format!("cpa-{nanos}"), format!("cpb-{nanos}"));
    let work = tempfile::tempdir().unwrap();
    let interface = |name: &str, port: u16| {
        format!(
            "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\ndestinations:\n  out: {{ file: {{ dir: '{}' }}, script: tag.ts }}\n",
            work.path().join(format!("out-{name}")).display()
        )
    };
    let tag = "import type { Message } from \"@ductus/sdk\";\nimport { TAG } from \"./value.ts\";\nimport { PREFIX } from \"../../lib/shared.ts\";\n\nexport function transform(m: Message) {\n  m.set(\"MSH-5\", PREFIX + TAG);\n  return m;\n}\n";
    let files = |name: &str, file: &str| format!("interfaces/{name}/{file}");
    let (a_yaml, b_yaml) = (interface(&a, port_a), interface(&b, port_b));
    let dir = project(&[
        (".gitignore", "*.log\n"),
        ("ductus.yaml", "{}\n"),
        ("environments/dev.yaml", "variables: {}\n"),
        ("environments/prod.yaml", "variables: {}\n"),
        ("lib/shared.ts", "export const PREFIX = \"1-\";\n"),
        (files(&a, "interface.yaml").as_str(), a_yaml.as_str()),
        (files(&a, "tag.ts").as_str(), tag),
        (files(&a, "value.ts").as_str(), "export const TAG = \"A1\";\n"),
        (files(&b, "interface.yaml").as_str(), b_yaml.as_str()),
        (files(&b, "tag.ts").as_str(), tag),
        (files(&b, "value.ts").as_str(), "export const TAG = \"B1\";\n"),
    ]);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "first"]);
    let project_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    let _releases = Releases::of(dir.path());
    let (control, releases) = (work.path().join("control"), work.path().join("releases"));
    let bin = env!("CARGO_BIN_EXE_ductus");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let (ann_name, bob_name) = (format!("{a}-ann"), format!("{a}-bob"));
    let _tokens = Tokens::new([ann_name.clone(), bob_name.clone()]);
    let token = |name: &str| {
        let args = ["token", "create", name, "--role", "operator", "--permission", "deploy"];
        let out = Command::new(bin).args(args).current_dir(dir.path()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let (ann, bob) = (token(&ann_name), token(&bob_name));
    let to = format!("http://127.0.0.1:{api}");
    let deploying = |token: &str, args: &[&str]| {
        Command::new(bin)
            .arg("deploy")
            .args(args)
            .args(["--to", &to])
            .env("DUCTUS_API_TOKEN", token)
            .current_dir(dir.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let answer = |child: std::process::Child| {
        let out = child.wait_with_output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    };
    let deploy = |token: &str, args: &[&str]| answer(deploying(token, args));
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();
    let running = async || -> u32 {
        for _ in 0..600 {
            let engines = store.live_engines().await.unwrap();
            if let Some(e) = engines.iter().find(|e| e.interfaces.contains(&a) && e.interfaces.contains(&b)) {
                return e.pid as u32;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("no engine runs {a} and {b}");
    };
    // What A and B run, as recorded, in hex.
    let runs = async || -> (String, String) {
        let now = store.current_versions(&[a.as_str(), b.as_str()]).await.unwrap();
        let of = |name: &str| ductus_runtime::code::hex(&now.iter().find(|c| c.interface == name).unwrap().version);
        (of(&a), of(&b))
    };
    let version = |r: &serde_json::Value, name: &str| r["interfaces"][name]["version"].as_str().unwrap().to_string();

    let log = work.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut first = Child(
        Command::new(bin)
            .args(["run", "--releases", &releases.to_string_lossy(), "--release-project", &project_name])
            .args(["--env", "prod", "--threads", "2", "--api-listen", &format!("127.0.0.1:{api}")])
            .env("DUCTUS_DATABASE_URL", &db)
            .env("DUCTUS_CONTROL", &control)
            .env_remove("DUCTUS_PROJECT")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    assert!(wait_for_log(&log, "started interfaces=0", 60), "{}", read(&log));
    let one = release_json(dir.path(), &["-m", "first"]);
    let one_id = one["id"].as_str().unwrap().to_string();

    // Some interfaces before anything runs: nothing to take them over.
    let (ok, out) = deploy(&ann, &[one["file"].as_str().unwrap(), "--interface", &a, "-m", "too soon"]);
    assert!(!ok && out.contains("nothing runs here yet") && out.contains("whole first"), "{out}");
    let (ok, out) = deploy(&ann, &[&one_id[..12], "-m", "both interfaces"]);
    assert!(ok && out.contains("✓ handed over"), "{out}\n{}", read(&log));
    let exited = tokio::task::spawn_blocking(move || first.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "the engine before stops cleanly: {exited}");
    let engine = Terminate(running().await);

    // Release 2 changes A and B; Ann takes A alone.
    for (name, value) in [(&a, "A2"), (&b, "B2")] {
        std::fs::write(dir.path().join(files(name, "value.ts")), format!("export const TAG = \"{value}\";\n")).unwrap();
    }
    git(dir.path(), &["commit", "-qam", "A2 and B2"]);
    let two = release_json(dir.path(), &["-m", "A2 and B2"]);
    let two_short = &two["id"].as_str().unwrap()[..12];
    let (ok, out) = deploy(&ann, &[two["file"].as_str().unwrap(), "--interface", &a, "-m", "A2 only", "--json"]);
    assert!(ok, "{out}\n{}", read(&log));
    let report: serde_json::Value = serde_json::from_str(&out[out.find("{\n").unwrap()..]).unwrap();
    let composed = &report["composed"];
    assert_eq!(composed["interfaces"], serde_json::json!({ a.as_str(): "changed" }), "{report:#}");
    assert_eq!(
        (composed["from_short"].as_str(), composed["over_short"].as_str()),
        (Some(two_short), Some(&one_id[..12]))
    );
    assert_eq!((composed["is_from"].as_bool(), composed["stored"].as_bool()), (Some(false), Some(true)), "{report:#}");
    assert_eq!(report["applied"], "in_place", "{report:#}");
    let changed: Vec<&str> =
        report["plan"]["changes"].as_array().unwrap().iter().filter_map(|c| c["interface"].as_str()).collect();
    assert_eq!(changed, [a.as_str()], "only A changes: {report:#}");
    assert_eq!(running().await, engine.0, "in place, the same engine");
    assert_eq!(runs().await, (version(&two, &a), version(&one, &b)), "A from 2, B as it ran");
    let c1 = report["release"].as_str().unwrap().to_string();
    let stored = store.release_manifest(&ductus_runtime::deploy::unhex(&c1).unwrap()).await.unwrap().unwrap().0;
    assert_eq!(stored["composed"]["from"], two["id"], "{stored:#}");
    assert_eq!(stored["git"]["commit"], two["git"]["commit"], "the commit A came from");
    let now = store.current_versions(&[a.as_str()]).await.unwrap();
    assert_eq!(now[0].git_commit.as_deref(), two["git"]["commit"].as_str(), "recorded with that commit");

    // The same again: A from 2 is what runs.
    let (ok, out) = deploy(&ann, &[two_short, "--interface", &a, "-m", "again"]);
    assert!(!ok && out.contains("is what runs here already: nothing to do"), "{out}");

    // Release 3 changes the shared file: A alone would change B too.
    std::fs::write(dir.path().join("lib/shared.ts"), "export const PREFIX = \"3-\";\n").unwrap();
    git(dir.path(), &["commit", "-qam", "a new prefix"]);
    let three = release_json(dir.path(), &["-m", "prefix 3"]);
    let (ok, out) = deploy(&ann, &[three["file"].as_str().unwrap(), "--interface", &a, "-m", "A3"]);
    assert!(!ok, "{out}");
    assert!(out.contains(&format!("taking `{a}` alone would change other interfaces")), "{out}");
    assert!(
        out.contains("`lib/shared.ts` is different in release") && out.contains(&format!("`{b}` runs it too")),
        "{out}"
    );
    assert!(out.contains(&format!("--interface {a} --interface {b}`")), "{out}");
    assert_eq!(runs().await, (version(&two, &a), version(&one, &b)), "nothing changed");

    // Release 4 (the prefix back, A4 and B4): Ann's A and Bob's B sent at once.
    std::fs::write(dir.path().join("lib/shared.ts"), "export const PREFIX = \"1-\";\n").unwrap();
    for (name, value) in [(&a, "A4"), (&b, "B4")] {
        std::fs::write(dir.path().join(files(name, "value.ts")), format!("export const TAG = \"{value}\";\n")).unwrap();
    }
    git(dir.path(), &["commit", "-qam", "A4 and B4"]);
    let four = release_json(dir.path(), &["-m", "A4 and B4"]);
    let four_short = four["id"].as_str().unwrap()[..12].to_string();
    // Stored first, so both ask by id at once.
    let stored = reqwest::Client::new()
        .post(format!("{to}/api/v1/releases"))
        .bearer_auth(&ann)
        .header("Content-Type", "application/gzip")
        .body(std::fs::read(four["file"].as_str().unwrap()).unwrap())
        .send()
        .await
        .unwrap();
    assert!(stored.status().is_success(), "{}", stored.text().await.unwrap());
    let (ann_deploy, bob_deploy) = (
        deploying(&ann, &[&four_short, "--interface", &a, "-m", "Ann's A4", "--json"]),
        deploying(&bob, &[&four_short, "--interface", &b, "-m", "Bob's B4", "--json"]),
    );
    let ((ann_ok, ann_out), (bob_ok, bob_out)) =
        tokio::task::spawn_blocking(move || (answer(ann_deploy), answer(bob_deploy))).await.unwrap();
    assert!(ann_ok && bob_ok, "both deployed:\n{ann_out}\n{bob_out}\n{}", read(&log));
    let parse = |out: &str| -> serde_json::Value { serde_json::from_str(&out[out.find("{\n").unwrap()..]).unwrap() };
    let (ann_report, bob_report) = (parse(&ann_out), parse(&bob_out));
    let waited = |r: &serde_json::Value| r["waited_ms"].as_u64().unwrap();
    assert!(waited(&ann_report).max(waited(&bob_report)) >= 100, "one waited its turn: {ann_report:#}\n{bob_report:#}");
    // The second composed over the first: its `over` is the first's release, and it's 4 itself.
    let (first_report, second_report) = if waited(&ann_report) <= waited(&bob_report) {
        (&ann_report, &bob_report)
    } else {
        (&bob_report, &ann_report)
    };
    assert_eq!(second_report["composed"]["over_short"].as_str(), Some(&first_report["short"].as_str().unwrap()[..12]));
    assert_eq!(second_report["composed"]["is_from"], true, "{second_report:#}");
    assert_eq!(second_report["release"], four["id"], "{second_report:#}");
    assert_eq!(runs().await, (version(&four, &a), version(&four, &b)), "both took");
    assert_eq!(running().await, engine.0, "in place throughout");
    let got: serde_json::Value = reqwest::Client::new()
        .get(format!("{to}/api/v1/engine"))
        .bearer_auth(&ann)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["deployment"]["release"], four["id"], "{got}");
    // Each deployment recorded by whom: A's by Ann, B's by Bob.
    let now = store.current_versions(&[a.as_str(), b.as_str()]).await.unwrap();
    let by = |name: &str| now.iter().find(|c| c.interface == name).unwrap().by.clone();
    assert_eq!((by(&a), by(&b)), (ann_name.clone(), bob_name.clone()));
    drop(engine);
}

/// A record like `m`'s first, for hand-made records in tests.
fn uat_place(m: &ductus_runtime::release::Manifest) -> ductus_runtime::release::Place {
    ductus_runtime::release::Place { environment: "uat".into(), ..m.deployed[0].clone() }
}

/// A reload where there's no `systemctl reload` (0.7.4.4.2): `SIGHUP` applies the project as it is
/// now (before 0.7.4.4.2 it ended the engine). Since 0.7.5.3 in place where it can: nothing
/// changed, nothing to apply; a destination's folder changed, in place; a project that doesn't
/// load leaves the engine running as it was; ductus.yaml changed, a handover in its own process.
/// SIGTERM still stops it cleanly.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sighup_reloads_the_engine_in_its_own_process() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("sighup-{nanos}");
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\ndestinations: {{ out: {{ file: {{ dir: out }} }} }}\n",
        free_port()
    );
    let file = format!("interfaces/{name}/interface.yaml");
    let dir = project(&[(file.as_str(), config.as_str())]);
    // Its settings in an env file, as the Windows service's are: read again by a reload.
    let env_file = dir.path().join("ductus.env");
    std::fs::write(&env_file, "DUCTUS_DATABASE_CONNECTIONS=8\n").unwrap();
    let log = dir.path().join("engine.log");
    let file_log = std::fs::File::create(&log).unwrap();
    let mut engine = Child(
        Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root", &dir.path().to_string_lossy(), "--threads", "1", "--api-listen", "off"])
            .arg("--env-file")
            .arg(&env_file)
            .env("DUCTUS_DATABASE_URL", &db)
            .env_remove("DUCTUS_DATABASE_CONNECTIONS")
            .env_remove("DUCTUS_CONTROL")
            .stdout(file_log.try_clone().unwrap())
            .stderr(file_log)
            .spawn()
            .unwrap(),
    );
    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    assert!(wait_for_log(&log, "started interfaces=1", 60), "{}", read());
    let pid = engine.0.id().to_string();
    let signal = |name: &str| assert!(Command::new("kill").args(["-s", name, &pid]).status().unwrap().success());

    // Right after the start: it waits for the start's record, then finds nothing to apply.
    signal("HUP");
    assert!(wait_for_log(&log, "reload: nothing changed: the folder is what runs", 60), "{}", read());
    assert!(read().contains("a signal (SIGHUP)"), "{}", read());

    std::fs::write(dir.path().join(&file), config.replace("dir: out", "dir: out2")).unwrap();
    signal("HUP");
    assert!(wait_for_log(&log, "took its new code between two messages", 60), "in place: {}", read());
    assert!(!read().contains("handed over"), "{}", read());

    std::fs::write(dir.path().join(&file), format!("{config}bogus: true\n")).unwrap();
    signal("HUP");
    assert!(wait_for_log(&log, "the folder doesn't load", 60), "{}", read());
    assert!(read().contains("unknown field `bogus`"), "{}", read());
    assert!(engine.0.try_wait().unwrap().is_none(), "the engine goes on");

    std::fs::write(dir.path().join(&file), &config).unwrap();
    std::fs::write(dir.path().join("ductus.yaml"), "isolates: { heap_mb: 256 }\n").unwrap();
    signal("HUP");
    assert!(wait_for_log(&log, "handed over to a new engine in this process", 60), "{}", read());
    assert!(read().contains("ductus.yaml changed"), "{}", read());
    assert!(engine.0.try_wait().unwrap().is_none(), "the same process goes on");

    // The env file changed: only a new engine reads it, so the reload hands over, naming it.
    let handed = read().matches("handed over to a new engine in this process").count();
    std::fs::write(&env_file, "DUCTUS_DATABASE_CONNECTIONS=9\n").unwrap();
    signal("HUP");
    for _ in 0..600 {
        if read().matches("handed over to a new engine in this process").count() > handed {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(read().contains("the engine's settings changed (the database connections)"), "{}", read());
    assert_eq!(read().matches("handed over to a new engine in this process").count(), handed + 1, "{}", read());

    signal("TERM");
    let exited = tokio::task::spawn_blocking(move || engine.0.wait()).await.unwrap().unwrap();
    assert!(exited.success(), "stopped cleanly: {exited}\n{}", read());
}

/// `ductus release check` (0.7.4.3.2), the gate: against the environment's database, the tests of
/// what the release changes there (none when it changes nothing), validate reading only; nothing
/// written into the project, the database or the temporary folder it used; a changed file found.
#[tokio::test(flavor = "multi_thread")]
async fn the_gate_tests_what_a_release_changes_and_writes_nothing() {
    let port = free_port();
    let (dir, name) = release_project(port);
    let bundle = release_json(dir.path(), &["-m", "first"]);
    let file = bundle["file"].as_str().unwrap().to_string();

    // Without a database: every test, said.
    let (ok, out) = without_a_database(dir.path(), &["release", "check", &file, "--env", "prod"]);
    assert!(ok, "{out}");
    assert!(out.contains("no database (DUCTUS_DATABASE_URL)") && out.contains("1 passed"), "{out}");
    assert!(out.contains("passes the gate for prod"), "{out}");

    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    // Its own temporary folder: other tests' gates (a deploy's) make theirs in the shared one meanwhile.
    let tmp = tempfile::tempdir().unwrap();
    let gate = |file: &str, extra: &[&str]| -> (bool, serde_json::Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["release", "check", file, "--env", "prod", "--json"])
            .args(extra)
            .env("DUCTUS_DATABASE_URL", &db)
            .env("TMPDIR", tmp.path())
            .current_dir(dir.path())
            .output()
            .unwrap();
        let doc = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{e}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        });
        (out.status.success(), doc)
    };
    let snapshot = |dir: &Path| -> Vec<(String, u64)> {
        let mut seen = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    todo.push(e.path());
                } else {
                    seen.push((e.path().display().to_string(), e.metadata().unwrap().len()));
                }
            }
        }
        seen.sort();
        seen
    };
    let temporary = || -> usize {
        std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("ductus-release-"))
            .count()
    };
    let store = ductus_store::Store::connect(&db, 2).await.unwrap();

    // New there: its tests run.
    let (before, temps) = (snapshot(dir.path()), temporary());
    let (ok, doc) = gate(&file, &[]);
    assert!(ok, "{doc:#}");
    assert_eq!(doc["changes"]["new"], serde_json::json!([name]));
    assert_eq!(doc["tested"], serde_json::json!([name]));
    assert_eq!(snapshot(dir.path()), before, "the gate wrote into the project");
    assert_eq!(temporary(), temps, "the gate left its temporary folder");

    // Deployed (a start records what runs): the same release changes nothing, so no tests run.
    let log = dir.path().join("engine.log");
    let engine = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args([
            "run",
            "--root",
            &dir.path().to_string_lossy(),
            "--threads",
            "1",
            "--api-listen",
            "off",
            "--env",
            "prod",
        ])
        .env("DUCTUS_DATABASE_URL", &db)
        .stdout(std::fs::File::create(&log).unwrap())
        .stderr(std::fs::File::create(dir.path().join("engine.err.log")).unwrap())
        .spawn()
        .unwrap();
    let engine = Child(engine);
    assert!(wait_for_log(&log, "started interfaces=", 60), "{}", std::fs::read_to_string(&log).unwrap());
    let mut recorded = false;
    for _ in 0..100 {
        if !store.current_versions(&[name.as_str()]).await.unwrap().is_empty() {
            recorded = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(recorded, "{}", std::fs::read_to_string(&log).unwrap());
    drop(engine);
    let (ok, doc) = gate(&file, &[]);
    assert!(ok, "{doc:#}");
    assert_eq!(doc["changes"]["unchanged"], 1);
    assert_eq!(doc["tested"], serde_json::json!([]));
    assert!(doc["checks"].as_array().unwrap().iter().any(|c| c["text"].as_str().unwrap().contains("no tests to run")));
    let (ok, doc) = gate(&file, &["--all-tests"]);
    assert!(ok && doc["tested"] == serde_json::json!([name]), "{doc:#}");

    // A release changing the code: its interface's tests run, and a failing one fails the gate.
    edit(&dir.path().join("lib/codes.ts"), "\"LAB\"", "\"LAB2\"");
    let changed = release_json(dir.path(), &["--uncommitted", "--no-tests"]);
    git(dir.path(), &["checkout", "--", "lib/codes.ts"]);
    let (ok, doc) = gate(changed["file"].as_str().unwrap(), &[]);
    assert!(!ok, "{doc:#}");
    assert_eq!(doc["changes"]["changed"], serde_json::json!([name]));
    assert!(doc["shared"].is_null(), "another value of the same type is the version's diff to show: {doc:#}");
    let tests = doc["checks"].as_array().unwrap().iter().find(|c| c["section"] == "tests").unwrap();
    assert!(tests["text"].as_str().unwrap().contains("1 failed"), "{tests:#}");
    assert!(!doc.to_string().contains("ductus-release-"), "the temporary copy's path shows: {doc:#}");

    // A shared constant written differently: the gate names who uses it, and it passes.
    edit(&dir.path().join("lib/codes.ts"), "LAB: string", "LAB: \"LAB\" | \"RAD\"");
    let typed = release_json(dir.path(), &["--uncommitted", "--no-tests"]);
    git(dir.path(), &["checkout", "--", "lib/codes.ts"]);
    let (ok, doc) = gate(typed["file"].as_str().unwrap(), &[]);
    assert!(ok, "{doc:#}");
    let shared = serde_json::json!([
        { "file": "lib/codes.ts", "name": "LAB", "was": "string", "now": "\"LAB\" | \"RAD\"", "used_by": [name] }
    ]);
    assert_eq!(doc["shared"], shared, "{doc:#}");
    let note = format!("LAB in lib/codes.ts: string → \"LAB\" | \"RAD\"; used by {name}");
    assert!(
        doc["checks"].as_array().unwrap().iter().any(|c| c.to_string().contains(&note.replace('"', "\\\""))),
        "{doc:#}"
    );

    // A file changed after the release was made: refused before anything runs.
    let mut damaged = ductus_runtime::release::read(Path::new(&file)).unwrap();
    damaged.files[0].bytes.push(b'\n');
    let path = dir.path().join("damaged.tar.gz");
    ductus_runtime::release::write(&path, &damaged.manifest, &damaged.ancestry, &damaged.files).unwrap();
    let (ok, out) = without_a_database(dir.path(), &["release", "check", &path.to_string_lossy(), "--env", "prod"]);
    assert!(!ok && out.contains("don't match its id"), "{out}");
}

/// `ductus bench` with `--database-url` set to `url` (and DUCTUS_DATABASE_URL removed).
fn bench(url: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_ductus"))
        .arg("bench")
        .args(args)
        .arg("--database-url")
        .arg(url)
        .env_remove("DUCTUS_DATABASE_URL")
        .output()
        .unwrap()
}

/// `ductus bench` (0.8.1) runs the real engine in a schema of its own, says what it measured in
/// a JSON whose shape is pinned here (people keep and compare these), and drops its schema at
/// the end; a schema an earlier bench left over a day ago goes too, one another bench may be
/// using now stays. `--yes`: other tests' engines run on the same database meanwhile.
#[test]
fn bench_measures_in_a_schema_of_its_own_and_leaves_none_behind() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let tag = format!("{:06x}", (std::process::id() as u64 * 7919 + now) % 0xff_ffff);
    let (old, recent) = (format!("ductus_bench_{}_{tag}", now - 2 * 86_400), format!("ductus_bench_{now}_{tag}"));
    for name in [&old, &recent] {
        rt.block_on(ductus_store::testing::execute(&db, &format!("CREATE SCHEMA {name}"))).unwrap();
    }

    // With a small pool (`--database-connections`, as `ductus run`'s): its 16-connection scenarios still
    // run, waiting for a connection rather than failing.
    let out = bench(&db, &["--for", "1s", "--quick", "--json", "--yes", "--database-connections", "6"]);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let left = rt.block_on(ductus_store::scratch::left(&db)).unwrap();
    rt.block_on(ductus_store::testing::execute(&db, &format!("DROP SCHEMA IF EXISTS {recent} CASCADE"))).unwrap();
    assert!(out.status.success(), "{stdout}{stderr}");
    // (Which bench swept it, this one or another test's running beside it, isn't known: what it
    // says when it sweeps is the store's test.)

    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let keys = |v: &serde_json::Value| {
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys.join(" ")
    };
    assert_eq!(keys(&report), "advice commits database ductus machine passes scenarios seconds_per_scenario took_s");
    assert_eq!(keys(&report["machine"]), "cores cpu host memory_gb os");
    assert_eq!(keys(&report["database"]), "host location round_trip_ms schema synchronous_commit version");
    assert_eq!(keys(&report["commits"]), "count median_ms p99_ms");
    assert_eq!(report["passes"], 1, "{report}");
    let scenarios = report["scenarios"].as_array().unwrap();
    let ids: Vec<_> = scenarios.iter().map(|s| s["id"].as_str().unwrap()).collect();
    let cores = report["machine"]["cores"].as_u64().unwrap();
    let mut expected = vec![
        "mllp-strict-1",
        "mllp-strict-16",
        "mllp-relaxed-16",
        "fanout-1",
        "fanout-5",
        "fanout-25",
        "file-csv",
        "http-respond-1",
        "http-respond-16",
        "transforms-1",
        "transforms-all",
        "memory-idle",
    ];
    if cores == 1 {
        expected.retain(|id| *id != "transforms-all");
    }
    assert_eq!(ids, expected);
    // Each number in its order (the report's columns), each a range over the passes.
    let numbers = |id: &str| {
        let s = scenarios.iter().find(|s| s["id"] == id).unwrap();
        assert_eq!(keys(s), "id name numbers");
        let numbers = s["numbers"].as_object().unwrap();
        for (key, range) in numbers {
            assert_eq!(keys(range), "high low passes", "{id} {key}");
            assert_eq!(range["passes"].as_array().unwrap().len(), 1, "{id} {key}");
            // Delivery may not settle a batch within one measured second on a loaded machine
            // (CI's windows-tests: relaxed on 16 connections delivered 0 in runs 46092627678 and
            // 46213566475, one worker's first batch of file writes still in hand): the report
            // calls that falling behind. Every other number is above zero.
            let at_least = if key == "delivered_per_second" { 0.0 } else { f64::MIN_POSITIVE };
            assert!(range["low"].as_f64().unwrap() >= at_least, "{id} {key}: {range}");
        }
        numbers.keys().cloned().collect::<Vec<_>>().join(" ")
    };
    for id in ["mllp-strict-1", "mllp-strict-16", "mllp-relaxed-16"] {
        assert_eq!(numbers(id), "stored_per_second ack_p50_ms ack_p99_ms delivered_per_second");
    }
    for id in ["fanout-1", "fanout-5", "fanout-25"] {
        assert_eq!(numbers(id), "stored_per_second all_delivered_s deliveries_per_second");
    }
    assert_eq!(numbers("file-csv"), "rows_per_second");
    for id in ["http-respond-1", "http-respond-16"] {
        assert_eq!(numbers(id), "requests_per_second p50_ms p99_ms");
    }
    assert_eq!(numbers("transforms-1"), "transforms_per_second per_thread_per_second");
    assert_eq!(numbers("memory-idle"), "memory_100_mb memory_1000_mb per_interface_mb interfaces_per_gb ready_1000_s");
    assert!(report["commits"]["median_ms"].as_f64().unwrap() > 0.0, "{report}");
    assert!(report["machine"]["cores"].as_u64().unwrap() >= 1, "{report}");
    assert!(!report["advice"].as_array().unwrap().is_empty(), "{report}");

    let schema = report["database"]["schema"].as_str().unwrap();
    assert!(schema.starts_with("ductus_bench_"), "{schema}");
    assert!(!left.iter().any(|s| s == schema), "the bench's schema was dropped: {left:?}");
    assert!(!left.contains(&old), "the old one was swept: {left:?}");
    assert!(left.contains(&recent), "one that may be in use stayed: {left:?}");
}

/// What `ductus bench` refuses before making anything: a URL that sets `options` (the bench adds
/// its own `search_path`), and a database an engine runs on, unless `--yes` (both would be
/// slower, and its numbers wrong).
#[test]
fn bench_refuses_a_url_with_options_and_a_live_engine_without_yes() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let join = if db.contains('?') { '&' } else { '?' };
    let out = bench(&format!("{db}{join}options=-c%20work_mem%3D8MB"), &["--for", "1s"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("give the URL without `options=`"), "{said}");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _engine = rt.block_on(ductus_store::testing::connection_named(&db, "ductus engine lock")).unwrap();
    let out = bench(&db, &["--for", "1s"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("running on this database") && said.contains("give --yes to bench anyway"), "{said}");
}

/// Ctrl-C in the middle of a bench stops its engine and drops its schema before it exits.
#[cfg(unix)]
#[test]
fn a_bench_stopped_with_ctrl_c_drops_its_schema() {
    use std::io::{BufRead, BufReader};
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let mut child = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["bench", "--for", "30s", "--yes", "--database-url", &db])
        .env_remove("DUCTUS_DATABASE_URL")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    // Interrupted while the engine runs, sending (the first scenario's 30 s).
    for line in lines.by_ref() {
        let line = line.unwrap();
        said += &format!("{line}\n");
        if line.contains("MLLP strict, 1 connection") {
            break;
        }
    }
    let schema = said
        .lines()
        .find_map(|l| l.strip_prefix("benching in the schema "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("{said}"))
        .to_string();
    std::thread::sleep(std::time::Duration::from_secs(2));
    // SAFETY: kill(2) on our own child's pid.
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    for line in lines {
        said += &format!("{}\n", line.unwrap());
    }
    let status = child.wait().unwrap();
    assert!(!status.success() && said.contains("stopped (Ctrl-C)"), "{status}: {said}");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let left = rt.block_on(ductus_store::scratch::left(&db)).unwrap();
    assert!(!left.contains(&schema), "{schema} is still there: {said}");
}

/// `ductus bench interface` runs an interface's real code on its fixtures in a loop, its lookups
/// mocked at the latency given: a 5 ms lookup caps one thread near 200 messages a second, each
/// call counted, every destination's decision counted (a lookup answering no rows takes the
/// code's other path: said); `--rows` gives the rows; no database needed; `--count` exact.
#[test]
fn bench_interface_runs_the_code_with_its_lookups_mocked() {
    let dir = project(&[
        (
            "interfaces/orders/interface.yaml",
            "name: orders\nsource: { mllp: { port: 6661 } }\nscript: route.ts\ndestinations:\n  lab:\n    mllp: { host: 127.0.0.1, port: 7001 }\n    transform: toLab\n  audit:\n    file: { dir: out }\n    transform: toAudit\n",
        ),
        (
            "interfaces/orders/route.ts",
            "import { db, quarantine, type Message } from \"@ductus/sdk\";\n\nexport async function toLab(msg: Message) {\n  const npi = await db(\"provider_db\").one(\"SELECT npi FROM providers WHERE id = $1\", [msg.get(\"PID-3\")]);\n  if (!npi) throw quarantine(\"no provider\");\n  msg.set(\"MSH-5\", \"LAB\");\n  return msg;\n}\n\nexport async function toAudit(msg: Message) {\n  await db(\"audit_db\").execute(\"INSERT INTO seen VALUES ($1)\", [msg.get(\"MSH-10\")]);\n  return msg;\n}\n",
        ),
        ("interfaces/orders/fixtures/o01.hl7", "MSH|^~\\&|EHR|HOSP|X|HOSP|20261101||ORM^O01|77|P|2.5\rPID|1||123456\r"),
        ("interfaces/orders/fixtures/o02.hl7", "MSH|^~\\&|EHR|HOSP|X|HOSP|20261101||ORM^O01|78|P|2.5\rPID|1||654321\r"),
        ("rows.json", "[{ \"npi\": \"1093817465\" }]"),
    ]);
    let bench = |args: &[&str]| {
        let mut all = vec!["bench", "interface", "orders"];
        all.extend_from_slice(args);
        ductus(dir.path(), &all)
    };

    // No rows: every message takes the quarantine path, and the report says why.
    let (ok, out) = bench(&["--count", "50", "--mock", "provider_db=5ms", "--mock", "audit_db=1ms"]);
    assert!(ok, "{out}");
    for expected in [
        "orders: ",
        " on 1 thread (no ordering key: one message at a time), 2 messages from its fixtures, in turn; databases and APIs mocked, nothing sent\n",
        "50 messages\n",
        "  CPU: ",
        " a message on its thread; JavaScript heap: ",
        " a thread after the warm-up\n",
        "  audit: 100% sent; decode ",
        "  lab: 100% quarantined; decode ",
        ", lookups ",
        "\n      first: o0",
        ".hl7: no provider\n",
        // (on a loaded machine a "(waited … : the threads outnumber the cores)" goes between: the
        // waits themselves are checked loosely below, from the JSON)
        "  database `audit_db`: 1.00 calls per message, each mocked at 1.00 ms",
        ", writes, answered as done (nothing is written)\n",
        "  database `provider_db`: 1.00 calls per message, each mocked at 5.00 ms",
        ", answering no rows (give some: `--rows provider_db=rows.json`)\n",
        "→ some messages were quarantined or retried with lookups answering nothing",
        "  → The lookups are the limit: a message waits ",
        "most on database `provider_db`",
        "  → At 150/s (a busy feed's peak; give yours with `--peak`) it ",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }

    // With rows, the usual path; JSON pins the shape and the latency's limit holds.
    let (ok, out) = bench(&["--count", "100", "--mock", "db=5ms", "--rows", "provider_db=rows.json", "--json"]);
    assert!(ok, "{out}");
    let document: serde_json::Value = parse_json(&out);
    let load = &document["load"];
    assert_eq!(
        (load["messages"].as_u64(), load["threads"].as_u64(), load["inputs"].as_u64()),
        (Some(100), Some(1), Some(2))
    );
    let decisions = load["decisions"].as_array().unwrap();
    assert_eq!(
        decisions[0],
        serde_json::json!({ "destination": "audit", "sent": 100, "filtered": 0, "quarantined": 0, "retried": 0 })
    );
    assert_eq!(decisions[1]["sent"], 100, "{load}");
    let lookups = load["lookups"].as_array().unwrap();
    let calls: Vec<(&str, u64, u64, bool)> = lookups
        .iter()
        .map(|l| {
            let n = |k: &str| l[k].as_u64().unwrap();
            (l["name"].as_str().unwrap(), n("calls"), n("writes"), l["given_rows"].as_bool().unwrap())
        })
        .collect();
    assert_eq!(calls, [("audit_db", 100, 100, false), ("provider_db", 100, 0, true)]);
    // Never answered early. How late is the timer's own test's (ductus-runtime
    // `the_mocks_timer_wakes_at_its_deadline_not_on_a_tick`): here the whole suite runs beside it,
    // and CI's Windows runner stretched 5 ms mocks to 8 and 13 ms on average (0.8.2.4).
    assert!(lookups.iter().all(|l| l["waited_ms"].as_f64().unwrap() >= 5.0), "{load}");
    // Two 5 ms waits a message, one thread: at most 100/s, and the p50 at least 10 ms.
    let (rate, p50) = (load["per_second"].as_f64().unwrap(), load["p50_ms"].as_f64().unwrap());
    assert!(rate <= 101.0 && p50 >= 10.0, "{load}");
    assert_eq!(document["mocks"]["db_ms"], 5.0);
    // Where the time went: each destination's lookups are its 5 ms wait, the rest is code.
    let stages = load["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 2, "{load}");
    for s in stages {
        let ms = |k: &str| s[k].as_f64().unwrap();
        assert!(ms("lookups_ms") >= 5.0, "{s}");
        // The code's own time is small beside its wait (1.0 ms on a loaded CI runner, 0.1 idle).
        assert!(ms("decode_ms") > 0.0 && ms("code_ms") < ms("lookups_ms") / 2.0 && ms("serialize_ms") > 0.0, "{s}");
        assert_eq!(s["timed"], 100);
    }
    let lookups_ms = load["lookups_ms"].as_f64().unwrap();
    assert!(lookups_ms >= 10.0 && load["heap_mb"].as_f64().unwrap() > 1.0, "{load}");
    // A debug build's code takes ~2 ms of CPU a message (2.04 on 0.8.2.2's own commit): well
    // under the 10 ms it waits, which would all be CPU if the waits spun.
    assert!(load["cpu_ms"].as_f64().unwrap() < lookups_ms / 2.0, "the waits take no CPU: {load}");
    assert!(load.get("key_ms").is_none(), "no key functions: {load}");
    // The code's own time kept busy, from a second run with the mocks answering at once.
    let own = load["own_warm_ms"].as_f64().unwrap_or_else(|| panic!("measured kept busy: {load}"));
    assert!(own > 0.0 && own < lookups_ms / 2.0, "{load}");
    // 150/s is more than one thread does with two 5 ms waits a message (~90/s, 41 on a loaded CI
    // runner): the threads that rate takes, and the key it needs for them; with `--peak` under its
    // rate, a share of it.
    let peak = document["verdict"][1].as_str().unwrap();
    let threads = (150.0 / load["per_thread_per_second"].as_f64().unwrap()).ceil();
    assert!(peak.starts_with("At 150/s (a busy feed's peak"), "{peak}");
    assert!(threads >= 2.0 && peak.contains(&format!("needs about {threads} threads")), "{peak}");
    assert!(peak.contains("give it an ordering key"), "{peak}");
    let (ok, out) = bench(&["--count", "20", "--mock", "db=1ms", "--rows", "provider_db=rows.json", "--peak", "10"]);
    assert!(ok && out.contains("  → At your peak of 10/s it uses "), "{out}");

    // `--threads` is said as given; a mock or rows file that can't be read is refused saying how.
    let (ok, out) = bench(&["--count", "20", "--threads", "2", "--mock", "db=1ms"]);
    assert!(ok && out.contains(" on 2 threads (`--threads 2`)"), "{out}");
    let (ok, out) = bench(&["--mock", "db"]);
    assert!(!ok && out.contains("`--mock db`: give a kind or a resource and a latency, as `db=5ms`"), "{out}");
    let (ok, out) = bench(&["--rows", "provider_db=missing.json"]);
    assert!(!ok && out.contains("`--rows provider_db=missing.json`: reading missing.json"), "{out}");
}

/// `ductus bench interface` on a respond-mode interface: each fixture a request (here whole
/// `.request.json`s), its answers counted by status. Its lookups are mocked unless `--real`, which
/// reaches the real system (a stand-in API here, counting what it's asked), says the environment
/// first, asks (refused without a terminal unless `--yes`) and is refused outright for production.
#[test]
fn bench_interface_answers_requests_and_reaches_real_systems_only_when_asked() {
    use std::io::{BufRead, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    // The stand-in: answers every request `{}`, on kept-alive connections, counting them.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let served = std::sync::Arc::new(AtomicU64::new(0));
    let counter = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counter = counter.clone();
            std::thread::spawn(move || {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut stream = stream;
                loop {
                    let mut line = String::new();
                    let mut first = true;
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        if line == "\r\n" && !first {
                            break;
                        }
                        first = false;
                    }
                    counter.fetch_add(1, Ordering::Relaxed);
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}");
                }
            });
        }
    });
    let script = format!(
        "import {{ fetch, response, type HttpRequest }} from \"@ductus/sdk\";\n\nexport async function transform(req: HttpRequest) {{\n  if (req.params.mrn === \"0\") return response({{ status: 404, body: {{ error: \"no such patient\" }} }});\n  const found = await fetch(\"http://127.0.0.1:{port}/patients/\" + req.params.mrn);\n  return response({{ body: {{ mrn: req.params.mrn, status: found.status }} }});\n}}\n"
    );
    let dir = project(&[
        (
            "interfaces/patients/interface.yaml",
            "name: patients\nsource: { http: { port: 7311, path: \"/patients/{mrn}\", method: GET, mode: respond } }\nformat: json\nscript: answer.ts\n",
        ),
        ("interfaces/patients/answer.ts", &script),
        ("interfaces/patients/fixtures/a.request.json", "{ \"params\": { \"mrn\": \"123\" } }"),
        ("interfaces/patients/fixtures/b.request.json", "{ \"params\": { \"mrn\": \"0\" } }"),
        ("environments/dev.yaml", ""),
        ("environments/test.yaml", ""),
        ("environments/prod.yaml", ""),
    ]);
    let bench = |args: &[&str]| {
        let mut all = vec!["bench", "interface", "patients", "--count", "40"];
        all.extend_from_slice(args);
        ductus(dir.path(), &all)
    };

    // Mocked: nothing reaches the API; the answers by status, the lookup per request.
    let (ok, out) = bench(&["--mock", "fetch=1ms"]);
    assert!(ok, "{out}");
    for expected in [
        " on 1 thread (respond mode: one thread answers its requests), 2 requests from its fixtures, in turn; databases and APIs mocked, nothing sent\n",
        "  response: 50% answered 200, 50% answered 404; decode ",
        // (on a loaded machine a "(waited … : the threads outnumber the cores)" goes between)
        "  fetch() to URLs: 0.50 calls per request, each mocked at 1.00 ms",
        ", answering 200 `{}` (give a body: `--rows fetch=body.json`)",
        "  each request: p50 ",
        "  → At 150/s (a busy feed's peak; give yours with `--peak`) it uses ",
        " of what one engine answers (",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    assert_eq!(served.load(Ordering::Relaxed), 0);

    // `--real`: never production; elsewhere said first and asked (no terminal here: `--yes`).
    let (ok, out) = bench(&["--env", "prod", "--real", "--yes"]);
    assert!(!ok && out.contains("`prod` reads as a production environment (`prod`)"), "{out}");
    let (ok, out) = bench(&["--env", "test", "--real"]);
    assert!(!ok, "{out}");
    assert!(out.contains("`patients` against environment `test`'s real systems: no databases or APIs in its resources.yaml (fetch() to URLs is real too)."), "{out}");
    assert!(out.contains("add --yes to run without asking"), "{out}");
    let (ok, out) = bench(&["--env", "test", "--real", "--mock", "db=1ms"]);
    assert!(!ok && out.contains("cannot be used with"), "mocks and --real don't mix: {out}");
    assert_eq!(served.load(Ordering::Relaxed), 0, "nothing reached it before it was allowed");

    let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
        .args(["bench", "interface", "patients", "--count", "40", "--env", "test", "--real", "--yes", "--json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("against environment `test`'s real systems"), "{said}");
    let document: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let load = &document["load"];
    assert_eq!(
        (load["real"].as_bool(), load["respond"].as_bool(), load["env"].as_str()),
        (Some(true), Some(true), Some("test"))
    );
    assert_eq!(load["decisions"][0]["statuses"], serde_json::json!({ "200": 20, "404": 20 }), "{load}");
    let fetched = &load["lookups"][0];
    assert_eq!((fetched["kind"].as_str(), fetched["calls"].as_u64()), (Some("fetch"), Some(20)), "{load}");
    assert!(fetched.get("latency_ms").is_none() && document["mocks"].is_null(), "{document}");
    // The warm-up's calls and the 20 measured ones all reached it.
    assert!(served.load(Ordering::Relaxed) > 20, "{}", served.load(Ordering::Relaxed));
}

/// `--pool` and `--role` (1.2.5) are a cluster member's: alone they're refused before anything
/// connects, saying what to add; a pool's name is checked as `pool:` checks it.
#[test]
fn pools_and_roles_need_a_cluster() {
    let project = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ductus"))
            .args(["run", "--root"])
            .arg(project.path())
            .args(args)
            .env_remove("DUCTUS_CLUSTER")
            .env_remove("DUCTUS_POOL")
            .env_remove("DUCTUS_ROLE")
            .env("DUCTUS_DATABASE_URL", "postgres://nobody@127.0.0.1:1/none")
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for args in [&["--pool", "epic"][..], &["--role", "deliver"], &["--role", "intake", "--pool", "a,b"]] {
        let (ok, said) = run(args);
        assert!(
            !ok && said.contains("`--pool` and `--role` are for members of a cluster: add `--cluster NAME`"),
            "{said}"
        );
    }
    let (ok, said) = run(&["--cluster", "east", "--pool", "Epic"]);
    assert!(!ok && said.contains("a pool's name is 1 to 63 lower-case letters"), "{said}");
    let (ok, said) = run(&["--cluster", "east", "--role", "ingest"]);
    assert!(
        !ok && said.contains("a role is `intake` (listen and store), `deliver` (read lanes and send) or `both`"),
        "{said}"
    );
}
