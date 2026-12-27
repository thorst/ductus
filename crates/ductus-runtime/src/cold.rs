//! The archive's cold tier as the engine runs it (1.3.6; `ductus_store::cold` keeps its rows, the
//! official build's `ColdTier` makes the stores). One task per engine, only where ductus.yaml names
//! `cold_stores`: it moves this engine's interfaces' segments older than their `archive.cold.after`
//! (each written, read back and compared before its row says so), and deletes the objects the
//! purge queued (any engine's). Busy at most half the time; caught up, it waits ten minutes.
//!
//! Nothing moves while an engine older than 1.3.6 runs on the database (`engines.cold_tier`): its
//! purge would delete a cold segment's row and leave the object behind. Nor while the license
//! refuses it (production needs one that includes `cold`). Neither stops reads.

use chrono::Utc;
use ductus_core::cold::ColdPolicy;
use ductus_store::Store;
use ductus_store::cold::ColdStore;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Caught up: how long until it looks again.
const IDLE: Duration = Duration::from_secs(600);
/// Segments read per step (about 200 KB each as stored).
const STEP: i64 = 20;
/// A delete that failed is tried again this long after.
const RETRY: chrono::TimeDelta = chrono::TimeDelta::hours(1);

/// For the demos only: `DUCTUS_TEST_COLD_AFTER=<seconds>` moves a segment that soon instead of
/// `archive.cold.after`'s days, and looks again every second. Nothing else could show the cold
/// tier within a demo's minutes; nobody sets it by accident.
fn test_after() -> Option<u64> {
    static AFTER_S: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *AFTER_S.get_or_init(|| {
        let s = std::env::var("DUCTUS_TEST_COLD_AFTER").ok()?.parse().ok()?;
        tracing::warn!(after_s = s, "DUCTUS_TEST_COLD_AFTER is set: segments move to the cold tier that soon (a test)");
        Some(s)
    })
}

/// The engine's cold-tier task (`set` each interface's policy, then `start`).
pub struct Mover {
    store: Store,
    environment: String,
    started: AtomicBool,
    kick: Arc<Notify>,
    ended: tokio_util::sync::CancellationToken,
    /// This engine's interfaces with `archive.cold`, by name.
    interfaces: RwLock<Vec<(String, ColdPolicy)>>,
}

impl Mover {
    pub fn new(store: Store, environment: &str, ended: tokio_util::sync::CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            store,
            environment: environment.to_string(),
            started: AtomicBool::new(false),
            kick: Arc::new(Notify::new()),
            ended,
            interfaces: RwLock::new(Vec::new()),
        })
    }

    /// `interface`'s `archive.cold` from now on (`None`: its segments stay where they are).
    pub fn set(&self, interface: &str, cold: Option<ColdPolicy>) {
        let mut all = self.interfaces.write().unwrap_or_else(|e| e.into_inner());
        all.retain(|(name, _)| name != interface);
        if let Some(c) = cold {
            all.push((interface.to_string(), c));
        }
    }

    /// `interface`'s `archive.cold`, when this engine runs it with one.
    pub fn policy(&self, interface: &str) -> Option<ColdPolicy> {
        self.interfaces
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(n, _)| n == interface)
            .map(|(_, c)| c.clone())
    }

    fn interfaces(&self) -> Vec<(String, ColdPolicy)> {
        self.interfaces.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Run the task from now on, where the store has the cold tier's objects (the official build,
    /// with `cold_stores`); wake it if it runs. Without them, an interface's `archive.cold` is said
    /// to need them, once.
    pub fn start(self: &Arc<Self>) {
        if self.store.cold().is_none() {
            let wanting: Vec<String> = self.interfaces().into_iter().map(|(n, _)| n).collect();
            if !wanting.is_empty() && !self.started.swap(true, Relaxed) {
                tracing::warn!(
                    interfaces = %wanting.join(", "),
                    "archive.cold is set, but this build has no cold tier: the segments stay in Postgres (the official \
                     build moves them)"
                );
            }
            return;
        }
        if self.started.swap(true, Relaxed) {
            self.kick.notify_one();
            return;
        }
        tracing::info!("cold tier: moving archive segments past `archive.cold.after`, deleting what the purge queued");
        tokio::spawn(self.ended.clone().run_until_cancelled_owned(run(Arc::downgrade(self))));
    }
}

/// Said once until it changes: a reason segments wait.
#[derive(Default)]
struct Said(Option<String>);

impl Said {
    fn say(&mut self, why: String) {
        if self.0.as_deref() != Some(why.as_str()) {
            tracing::warn!("cold tier: {why}");
            self.0 = Some(why);
        }
    }

    fn clear(&mut self) {
        if self.0.take().is_some() {
            tracing::info!("cold tier: moving segments again");
        }
    }
}

