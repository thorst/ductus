//! The stall detector (1.2.10): says what the engine was doing when its scheduler stopped running.
//!
//! The watchdog (`systemd::watch`) ends a hung engine after 30 s silent, but by then nothing can
//! ask it why. This watches from outside the scheduler: a task on the engine's runtime marks the
//! time every second (`BEAT`), and a plain thread of its own checks the mark. A mark older than
//! `STALLED` (10 s) means nothing on the runtime has run for that long, whatever the reason (a
//! deadlock, a thread blocked in the kernel on a share that stopped answering, work that never
//! yields). The thread then writes what each destination's worker had in hand (`Doing`: which
//! interface and destination, which message, which step, for how long), the database pool's
//! connections and, on Linux, each thread's state and where in the kernel it waits. That goes to
//! the log (an error line), and when the engine runs as a service, to a file in the hangs folder
//! (`hangs::dir`) that the next start and `ductus report hang` read: the reason a hang can be
//! found and fixed rather than only restarted.
//!
//! A stall that ends (the runtime ran again before the watchdog acted) is said too, with how
//! long it lasted, and counted (`ductus_stalls_total`): a scheduler held up for 12 s is a bug
//! worth knowing about even when nothing was ended.
//!
//! Its cost is one timer a second on the runtime and one thread that wakes once a second: no
//! database work, no allocation while nothing is wrong. The marks in `Doing` are atomics a worker
//! sets as it goes (a store each, no lock, no allocation).
//!
//! Not a stall: the whole process paused (a laptop asleep, `kill -STOP`, a VM paused). The thread
//! is paused too, and when it wakes it finds its own sleep overran: it starts counting again
//! rather than blame the scheduler. A process stopped for good is the watchdog's to end.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// How long the runtime may go without running the mark's task before it counts as stalled.
pub const STALLED: Duration = Duration::from_secs(10);
/// How often the mark is made and checked.
const EVERY: Duration = Duration::from_secs(1);
/// The checking thread's own sleep overran by this much: the process was paused, not stalled.
const PAUSED: Duration = Duration::from_secs(5);
/// Stall reports kept in the hangs folder (older ones are removed as new ones are written).
pub const REPORTS_KEPT: usize = 10;

/// When the runtime last ran the mark's task, in ms since `epoch()`.
static BEAT: AtomicI64 = AtomicI64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Stalls that ended since this process started (`ductus_stalls_total`).
static STALLS: AtomicU64 = AtomicU64::new(0);
static WORKERS: Mutex<Vec<Weak<Doing>>> = Mutex::new(Vec::new());
/// The newest engine's pool: replaced at each start, so an engine that stopped (an in-process
/// handover, the bench's second engine) doesn't keep its pool, its connections and its task.
static POOL: Mutex<Option<PoolSize>> = Mutex::new(None);
type PoolSize = Box<dyn Fn() -> (u32, usize) + Send + Sync>;

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn now_ms() -> i64 {
    epoch().elapsed().as_millis() as i64
}

/// Stalls that ended since this process started.
pub fn stalls() -> u64 {
    STALLS.load(Relaxed)
}

/// What one destination's worker is doing: set as it goes, read by the detector.
#[derive(Debug)]
pub struct Doing {
    /// `interface → destination`.
    name: String,
    step: AtomicU8,
    message: AtomicI64,
    /// When the step began, in ms since `epoch()`.
    since: AtomicI64,
}

/// A worker's step, as a stall report says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Step {
    /// Waiting for a message (nothing in hand).
    Idle = 0,
    /// A message in hand, between the steps below.
    Handling = 1,
    /// Running the interface's code (the destination's function).
    Code = 2,
    /// Sending to the receiver (or its fallback).
    Sending = 3,
    /// Waiting for the database (a read or a write on the engine's runtime).
    Database = 4,
}

impl Step {
    fn from(n: u8) -> Self {
        match n {
            1 => Step::Handling,
            2 => Step::Code,
            3 => Step::Sending,
            4 => Step::Database,
            _ => Step::Idle,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Step::Idle => "waiting for a message",
            Step::Handling => "handling",
            Step::Code => "running the interface's code on",
            Step::Sending => "sending",
            Step::Database => "waiting for the database with",
        }
    }
}

