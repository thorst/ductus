//! `ductus report hang` (1.2.10): what the engine left about its hangs, in one plain file to read
//! and send us. Nothing is sent from here: the person reads the file, then attaches it to an issue.

use anyhow::{Context, Result};
use ductus_runtime::hangs;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Stall reports included, the newest.
const REPORTS: usize = 3;
const ISSUES: &str = "https://github.com/thorst/ductus/issues/new";

pub fn hang(from: Option<PathBuf>, out: Option<PathBuf>, lines: usize) -> Result<()> {
    let dir = from.or_else(hangs::dir).unwrap_or_else(default_dir);
    let now = chrono::Utc::now();
    let out = out.unwrap_or_else(|| PathBuf::from(format!("ductus-hang-report-{}.txt", now.format("%Y%m%dT%H%M%SZ"))));
    let text = make(&dir, lines, now);
    std::fs::write(&out, &text).with_context(|| format!("writing {}", out.display()))?;
    println!("✓ wrote {}", out.display());
    println!("  Read it before you send it: it names interfaces, destinations and hosts, never a message's content.");
    println!("  Then attach it to an issue: {ISSUES}");
    if !dir.exists() {
        println!("  (no hangs folder at {}: pass --from if the service keeps it elsewhere)", dir.display());
    }
    Ok(())
}

/// Where the service keeps the hangs folder on this system.
fn default_dir() -> PathBuf {
    if cfg!(windows) { log_dir().join("hangs") } else { PathBuf::from("/var/lib/ductus/hangs") }
}

/// The Windows service's log folder (`DUCTUS_LOG_DIR`, default `%ProgramData%\Ductus\logs`).
fn log_dir() -> PathBuf {
    std::env::var_os("DUCTUS_LOG_DIR").map(PathBuf::from).unwrap_or_else(|| {
        let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
        PathBuf::from(data).join("Ductus").join("logs")
    })
}

/// The report's text.
fn make(dir: &Path, lines: usize, now: chrono::DateTime<chrono::Utc>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Ductus hang report, made {}", now.to_rfc3339());
    let _ = writeln!(out, "Version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "System: {} {} ({})", std::env::consts::OS, std::env::consts::ARCH, os_name());
    let _ = writeln!(out, "Hangs folder: {}", dir.display());

    section(&mut out, "Hangs the service ended (unix time, how; `capped`: a start the cap refused)");
    match std::fs::read_to_string(dir.join("history")) {
        Ok(h) if !h.trim().is_empty() => {
            for line in h.lines() {
                let when = line
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<i64>().ok())
                    .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                    .map(|t| format!("  ({})", t.to_rfc3339()))
                    .unwrap_or_default();
                let _ = writeln!(out, "{line}{when}");
            }
        }
        _ => out.push_str("none recorded\n"),
    }
    if let Ok(new) = std::fs::read_to_string(dir.join("new"))
        && !new.trim().is_empty()
    {
        let _ = writeln!(out, "not yet taken by a start:\n{}", new.trim_end());
    }

    let reports = hangs::files(dir, "stall-", ".txt");
    section(&mut out, &format!("Stall reports ({} kept, the newest {REPORTS} here)", reports.len()));
    if reports.is_empty() {
        out.push_str("none (the stall detector writes one 10 s into a stall; none means the whole process stopped, or no stall was seen)\n");
    }
    for (path, _) in reports.iter().rev().take(REPORTS) {
        let _ = writeln!(out, "--- {}", path.display());
        out.push_str(&std::fs::read_to_string(path).unwrap_or_else(|e| format!("(couldn't read it: {e})\n")));
    }

    let dumps = hangs::files(dir, "hang-", ".dmp");
    if !dumps.is_empty() {
        section(&mut out, "Dumps of hung processes (not included: send one only if we ask)");
        for (path, _) in &dumps {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let _ = writeln!(out, "{} ({} KB)", path.display(), size / 1024);
        }
    }

    section(&mut out, &format!("The engine's log, the newest {lines} lines"));
    out.push_str(&log(lines));
    out
}

fn section(out: &mut String, title: &str) {
    let _ = write!(out, "\n== {title}\n");
}

fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())))
        .unwrap_or_else(|| "unknown release".into())
}

/// The newest `lines` of the engine's log: the journal on Linux, the log files on Windows.
fn log(lines: usize) -> String {
    if cfg!(windows) {
        let dir = log_dir();
        let mut out = String::new();
        out.push_str(&tail(&dir.join("service.log"), lines));
        // The engine's own newest log file beside it.
        let newest = std::fs::read_dir(&dir).ok().and_then(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_str().is_some_and(|n| n.ends_with(".log") && !n.starts_with("service")))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .max()
        });
        if let Some((_, path)) = newest {
            out.push_str(&tail(&path, lines));
        }
        return out;
    }
    let n = lines.to_string();
    match std::process::Command::new("journalctl")
        .args(["-u", "ductus", "-n", &n, "--no-pager", "-o", "short-iso"])
        .output()
    {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(o) => format!(
            "(journalctl -u ductus gave nothing: {}; run this as root or a member of systemd-journal or adm)\n",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => format!("(journalctl couldn't run: {e})\n"),
    }
}

fn tail(path: &Path, lines: usize) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let all: Vec<&str> = text.lines().collect();
            let mut out = format!("--- {}\n", path.display());
            for line in &all[all.len().saturating_sub(lines)..] {
                out.push_str(line);
                out.push('\n');
            }
            out
        }
        Err(e) => format!("--- {}: {e}\n", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_holds_the_history_the_newest_stall_reports_and_lists_dumps() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("history"), "1766600000 watchdog\ncapped\n").unwrap();
        for n in 0..4 {
            std::fs::write(dir.path().join(format!("stall-{n}.txt")), format!("report {n}\n")).unwrap();
            let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000 + n);
            std::fs::File::options()
                .write(true)
                .open(dir.path().join(format!("stall-{n}.txt")))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        std::fs::write(dir.path().join("hang-1766600000-42.dmp"), vec![0u8; 4096]).unwrap();
        let text = make(dir.path(), 5, chrono::Utc::now());
        assert!(text.contains("1766600000 watchdog  (2025-12-24T18:13:20+00:00)"), "{text}");
        assert!(text.contains("capped"), "{text}");
        assert!(text.contains("Stall reports (4 kept, the newest 3 here)"), "{text}");
        assert!(text.contains("report 3") && text.contains("report 1") && !text.contains("report 0"), "{text}");
        assert!(text.find("report 3").unwrap() < text.find("report 1").unwrap(), "newest first: {text}");
        assert!(text.contains("hang-1766600000-42.dmp (4 KB)"), "{text}");
        assert!(text.contains(&format!("Version: {}", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn an_empty_folder_still_makes_a_report_that_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let text = make(&dir.path().join("missing"), 5, chrono::Utc::now());
        assert!(text.contains("none recorded") && text.contains("Stall reports (0 kept"), "{text}");
    }
}
