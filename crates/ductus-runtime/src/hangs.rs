//! Hangs the service ended (1.2.10): read at the next start, said, alerted, and capped.
//!
//! The watchdog's end is done by whoever watches the engine (systemd, `ductus-service.exe`), not
//! the engine, so they leave a line in the hangs folder (`DUCTUS_HANGS`: `/var/lib/ductus/hangs`
//! from the systemd unit, `%ProgramData%\Ductus\logs\hangs` from the service): systemd's
//! `ExecStopPost` appends `<unix time> watchdog` to `new` when the result was `watchdog`, and the
//! Windows service the same before it starts the engine again (beside it, a dump of the hung
//! process). The stall detector's reports (`stall.rs`) go there too.
//!
//! At its start the engine takes `new` into `history` (`take`). What it took is a hang to report:
//! a warning in the log, the start's audit entry (`previous: hung`), the `hung` alert on
//! `engine:<host>` (open for `ALERT_FOR` after the last one, `alerts.rs`), and
//! `ductus_watchdog_ends_total` (every line `history` holds, so it doesn't reset with the engine).
//!
//! **The cap:** a start that follows the `CAP`th hang within `CAP_WITHIN` doesn't run. It says so
//! and exits `HUNG_EXIT` (4), which the unit doesn't restart (`RestartPreventExitStatus`) and the
//! service treats as its engine's own end: an engine that hangs every time it starts (a share that
//! never comes back, a bug the same input hits again) stays stopped for a person rather than being
//! ended and started forever. `history` gets a `capped` line, so a person's start counts afresh.
//! Not capped by systemd's own `StartLimitBurst`: that counts every start, a person's restarts too.

use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Where the hangs folder is (set by the systemd unit and by the Windows service). Unset (a
/// terminal, `ductus dev`, a container): nothing reads or writes one.
pub const DIR_VAR: &str = "DUCTUS_HANGS";
/// The exit code of a start that the cap refused.
pub const HUNG_EXIT: i32 = 4;
/// This many hangs within `CAP_WITHIN`, and the next start doesn't run.
pub const CAP: usize = 3;
pub const CAP_WITHIN: Duration = Duration::from_secs(600);
/// The `hung` alert stays open this long after the last hang (then recovers).
pub const ALERT_FOR: Duration = Duration::from_secs(3600);
/// Dumps of hung processes kept (Windows; each can be large).
pub const DUMPS_KEPT: usize = 3;

const NEW: &str = "new";
const HISTORY: &str = "history";
const CAPPED: &str = "capped";

/// The hangs folder, when there is one.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os(DIR_VAR).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// What a start found in the hangs folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The hangs ended since the last start, oldest first.
    pub new: Vec<DateTime<Utc>>,
    /// Hangs within `CAP_WITHIN` since the last cap (the new ones included).
    pub recent: usize,
    /// Every hang `history` holds.
    pub total: u64,
    /// The newest stall report, when one was written at most a minute before the last new hang.
    pub report: Option<PathBuf>,
}

impl Found {
    pub fn capped(&self) -> bool {
        !self.new.is_empty() && self.recent >= CAP
    }

    /// The last hang ended since the last start.
    pub fn last(&self) -> Option<DateTime<Utc>> {
        self.new.last().copied()
    }
}

/// The engine's start refused by the cap.
#[derive(Debug)]
pub struct HungTooOften {
    pub recent: usize,
    pub dir: PathBuf,
}

impl std::fmt::Display for HungTooOften {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({} times within {} minutes): it stays stopped until a person starts it. What it was doing is in the \
             stall reports in {}; `ductus report hang` puts them, with the versions and the log, in one file to read \
             and send us (https://github.com/thorst/ductus/issues)",
            crate::events::HUNG_TOO_OFTEN,
            self.recent,
            CAP_WITHIN.as_secs() / 60,
            self.dir.display()
        )
    }
}

impl std::error::Error for HungTooOften {}

static FOUND: OnceLock<Found> = OnceLock::new();

/// What this process's first start found (an engine handed over to in the same process keeps it).
pub fn found() -> Option<&'static Found> {
    FOUND.get()
}

