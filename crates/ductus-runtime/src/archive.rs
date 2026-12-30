//! The archive as the engine runs it (1.3.1; `ductus_store::archive` writes it): one task per
//! engine, only once an interface archives, walking every interface the database archives (its
//! own and any other engine's: a progress row lock keeps two engines off the same interface, and an
//! interface removed from every project still gets its messages archived, so its partitions can
//! go). Busy at most half the time, a turn per interface; caught up, it waits a minute. Messages
//! passed while pending are fetched every ten minutes: a destination that drains slowly after an
//! outage would otherwise give a tiny segment a step (1.3.10).

use chrono::Utc;
use ductus_store::Store;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A message is archived once it's this old: past the first tries of most deliveries, and far
/// longer than an insert's transaction stays open (a message's `received_at` is its transaction's
/// start, and the walk would miss one whose transaction outlasted this: `ductus_store::archive`).
pub const AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(5);
/// Caught up everywhere: how long until it looks again.
const IDLE: Duration = Duration::from_secs(60);

/// For the demos only (`scripts/demo-archive.sh`): `DUCTUS_TEST_ARCHIVE_AFTER=<seconds>` archives
/// a message that soon instead of `AFTER`, doesn't wait for a short segment to fill, and looks
/// again every second when caught up. Nothing else could show the archive within a demo's
/// minutes; nobody sets it by accident.
fn test_after() -> Option<u64> {
    static AFTER_S: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *AFTER_S.get_or_init(|| {
        let s = std::env::var("DUCTUS_TEST_ARCHIVE_AFTER").ok()?.parse().ok()?;
        tracing::warn!(
            after_s = s,
            "DUCTUS_TEST_ARCHIVE_AFTER is set: messages are archived that soon (a test of the archive)"
        );
        Some(s)
    })
}

/// The engine's archive task (`start` once, `kick` when an interface starts archiving).
pub struct Archiver {
    store: Store,
    started: AtomicBool,
    kick: Arc<Notify>,
    ended: tokio_util::sync::CancellationToken,
}

impl Archiver {
    pub fn new(store: Store, ended: tokio_util::sync::CancellationToken) -> Arc<Self> {
        Arc::new(Self { store, started: AtomicBool::new(false), kick: Arc::new(Notify::new()), ended })
    }

    /// Run the task from now on, if it doesn't run yet; wake it if it does (an interface was
    /// turned on).
    pub fn start(self: &Arc<Self>) {
        if self.started.swap(true, Relaxed) {
            self.kick.notify_one();
            return;
        }
        tracing::info!("archive: archiving interfaces' messages as they finish");
        tokio::spawn(self.ended.clone().run_until_cancelled_owned(run(Arc::downgrade(self))));
    }

    /// Whether the task runs (for a test, and the start: a database with archiving interfaces
    /// starts it even when none of this engine's archives).
    pub fn running(&self) -> bool {
        self.started.load(Relaxed)
    }
}

/// How often messages passed while pending are looked for among the finished, while few finish at a
/// time: each look reads the whole list of them and writes a segment of what it finds.
const LATE_EVERY: Duration = Duration::from_secs(600);
/// How long one interface is archived before the next has its turn: one with weeks of history to
/// archive doesn't hold up the others (their partitions couldn't drop).
const TURN: Duration = Duration::from_secs(10);

async fn run(archiver: std::sync::Weak<Archiver>) {
    // When each interface's late messages were last all read.
    let mut late_read: HashMap<String, Instant> = HashMap::new();
    loop {
        let Some(a) = archiver.upgrade() else { return };
        let interfaces = match a.store.archive_progress().await {
            Ok(all) => all.into_iter().filter(|p| p.enabled).map(|p| (p.interface, p.skipped)).collect::<Vec<_>>(),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "archive: reading its progress failed; trying again in a minute");
                Vec::new()
            }
        };
        let mut more = false;
        for (interface, passed) in &interfaces {
            let every = if test_after().is_some() { Duration::ZERO } else { LATE_EVERY };
            let late = *passed > 0 && late_read.get(interface).is_none_or(|at| at.elapsed() >= every);
            match archive(&a.store, interface, late).await {
                Ok(Turn { caught_up, late_caught_up }) => {
                    more |= !caught_up;
                    if late_caught_up {
                        late_read.insert(interface.clone(), Instant::now());
                    }
                }
                Err(e) => {
                    tracing::warn!(%interface, error = %format!("{e:#}"), "archive: writing failed; trying again in a minute (nothing is dropped from the hot store until it's archived)")
                }
            }
        }
        if more {
            continue; // someone's turn ended before it caught up
        }
        let kick = a.kick.clone();
        drop(a); // don't keep the engine's archiver alive while waiting
        tokio::select! {
            _ = kick.notified() => {}
            _ = tokio::time::sleep(if test_after().is_some() { Duration::from_secs(1) } else { IDLE }) => {}
        }
    }
}

/// How an interface's turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Turn {
    /// Nothing is left to do now (its late messages too, when they were asked for).
    caught_up: bool,
    /// Its late messages were asked for, and all read.
    late_caught_up: bool,
}

/// Archive one interface until it's caught up or its turn is over, busy at most half the time: new
/// messages first, then (`late`) those passed while pending that finished since.
async fn archive(store: &Store, interface: &str, late: bool) -> anyhow::Result<Turn> {
    let (mut archived, mut raw, mut stored) = (0u64, 0u64, 0u64);
    let (after, fill_for) = match test_after() {
        Some(s) => (chrono::TimeDelta::seconds(s as i64), chrono::TimeDelta::zero()),
        None => (AFTER, ductus_store::ARCHIVE_FILL_FOR),
    };
    let turn = Instant::now();
    let (mut walked, mut late_caught_up) = (false, false);
    while !(walked && (late_caught_up || !late)) && turn.elapsed() < TURN {
        let started = Instant::now();
        let step = match walked {
            false => store.archive_step(interface, Utc::now() - after, fill_for).await?,
            true => store.archive_late_step(interface).await?,
        };
        archived += step.archived;
        raw += step.raw_bytes;
        stored += step.stored_bytes;
        match walked {
            false => walked = step.caught_up,
            true => late_caught_up = step.caught_up,
        }
        if !step.caught_up {
            tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
        }
    }
    if archived > 0 {
        tracing::debug!(%interface, archived, raw_bytes = raw, stored_bytes = stored, "archive: messages archived");
    }
    Ok(Turn { caught_up: walked && (late_caught_up || !late), late_caught_up })
}