impl Doing {
    /// A worker's marks, watched while it lives.
    pub fn new(interface: &str, destination: &str) -> Arc<Self> {
        let doing = Arc::new(Self {
            name: format!("{interface} → {destination}"),
            step: AtomicU8::new(Step::Idle as u8),
            message: AtomicI64::new(0),
            since: AtomicI64::new(now_ms()),
        });
        let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|w| w.strong_count() > 0);
        workers.push(Arc::downgrade(&doing));
        doing
    }

    /// Begin a step on `message` (Idle: none).
    pub fn at(&self, step: Step, message: i64) {
        self.message.store(message, Relaxed);
        self.since.store(now_ms(), Relaxed);
        self.step.store(step as u8, Relaxed);
    }

    /// Begin a step on the message already in hand; the step it replaced, to go back to.
    pub fn step(&self, step: Step) -> Step {
        let before = Step::from(self.step.swap(step as u8, Relaxed));
        self.since.store(now_ms(), Relaxed);
        before
    }
}

/// Let the detector say how the engine's database pool stands: `(open, idle)`. Each engine's start
/// calls it; the one before is let go.
pub fn watch_pool(pool: impl Fn() -> (u32, usize) + Send + Sync + 'static) {
    *POOL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(pool));
}

/// Start watching (once per process; later calls do nothing). `dir`: where a stall's report is
/// kept as well as logged (the hangs folder, when the engine runs as a service).
pub fn start(dir: Option<PathBuf>) {
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    BEAT.store(now_ms(), Relaxed);
    runtime.spawn(async {
        let mut ticks = tokio::time::interval(EVERY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            BEAT.store(now_ms(), Relaxed);
        }
    });
    let spawned = std::thread::Builder::new().name("ductus-stall-watch".into()).spawn(move || watch(dir.as_deref()));
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "the stall detector couldn't start: a hang will be ended without a report of what it was doing");
    }
}

fn watch(dir: Option<&Path>) {
    let mut checked = Instant::now();
    // When the current stall began (the last mark), once it's been reported.
    let mut stalled: Option<i64> = None;
    loop {
        std::thread::sleep(EVERY);
        let overran = checked.elapsed().saturating_sub(EVERY) > PAUSED;
        checked = Instant::now();
        let (now, beat) = (now_ms(), BEAT.load(Relaxed));
        if overran {
            // The whole process was paused: the runtime hasn't had a chance to mark.
            BEAT.fetch_max(now, Relaxed);
            continue;
        }
        let age = Duration::from_millis((now - beat).max(0) as u64);
        match stalled {
            None if age >= STALLED => {
                stalled = Some(beat);
                let report = report(age);
                tracing::error!(stalled_s = age.as_secs(), "{}\n{report}", crate::events::STALLED);
                if let Some(dir) = dir {
                    keep(dir, &report);
                }
            }
            Some(since) if beat > since => {
                let lasted = Duration::from_millis((beat - since).max(0) as u64);
                STALLS.fetch_add(1, Relaxed);
                stalled = None;
                tracing::warn!(stalled_s = lasted.as_secs(), "{}", crate::events::STALL_ENDED);
            }
            _ => {}
        }
    }
}

