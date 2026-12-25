//! The archive as the engine runs it (1.3.1; `ductus_store::archive` writes it): one task per
//! engine, only once an interface archives, walking every interface the database archives (its
//! own and any other engine's: a progress row lock keeps two engines off the same interface, and an
//! interface removed from every project still gets its messages archived, so its partitions can
//! go). Busy at most half the time; caught up, it waits a minute.

use chrono::Utc;
use ductus_store::Store;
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

async fn run(archiver: std::sync::Weak<Archiver>) {
    loop {
        let Some(a) = archiver.upgrade() else { return };
        let interfaces = match a.store.archive_progress().await {
            Ok(all) => all.into_iter().filter(|p| p.enabled).map(|p| p.interface).collect::<Vec<_>>(),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "archive: reading its progress failed; trying again in a minute");
                Vec::new()
            }
        };
        for interface in &interfaces {
            if let Err(e) = archive(&a.store, interface).await {
                tracing::warn!(%interface, error = %format!("{e:#}"), "archive: writing failed; trying again in a minute (nothing is dropped from the hot store until it's archived)");
            }
        }
        let kick = a.kick.clone();
        drop(a); // don't keep the engine's archiver alive while waiting
        tokio::select! {
            _ = kick.notified() => {}
            _ = tokio::time::sleep(if test_after().is_some() { Duration::from_secs(1) } else { IDLE }) => {}
        }
    }
}

/// Archive one interface until it's caught up, busy at most half the time.
async fn archive(store: &Store, interface: &str) -> anyhow::Result<()> {
    let (mut archived, mut raw, mut stored) = (0u64, 0u64, 0u64);
    loop {
        let started = Instant::now();
        let (after, fill_for) = match test_after() {
            Some(s) => (chrono::TimeDelta::seconds(s as i64), chrono::TimeDelta::zero()),
            None => (AFTER, ductus_store::ARCHIVE_FILL_FOR),
        };
        let step = store.archive_step(interface, Utc::now() - after, fill_for).await?;
        archived += step.archived;
        raw += step.raw_bytes;
        stored += step.stored_bytes;
        if step.caught_up {
            break;
        }
        tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
    }
    if archived > 0 {
        tracing::debug!(%interface, archived, raw_bytes = raw, stored_bytes = stored, "archive: messages archived");
    }
    Ok(())
}