/// At the start, once per process: take what the hangs folder holds, say it, and refuse the start
/// when the cap is reached. Starts the stall detector too.
pub fn start() -> anyhow::Result<()> {
    let dir = dir();
    crate::stall::start(dir.clone());
    let Some(dir) = dir else { return Ok(()) };
    if FOUND.get().is_some() {
        return Ok(());
    }
    let found = match take(&dir, Utc::now()) {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!(error = %e, dir = %dir.display(), "couldn't read the hangs folder: a hang ended before this start isn't reported");
            Found::default()
        }
    };
    let _ = FOUND.set(found.clone());
    if let Some(at) = found.last() {
        let report =
            found.report.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "none was written".into());
        tracing::warn!(hung_at = %at, recent = found.recent, stall_report = %report, "{}", crate::events::PREVIOUS_RUN_HUNG);
    }
    if found.capped() {
        return Err(HungTooOften { recent: found.recent, dir }.into());
    }
    Ok(())
}

/// For the demos only (`scripts/demo-packages.sh`, dev-guide): `DUCTUS_TEST_STALL=<seconds>` makes
/// the engine's scheduler stall that long after it first says it's ready (when the service's
/// watchdog starts watching: `systemd::watch`), for good: every runtime thread is held
/// in a blocking sleep, as a deadlock would hold them. Nothing else can make a real engine stall
/// on demand; nobody sets it by accident.
pub(crate) fn stall_for_a_test() {
    let Some(secs) = std::env::var("DUCTUS_TEST_STALL").ok().and_then(|v| v.parse::<u64>().ok()) else { return };
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    tracing::warn!(
        after_s = secs,
        "DUCTUS_TEST_STALL is set: the engine's scheduler will stall (a test of the watchdog)"
    );
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get()) * 4;
    runtime.spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        for _ in 0..threads {
            tokio::spawn(async { std::thread::sleep(Duration::from_secs(86_400)) });
        }
        std::thread::sleep(Duration::from_secs(86_400));
    });
}

/// Move `new` into `history` and count. `now`: for the cap's window.
pub fn take(dir: &Path, now: DateTime<Utc>) -> std::io::Result<Found> {
    let read = |name: &str| match std::fs::read_to_string(dir.join(name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    };
    let new_text = read(NEW)?;
    let new: Vec<DateTime<Utc>> = new_text.lines().filter_map(hang_time).collect();
    let mut history = read(HISTORY)?;
    if !new.is_empty() {
        for line in new_text.lines().filter(|l| hang_time(l).is_some()) {
            history.push_str(line.trim());
            history.push('\n');
        }
    }
    // Since the last cap only: a person's start after one counts afresh.
    let since_cap = history.rsplit_once(&format!("{CAPPED}\n")).map_or(history.as_str(), |(_, after)| after);
    let window = chrono::Duration::from_std(CAP_WITHIN).unwrap_or_default();
    let recent = since_cap.lines().filter_map(hang_time).filter(|at| now - *at <= window).count();
    let total = history.lines().filter_map(hang_time).count() as u64;
    let mut found = Found { new, recent, total, report: None };
    if found.capped() {
        history.push_str(CAPPED);
        history.push('\n');
    }
    if !found.new.is_empty() {
        std::fs::write(dir.join(HISTORY), &history)?;
        std::fs::remove_file(dir.join(NEW))?;
        found.report = newest_report(dir, found.last().unwrap_or(now));
    }
    Ok(found)
}

/// `1766600000 watchdog` → its time.
fn hang_time(line: &str) -> Option<DateTime<Utc>> {
    let secs = line.split_whitespace().next()?.parse::<i64>().ok()?;
    DateTime::from_timestamp(secs, 0)
}

/// The newest `stall-*.txt` written at most a minute before `hung` (the detector writes 10 s into
/// the stall; the watchdog ends it 20 s later, and the files' times are the writer's).
fn newest_report(dir: &Path, hung: DateTime<Utc>) -> Option<PathBuf> {
    let (path, at) = files(dir, "stall-", ".txt").into_iter().last()?;
    let at: DateTime<Utc> = at.into();
    let gap = hung - at;
    (gap >= chrono::Duration::seconds(-5) && gap <= chrono::Duration::seconds(60)).then_some(path)
}

/// The folder's files named `prefix…suffix`, oldest first (by when they were written).
pub fn files(dir: &Path, prefix: &str, suffix: &str) -> Vec<(PathBuf, std::time::SystemTime)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix)))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect();
    files.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    files
}

