//! The scripts that decide what a release is called, carries and may change (1.0.5). Each runs as
//! CI runs it. Linux only: their jobs are, and they use GNU tools.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs a script with `args`, `input` on stdin: (succeeded, stdout, stderr).
fn script(root: &Path, name: &str, args: &[&str], input: &str) -> (bool, String, String) {
    script_with(root, name, args, input, &[])
}

/// `script` with environment variables set.
fn script_with(root: &Path, name: &str, args: &[&str], input: &str, env: &[(&str, &str)]) -> (bool, String, String) {
    let program = if name.ends_with(".py") { "python3" } else { "bash" };
    let mut child = Command::new(program)
        .arg(root.join("scripts/dev").join(name))
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A script that stops before reading its input closes the pipe: what it says matters, not that.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.success(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn an_image_gets_the_tags_its_version_is_the_newest_of() {
    let tags = |version: &str, released: &str| {
        let (ok, out, err) = script(&repo(), "image-tags.sh", &[version], &released.replace(' ', "\n"));
        assert!(ok, "{err}");
        out.split_whitespace().map(str::to_string).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(tags("1.0.0", "v0.8.0 v0.9.0"), "1.0.0 1.0 1");
    assert_eq!(tags("v1.0.0", "v0.9.0 v1.0.0"), "1.0.0 1.0 1", "already published, and with its v");
    assert_eq!(tags("1.0.10", "v1.0.0 v1.0.9"), "1.0.10 1.0 1", "10 is after 9");
    // A patch of the minor before: `1` stays on the newest minor.
    assert_eq!(tags("1.0.3", "v1.0.2 v1.1.0"), "1.0.3 1.0");
    // An older patch published late moves nothing.
    assert_eq!(tags("1.0.1", "v1.0.0 v1.0.2"), "1.0.1");
    assert_eq!(tags("1.1.0-rc.1", "v1.0.0"), "1.1.0-rc.1", "a pre-release is only itself");
    assert_eq!(tags("1.1.0", "v1.0.0 v1.2.0-rc.1"), "1.1.0 1.1 1", "a later pre-release isn't newer");
    assert_eq!(tags("0.9.1", "v0.9.0"), "0.9.1 0.9", "no `0`");
    assert_eq!(tags("1.0.0", "v10.0.0 v11.0.0"), "1.0.0 1.0 1", "10 isn't a 1");
    assert!(!script(&repo(), "image-tags.sh", &["latest"], "").0);
}

#[test]
fn the_newest_full_release_is_the_supported_one() {
    let on = |today: &str, released: &[&str]| {
        let input = released.join("\n") + "\n";
        let (ok, out, err) = script_with(&repo(), "supported-releases.sh", &[], &input, &[("SUPPORTED_TODAY", today)]);
        assert!(ok, "{err}");
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let supported = |released: &[&str]| on("2030-01-01", released);
    // Before 1.0, the newest of any kind, whatever the order they're listed in.
    let before = ["v0.9.0 2026-12-09T01:00:00Z", "v0.8.0 2026-11-30T01:00:00Z"];
    assert_eq!(supported(&before), "v0.9.0");
    let candidate = [&before[..], &["v1.0.0-rc.1 2027-01-10T00:00:00Z"]].concat();
    assert_eq!(supported(&candidate), "v1.0.0-rc.1");
    // From 1.0, only full releases (0.9 is never the minor before); an older minor's late patch
    // isn't the newest; 1.10 is after 1.9.
    let one = [&candidate[..], &["v1.0.0 2027-01-20T00:00:00Z", "v1.1.0-rc.1 2027-02-01T00:00:00Z"]].concat();
    assert_eq!(on("2027-02-02", &one), "v1.0.0");
    let patched = [&one[..], &["v1.1.0 2027-04-10T00:00:00Z", "v1.0.1 2027-05-01T00:00:00Z"]].concat();
    assert_eq!(supported(&patched), "v1.1.0");
    assert_eq!(supported(&["v1.9.0 2028-01-01T00:00:00Z", "v1.10.2 2028-05-01T00:00:00Z"]), "v1.10.2");
    // The minor before, its newest patch, for 90 days after the newest minor's first release.
    assert_eq!(on("2027-05-15", &patched), "v1.1.0 v1.0.1");
    assert_eq!(on("2027-07-08", &patched), "v1.1.0 v1.0.1");
    assert_eq!(on("2027-07-09", &patched), "v1.1.0");
    let later = [&patched[..], &["v1.1.1 2027-06-01T00:00:00Z"]].concat();
    assert_eq!(on("2027-06-02", &later), "v1.1.1 v1.0.1");
    // Across a major too.
    assert_eq!(on("2029-02-01", &["v1.4.3 2028-12-01T00:00:00Z", "v2.0.0 2029-01-01T00:00:00Z"]), "v2.0.0 v1.4.3");
}

/// A repository holding what patch-branch.sh and dependency-diff.py read, committed and tagged v1.0.0.
fn released() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("Cargo.toml", "[workspace.package]\nversion = \"1.0.0\"\n"),
        ("crates/ductus-service/Cargo.toml", "[package]\nname = \"ductus-service\"\nversion = \"1.0.0\"\n"),
        ("crates/ductus-store/migrations/0041_baseline.sql", "select 1;\n"),
        ("surface/cli.txt", "ductus\n"),
        ("rust-toolchain.toml", "[toolchain]\nchannel = \"1.99.1\"\n"),
        ("scripts/dev/tsc.sh", "VERSION=7.0.2\n"),
        ("Dockerfile", "FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bd\n"),
        ("docs/reference/libraries.md", "| `rustls` | 0.23.45 |\n| `tiberius` (fork) | 0.13.0 |\n| `windows-sys` |\n"),
        ("Cargo.lock", LOCK),
        ("ui/package-lock.json", NPM),
    ];
    for (path, text) in files {
        write(dir.path(), path, text);
    }
    for name in ["patch-branch.sh", "dependency-diff.py"] {
        std::fs::copy(repo().join("scripts/dev").join(name), dir.path().join("scripts/dev").join(name)).unwrap();
    }
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "1.0.0"]);
    git(dir.path(), &["tag", "v1.0.0"]);
    dir
}