/// What the engine was doing, as plain lines (no message's content: ids, names and steps only).
pub fn report(age: Duration) -> String {
    let mut out = String::new();
    let now = now_ms();
    let _ = writeln!(
        out,
        "The engine's scheduler hasn't run anything for {} s (version {}, pid {}).",
        age.as_secs(),
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    let workers: Vec<Arc<Doing>> = {
        let workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        workers.iter().filter_map(Weak::upgrade).collect()
    };
    let mut busy: Vec<(i64, String)> = workers
        .iter()
        .filter_map(|d| {
            let step = Step::from(d.step.load(Relaxed));
            let for_ms = (now - d.since.load(Relaxed)).max(0);
            (step != Step::Idle).then(|| {
                let message = d.message.load(Relaxed);
                (for_ms, format!("- {}: {} message {message} for {} s", d.name, step.words(), for_ms / 1000))
            })
        })
        .collect();
    busy.sort_by_key(|b| std::cmp::Reverse(b.0));
    let idle = workers.len() - busy.len();
    let _ = writeln!(out, "Destinations' workers: {} with a message in hand, {idle} waiting for one.", busy.len());
    for (_, line) in &busy {
        let _ = writeln!(out, "{line}");
    }
    if let Some(pool) = POOL.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let (open, idle) = pool();
        let _ = writeln!(
            out,
            "Database pool: {open} connections open, {} in use.",
            open as usize - idle.min(open as usize)
        );
    }
    out.push_str(&threads());
    out
}

/// Each thread's name, state and (Linux) the kernel function it waits in: `D` (uninterruptible)
/// with `nfs_*`, say, is a share that stopped answering; all `S` in `futex_*` is a deadlock.
#[cfg(target_os = "linux")]
fn threads() -> String {
    let mut out = String::from("Threads (state, where in the kernel it waits):\n");
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return String::new() };
    let mut lines: Vec<String> = tasks
        .flatten()
        .map(|t| {
            let read = |f: &str| std::fs::read_to_string(t.path().join(f)).unwrap_or_default();
            let name = read("comm").trim().to_string();
            // `pid (comm) S ...`: the state is the first field after the name's closing parenthesis.
            let stat = read("stat");
            let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()).unwrap_or("?");
            let wchan = read("wchan");
            let wchan = if wchan.is_empty() || wchan == "0" { "-".to_string() } else { wchan };
            format!("- {} {name}: {state} {wchan}", t.file_name().to_string_lossy())
        })
        .collect();
    lines.sort();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn threads() -> String {
    // The service writes a dump of the process when it ends a hung engine (`hangs` folder).
    String::new()
}

/// Write the report to the hangs folder, keeping the newest `REPORTS_KEPT`.
fn keep(dir: &Path, report: &str) {
    let at = chrono::Utc::now();
    let path = dir.join(format!("stall-{}.txt", at.format("%Y%m%dT%H%M%SZ")));
    let written =
        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, format!("{}\n{report}", at.to_rfc3339())));
    if let Err(e) = written {
        tracing::warn!(error = %e, path = %path.display(), "couldn't keep the stall report (it's in the log above)");
        return;
    }
    crate::hangs::trim(dir, "stall-", ".txt", REPORTS_KEPT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_each_worker_s_step_longest_first_and_counts_the_idle() {
        let a = Doing::new("adt-in", "lab");
        let b = Doing::new("adt-in", "billing");
        let _idle = Doing::new("orders", "pharmacy");
        a.at(Step::Handling, 41);
        assert_eq!(a.step(Step::Sending), Step::Handling);
        b.at(Step::Database, 42);
        b.since.store(now_ms() - 12_000, Relaxed);
        let report = report(Duration::from_secs(11));
        assert!(report.starts_with("The engine's scheduler hasn't run anything for 11 s"), "{report}");
        let lab = report.find("- adt-in → lab: sending message 41 for 0 s").expect("lab");
        let billing =
            report.find("- adt-in → billing: waiting for the database with message 42 for 12 s").expect("billing");
        assert!(billing < lab, "longest first: {report}");
        // Other tests' workers may be alive too: at least these.
        let line = report.lines().find(|l| l.starts_with("Destinations' workers:")).unwrap();
        assert!(!line.contains(" 0 waiting"), "{line}");
    }

    #[test]
    fn a_dropped_worker_is_no_longer_reported() {
        let gone = Doing::new("gone-iface", "gone-dest");
        gone.at(Step::Code, 7);
        drop(gone);
        assert!(!report(Duration::ZERO).contains("gone-iface"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn threads_are_listed_with_their_state() {
        let t = threads();
        assert!(t.lines().count() > 1, "{t}");
        assert!(t.lines().skip(1).all(|l| l.starts_with("- ")), "{t}");
    }
}