/// Remove all but the newest `keep` of the folder's `prefix…suffix` files.
pub fn trim(dir: &Path, prefix: &str, suffix: &str, keep: usize) {
    let files = files(dir, prefix, suffix);
    for (path, _) in files.iter().take(files.len().saturating_sub(keep)) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_766_600_000 + secs, 0).unwrap()
    }

    fn hang(dir: &Path, secs: i64) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(NEW)).unwrap();
        writeln!(f, "{} watchdog", at(secs).timestamp()).unwrap();
    }

    #[test]
    fn nothing_found_in_an_empty_or_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(take(dir.path(), at(0)).unwrap(), Found::default());
        assert_eq!(take(&dir.path().join("missing"), at(0)).unwrap(), Found::default());
    }

    #[test]
    fn a_hang_is_taken_once_and_counted_ever_after() {
        let dir = tempfile::tempdir().unwrap();
        hang(dir.path(), 0);
        let found = take(dir.path(), at(5)).unwrap();
        assert_eq!((found.new, found.recent, found.total), (vec![at(0)], 1, 1));
        assert!(!dir.path().join(NEW).exists());
        let again = take(dir.path(), at(10)).unwrap();
        assert_eq!((again.new.len(), again.total), (0, 1), "taken once; the total stays");
    }

    #[test]
    fn the_third_hang_within_ten_minutes_caps_and_a_person_s_start_counts_afresh() {
        let dir = tempfile::tempdir().unwrap();
        hang(dir.path(), 0);
        assert!(!take(dir.path(), at(40)).unwrap().capped());
        hang(dir.path(), 80);
        assert!(!take(dir.path(), at(120)).unwrap().capped());
        hang(dir.path(), 160);
        let third = take(dir.path(), at(200)).unwrap();
        assert!(third.capped(), "{third:?}");
        // A person starts it: nothing new, so it runs.
        assert!(!take(dir.path(), at(300)).unwrap().capped());
        // It hangs once more soon after: one since the cap, not four.
        hang(dir.path(), 400);
        let after = take(dir.path(), at(440)).unwrap();
        assert_eq!((after.recent, after.capped(), after.total), (1, false, 4));
    }

    #[test]
    fn hangs_further_apart_than_the_window_never_cap() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..5 {
            hang(dir.path(), n * 700);
            assert!(!take(dir.path(), at(n * 700 + 30)).unwrap().capped());
        }
    }

    #[test]
    fn the_stall_report_written_just_before_the_hang_is_found() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("stall-1.txt"), "report").unwrap();
        // The hang was ended 20 s after the report was written.
        let written: DateTime<Utc> =
            std::fs::metadata(dir.path().join("stall-1.txt")).unwrap().modified().unwrap().into();
        let mut f = std::fs::File::create(dir.path().join(NEW)).unwrap();
        std::io::Write::write_all(&mut f, format!("{} watchdog\n", written.timestamp() + 20).as_bytes()).unwrap();
        let found = take(dir.path(), written + chrono::Duration::seconds(30)).unwrap();
        assert_eq!(found.report, Some(dir.path().join("stall-1.txt")));
        // One from long before isn't this hang's.
        hang(dir.path(), 0);
        assert_eq!(take(dir.path(), at(30)).unwrap().report, None);
    }

    #[test]
    fn trimming_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..5 {
            std::fs::write(dir.path().join(format!("stall-{n}.txt")), "").unwrap();
            let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 + n);
            std::fs::File::options()
                .write(true)
                .open(dir.path().join(format!("stall-{n}.txt")))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        std::fs::write(dir.path().join("history"), "").unwrap();
        trim(dir.path(), "stall-", ".txt", 2);
        let left: Vec<String> = files(dir.path(), "stall-", ".txt")
            .into_iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["stall-3.txt", "stall-4.txt"]);
        assert!(dir.path().join("history").exists());
    }
}