const LOCK: &str = r#"
[[package]]
name = "ductus"
version = "1.0.0"

[[package]]
name = "rustls"
version = "0.23.45"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "tempfile"
version = "3.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "tiberius"
version = "0.13.0"
source = "git+https://github.com/thorst/tiberius?rev=23e83c3bec#23e83c3bec72b01d11347bddd9a954b1e7f3b781"

[[package]]
name = "windows-sys"
version = "0.59.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "windows-sys"
version = "0.61.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;

const NPM: &str = r#"{"packages": {"": {"version": "1.0.0"}, "node_modules/react": {"version": "19.2.0"},
"node_modules/vite": {"version": "8.0.0", "dev": true}}}"#;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
    let out = Command::new("git").arg("-C").arg(root).args(identity).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_patch_changes_no_migration_and_no_public_name() {
    let dir = released();
    let root = dir.path();
    let check = |reference: &str| {
        let (ok, out, err) = script(root, "patch-branch.sh", &[reference], "");
        (ok, out + &err)
    };
    write(root, "Cargo.toml", "[workspace.package]\nversion = \"1.0.1\"\n");
    for reference in ["refs/heads/v1.0.x", "v1.0.x", "refs/tags/v1.0.1"] {
        let (ok, said) = check(reference);
        assert!(ok && said.contains("ok: Cargo.toml says 1.0.1") && !said.contains("NOTE"), "{reference}: {said}");
    }

    // A new migration, before it's added to Git and after it's committed; an edited one.
    write(root, "crates/ductus-store/migrations/0042_new.sql", "select 2;\n");
    let (ok, said) = check("refs/heads/v1.0.x");
    assert!(!ok && said.contains("0042_new.sql") && said.contains("a patch release has no migration"), "{said}");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "a migration"]);
    assert!(!check("refs/tags/v1.0.1").0, "on the tag too");
    // Elsewhere a migration is ordinary: main, a minor's first release, a pre-release, a feature branch.
    for reference in ["refs/heads/main", "refs/tags/v1.1.0", "refs/tags/v1.0.1-rc.1", "refs/heads/1.0.5", ""] {
        let (ok, said) = check(reference);
        assert!(ok && said.contains("nothing to check"), "{reference}: {said}");
    }
    git(root, &["rm", "-q", "crates/ductus-store/migrations/0042_new.sql"]);
    write(root, "crates/ductus-store/migrations/0041_baseline.sql", "select 3;\n");
    assert!(!check("refs/heads/v1.0.x").0, "an edited migration");
    write(root, "crates/ductus-store/migrations/0041_baseline.sql", "select 1;\n");
    assert!(check("refs/heads/v1.0.x").0);

    write(root, "surface/cli.txt", "ductus\nductus new\n");
    let (ok, said) = check("refs/heads/v1.0.x");
    assert!(!ok && said.contains("no public name"), "{said}");
    write(root, "surface/cli.txt", "ductus\n");

    // The launcher may change (a fix in it), but somebody must be told what it costs.
    let launcher = "[package]\nname = \"ductus-service\"\nversion = \"1.0.1\"\n";
    write(root, "crates/ductus-service/Cargo.toml", launcher);
    let (ok, said) = check("refs/heads/v1.0.x");
    assert!(ok && said.contains("goes from 1.0.0 to 1.0.1: this patch stops the service once"), "{said}");

    write(root, "Cargo.toml", "[workspace.package]\nversion = \"1.1.0-dev\"\n");
    assert!(!check("refs/heads/v1.0.x").0, "a version of another minor");
}