async fn run(mover: std::sync::Weak<Mover>) {
    let mut said = Said::default();
    loop {
        let Some(m) = mover.upgrade() else { return };
        if let Some(cold) = m.store.cold().cloned() {
            pass(&m, cold.as_ref(), &mut said).await;
        }
        let kick = m.kick.clone();
        drop(m); // don't keep the engine's mover alive while waiting
        tokio::select! {
            _ = kick.notified() => {}
            _ = tokio::time::sleep(if test_after().is_some() { Duration::from_secs(1) } else { IDLE }) => {}
        }
    }
}

/// One pass: the purge's deletes, then each interface's moves.
async fn pass(m: &Mover, cold: &dyn ColdStore, said: &mut Said) {
    if let Err(e) = delete_queued(&m.store, cold).await {
        tracing::warn!(error = %format!("{e:#}"), "cold tier: reading its deletes failed; trying again later");
    }
    let interfaces = m.interfaces();
    if interfaces.is_empty() {
        return;
    }
    if let Some(reason) = held(m).await {
        return said.say(reason);
    }
    said.clear();
    for (interface, policy) in &interfaces {
        match move_interface(m, cold, interface, policy).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(%interface, segments = n, store = %policy.store, "cold tier: segments moved"),
            Err(e) => tracing::warn!(
                %interface,
                store = %policy.store,
                error = %format!("{e:#}"),
                "cold tier: moving segments failed (they stay readable in Postgres); trying again in ten minutes"
            ),
        }
    }
}

/// Why segments stay in Postgres now, if they do: an engine older than 1.3.6 on this database
/// (its purge would leave their objects behind), or no licence for the cold tier.
async fn held(m: &Mover) -> Option<String> {
    match m.store.cold_tier_blocked().await {
        Ok(Some(engine)) => {
            return Some(format!(
                "segments stay in Postgres while an engine older than 1.3.6 runs on this database ({engine}): its \
                 purge would leave their objects behind. Upgrade it, and they move"
            ));
        }
        Ok(None) => {}
        Err(e) => return Some(format!("{e:#}")),
    }
    let tier = crate::extensions::get().cold.clone()?;
    match tier.allowed(&m.store, &m.environment).await {
        Ok(()) => None,
        Err(e) => Some(format!("segments stay in Postgres: {e:#}")),
    }
}

/// Move `interface`'s segments past `policy.after` to its store until none is left: each written,
/// read back and compared, then marked. Busy at most half the time. Answers how many moved.
///
/// The gate (`held`) is asked again before every batch after the first, not once a pass: a pass
/// can run for a long time while segments keep aging past `after`, and an older engine that
/// starts meanwhile must stop the moves at once; the next pass says why.
async fn move_interface(m: &Mover, cold: &dyn ColdStore, interface: &str, policy: &ColdPolicy) -> anyhow::Result<u64> {
    use anyhow::Context;
    let store = &m.store;
    let after = match test_after() {
        Some(s) => chrono::TimeDelta::seconds(s as i64),
        None => chrono::TimeDelta::days(policy.after_days() as i64),
    };
    let mut moved = 0;
    let mut first = true;
    loop {
        let started = Instant::now();
        if !std::mem::take(&mut first) && held(m).await.is_some() {
            return Ok(moved);
        }
        let batch = store.cold_candidates(interface, Utc::now() - after, STEP).await?;
        if batch.is_empty() {
            return Ok(moved);
        }
        for c in &batch {
            let key = c.key(interface);
            cold.put(&policy.store, &key, c.data.clone()).await.with_context(|| format!("writing {key}"))?;
            let back = cold.get(&policy.store, &key).await.with_context(|| format!("reading {key} back"))?;
            if back != c.data {
                anyhow::bail!(
                    "{key} read back differs from what was written ({} bytes, {} read): the segment stays in Postgres",
                    c.data.len(),
                    back.len()
                );
            }
            if store.mark_cold(interface, c, &policy.store, &key).await? {
                moved += 1;
            }
        }
        tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
    }
}

/// Delete the objects the purge queued, until none is due: a failure kept with its reason and
/// tried again in an hour. Answers how many went.
pub async fn delete_queued(store: &Store, cold: &dyn ColdStore) -> anyhow::Result<u64> {
    let mut deleted = 0;
    loop {
        let started = Instant::now();
        let due = store.cold_deletes(100, RETRY).await?;
        if due.is_empty() {
            return Ok(deleted);
        }
        for d in &due {
            match cold.delete(&d.cold_store, &d.cold_key).await {
                Ok(()) => {
                    store.cold_deleted(&d.cold_store, &d.cold_key).await?;
                    deleted += 1;
                }
                Err(e) => {
                    let error = format!("{e:#}");
                    tracing::warn!(store = %d.cold_store, key = %d.cold_key, %error, "cold tier: deleting a purged segment's object failed; trying again in an hour (`ductus retention` lists what waits)");
                    store.cold_delete_failed(&d.cold_store, &d.cold_key, &error).await?;
                }
            }
        }
        tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
    }
}