#[test]
fn the_dependency_diff_says_what_a_patch_changed() {
    let dir = released();
    let root = dir.path();
    let diff = |args: &[&str]| {
        let (ok, out, err) = script(root, "dependency-diff.py", args, "");
        assert!(ok, "{err}");
        out
    };
    assert_eq!(
        diff(&["v1.0.0"]),
        "## Libraries changed since 1.0.0\n\nNone: the same libraries, compiler and base images.\n"
    );

    // Our own version isn't a library; a crate only tests use is counted, not listed.
    let patched = LOCK
        .replace("name = \"ductus\"\nversion = \"1.0.0\"", "name = \"ductus\"\nversion = \"1.0.1\"")
        .replace("0.23.45", "0.23.46")
        .replace("3.1.0", "3.2.0");
    write(root, "Cargo.lock", &patched);
    assert_eq!(
        diff(&["v1.0.0"]),
        "## Libraries changed since 1.0.0\n\nOnly `rustls` 0.23.45 → 0.23.46.\n\n\
         Also 1 crate only tests use, not in the program.\n"
    );

    // One of two versions of a crate, a fork's commit, npm, the compiler, an image: a longer list is folded.
    let more = patched.replace("0.59.0", "0.60.0").replace("#23e83c3bec7", "#c0ffee1bec7");
    write(root, "Cargo.lock", &more);
    write(root, "ui/package-lock.json", &NPM.replace("19.2.0", "19.2.1").replace("8.0.0", "8.1.0"));
    write(root, "rust-toolchain.toml", "[toolchain]\nchannel = \"1.99.2\"\n");
    write(root, "Dockerfile", "FROM debian:trixie-slim@sha256:0123456789abcdef\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "1.0.1"]);
    git(root, &["tag", "v1.0.1"]);
    let said = diff(&["v1.0.0", "v1.0.1"]);
    for line in [
        "<details><summary>Rust crates in the program: 3, The web UI's packages: 1, Build tools and base images: 2</summary>",
        "- `rustls` 0.23.45 → 0.23.46",
        "- `tiberius` 0.13.0 (23e83c3) → 0.13.0 (c0ffee1)",
        "- `windows-sys` 0.59.0 → 0.60.0",
        "- `react` 19.2.0 → 19.2.1",
        "- `Rust` 1.99.1 → 1.99.2",
        "- image `debian` trixie-slim (8aa5a7bf5a19) → trixie-slim (0123456789ab)",
    ] {
        assert!(said.contains(line), "no {line:?} in {said}");
    }
    assert!(!said.contains("vite"), "a development package: {said}");
    assert!(!script(root, "dependency-diff.py", &["v0.1.0"], "").0, "a tag that isn't there");
}

#[test]
fn a_chart_is_pushed_only_as_the_release_it_says_it_is() {
    // publish-chart.sh checks the file before it pushes anything, so no registry is needed here.
    // helm is on CI's runners and installed by k8s-tools.sh; without it, nothing to check.
    let helm = |args: &[&str]| Command::new("helm").args(args).output();
    if helm(&["version", "--short"]).is_err() {
        eprintln!("helm isn't installed: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().to_str().unwrap();
    let chart = repo().join("packaging/helm/ductus");
    let packaged =
        helm(&["package", chart.to_str().unwrap(), "--version", "1.2.3", "--app-version", "1.2.3", "-d", out]).unwrap();
    assert!(packaged.status.success(), "{}", String::from_utf8_lossy(&packaged.stderr));
    let (ok, _, err) = script(&repo(), "publish-chart.sh", &["1.2.4", out, "oci://localhost:9/charts"], "");
    assert!(!ok && err.contains("no ") && err.contains("ductus-1.2.4.tgz"), "{err}");
    // A file named for another release than its chart says: refused before any push.
    std::fs::rename(dir.path().join("ductus-1.2.3.tgz"), dir.path().join("ductus-9.9.9.tgz")).unwrap();
    let (ok, _, err) = script(&repo(), "publish-chart.sh", &["9.9.9", out, "oci://localhost:9/charts"], "");
    assert!(!ok && err.contains("is the chart's version '1.2.3', not 9.9.9"), "{err}");
    let (ok, _, err) = script(&repo(), "publish-chart.sh", &["9.9.9"], "");
    assert!(!ok && err.contains("usage: publish-chart.sh"), "{err}");
}

/// The official build's workspace beside a release's checkout (official.sh): moved out of it, the
/// core linked where its Cargo.toml looks, and one release with the core: a tag's must already say
/// the version (crates, lock, core-ref), a dry run's is rewritten to.
#[test]
fn the_official_workspace_is_the_release_s_or_refused() {
    // A ductus-enterprise checkout at `version`, its core's crates in the lock at `core`.
    let workspace = |root: &Path, version: &str, core: &str, core_ref: &str| {
        write(
            root,
            "Cargo.toml",
            &format!(
                "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"{version}\"\nedition = \"2024\"\n\n[workspace.dependencies]\nanyhow = \"1\"\nductus = {{ path = \"../ductus/crates/ductus-cli\" }}\nductus-core = {{ path = \"../ductus-9.9/crates/ductus-core\" }}\n"
            ),
        );
        let package = |name: &str, version: &str, source: bool| {
            let source =
                if source { "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n" } else { "" };
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n{source}dependencies = [\n \"anyhow\",\n]\n"
            )
        };
        let lock = [
            "# This file is automatically @generated by Cargo.\nversion = 4\n".to_string(),
            package("anyhow", "1.0.104", true),
            package("ductus", core, false),
            package("ductus-enterprise", version, false),
            package("ductus-license-tool", version, false),
            // Its own version, never the release's; and a crate of the registry that only sounds like ours.
            package("ductus-service", "1.0.0", false),
            package("ductus-thing", core, true),
        ];
        write(root, "Cargo.lock", &lock.join("\n"));
        write(root, "core-ref", &format!("{core_ref}\n"));
    };
    let run = |kind: &str, version: &str, at: (&str, &str, &str)| {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("checkout");
        workspace(&from, at.0, at.1, at.2);
        let to = dir.path().join("official");
        let (ok, out, err) =
            script(&repo(), "official.sh", &[from.to_str().unwrap(), to.to_str().unwrap(), kind, version], "");
        (dir, ok, out, err)
    };

    // A tag's pair, made so before tagging: moved, linked, nothing rewritten.
    let (dir, ok, out, err) = run("tag", "1.2.0", ("1.2.0", "1.2.0", "v1.2.0"));
    assert!(ok, "{err}");
    let official = dir.path().join("official");
    assert_eq!(out.trim(), format!("ENTERPRISE={}", official.join("ductus-enterprise").display()));
    assert!(!dir.path().join("checkout").exists(), "moved out of the release's checkout");
    // Under each name its Cargo.toml gives, whatever worktree a version is built in.
    for link in ["ductus", "ductus-9.9"] {
        assert_eq!(
            std::fs::canonicalize(official.join(link)).unwrap(),
            std::fs::canonicalize(repo()).unwrap(),
            "{link} is the core"
        );
    }
    assert!(official.join("ductus/crates/ductus-cli/Cargo.toml").exists(), "its path dependency resolves");

    // A tag's that isn't: each thing that's wrong named, and how to make it right.
    let (_dir, ok, _, err) = run("tag", "1.2.0", ("1.2.1", "0.9.0", "1.2.10"));
    assert!(!ok);
    for said in [
        "Cargo.toml's [workspace.package] version is 1.2.1",
        "Cargo.lock's ductus is 0.9.0",
        "Cargo.lock's ductus-enterprise is 1.2.1",
        "Cargo.lock's ductus-license-tool is 1.2.1",
        "core-ref says '1.2.10'",
        "tag that commit v1.2.0 too",
    ] {
        assert!(err.contains(said), "{said}: {err}");
    }
    assert!(!err.contains("ductus-service") && !err.contains("ductus-thing"), "{err}");

    // A dry run's: rewritten to the run's version, the rest of the lock as it was; core-ref is the
    // branch's, not looked at.
    let (dir, ok, _, err) = run("dry-run", "0.0.0-dryrun.7", ("1.2.1", "0.9.0", "1.2.10"));
    assert!(ok, "{err}");
    let ws = dir.path().join("official/ductus-enterprise");
    let toml = std::fs::read_to_string(ws.join("Cargo.toml")).unwrap();
    assert!(toml.contains("[workspace.package]\nversion = \"0.0.0-dryrun.7\""), "{toml}");
    let lock = std::fs::read_to_string(ws.join("Cargo.lock")).unwrap();
    for entry in [
        "name = \"ductus\"\nversion = \"0.0.0-dryrun.7\"",
        "name = \"ductus-enterprise\"\nversion = \"0.0.0-dryrun.7\"",
        "name = \"ductus-license-tool\"\nversion = \"0.0.0-dryrun.7\"",
        "name = \"ductus-service\"\nversion = \"1.0.0\"",
        "name = \"ductus-thing\"\nversion = \"0.9.0\"",
        "name = \"anyhow\"\nversion = \"1.0.104\"",
    ] {
        assert!(lock.contains(entry), "{entry}: {lock}");
    }
    assert_eq!(lock.matches("[[package]]").count(), 6, "{lock}");

    // Not a workspace, or a kind it doesn't know.
    let dir = tempfile::tempdir().unwrap();
    let (ok, _, err) = script(&repo(), "official.sh", &[dir.path().to_str().unwrap(), "x", "tag", "1.2.0"], "");
    assert!(!ok && err.contains("isn't the ductus-enterprise workspace"), "{err}");
    let (_dir, ok, _, err) = run("nightly", "1.2.0", ("1.2.0", "1.2.0", "v1.2.0"));
    assert!(!ok && err.contains("KIND is tag or dry-run"), "{err}");
}
