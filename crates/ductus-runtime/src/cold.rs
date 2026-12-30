//! The archive's cold tier as the engine runs it (1.3.6; `ductus_store::cold` keeps its rows, the
//! official build's `ColdTier` makes the stores). One task per engine, only where ductus.yaml names
//! `cold_stores`: it moves this engine's interfaces' segments older than their `archive.cold.after`
//! (each written, read back and compared before its row says so), and deletes the objects the
//! purge queued (any engine's). Busy at most half the time; caught up, it waits ten minutes.
//!
//! Nothing moves while an engine older than 1.3.6 runs on the database (`engines.cold_tier`): its
//! purge would delete a cold segment's row and leave the object behind. Nor while the license
//! refuses it (production needs one that includes `cold`). Neither stops reads.
//!
//! With `archive.cold.lock` (WORM, 1.3.8), an object is locked in its store once its bytes were
//! read back and compared, and its lock is read back too, before its row says so: a store can
//! accept a lock and ignore it. What already moved is locked once, when the lock is new to this
//! engine. Nothing is locked while an engine older than 1.3.8 runs on the database.

use chrono::Utc;
use ductus_core::cold::ColdPolicy;
use ductus_store::cold::{ColdObject, ColdState, ColdStore, lock_until};
use ductus_store::{LifecycleKind, Store};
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

/// For the demos only: `DUCTUS_TEST_COLD_LOCK=<seconds>` locks an object until that long from now
/// instead of `archive.cold.lock` after its newest message: a lock that ends within a demo.
fn test_lock() -> Option<i64> {
    static LOCK_S: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    *LOCK_S.get_or_init(|| {
        let s = std::env::var("DUCTUS_TEST_COLD_LOCK").ok()?.parse().ok()?;
        tracing::warn!(lock_s = s, "DUCTUS_TEST_COLD_LOCK is set: objects are locked that long only (a test)");
        Some(s)
    })
}

/// `policy.lock` as a length.
fn lock_for(policy: &ColdPolicy) -> Option<chrono::TimeDelta> {
    policy.lock_days().map(|d| chrono::TimeDelta::days(d as i64))
}

/// Until when to lock what was received up to `received_to`; `None`: no lock, or it'd be over.
fn wanted(policy: &ColdPolicy, received_to: chrono::DateTime<Utc>) -> Option<chrono::DateTime<Utc>> {
    let lock = lock_for(policy)?;
    let until = match test_lock() {
        Some(s) => lock_until(Utc::now(), chrono::TimeDelta::seconds(s)),
        None => lock_until(received_to, lock),
    };
    (until > Utc::now()).then_some(until)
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

/// What the task remembers between passes.
#[derive(Default)]
struct Memory {
    said: Said,
    /// Why nothing is locked, said once.
    said_lock: Said,
    /// Interfaces whose moved segments were all locked as their policy (its store and lock) asks.
    locked: std::collections::HashMap<String, ColdPolicy>,
}

async fn run(mover: std::sync::Weak<Mover>) {
    let mut memory = Memory::default();
    loop {
        let Some(m) = mover.upgrade() else { return };
        if let Some(cold) = m.store.cold().cloned() {
            pass(&m, cold.as_ref(), &mut memory).await;
            let kinds = [LifecycleKind::Move, LifecycleKind::Lock, LifecycleKind::Objects];
            if let Err(e) = m.store.log_lifecycle(&kinds).await {
                tracing::error!(error = %format!("{e:#}"), "could not write the audit log (the cold tier's moves); they stay counted, trying again at the next pass");
            }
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
async fn pass(m: &Mover, cold: &dyn ColdStore, memory: &mut Memory) {
    if let Err(e) = delete_queued(&m.store, cold).await {
        tracing::warn!(error = %format!("{e:#}"), "cold tier: reading its deletes failed; trying again later");
    }
    let interfaces = m.interfaces();
    if interfaces.is_empty() {
        return;
    }
    if let Some(reason) = held(m).await {
        return memory.said.say(reason);
    }
    memory.said.clear();
    let lock_held = match interfaces.iter().any(|(_, p)| p.lock.is_some()) {
        true => lock_held(m).await,
        false => None,
    };
    match &lock_held {
        Some(reason) => memory.said_lock.say(reason.clone()),
        None => memory.said_lock.clear(),
    }
    for (interface, policy) in &interfaces {
        if policy.lock.is_some() {
            if lock_held.is_some() {
                continue; // moved unlocked, they'd miss what the interface asks for
            }
            if memory.locked.get(interface) != Some(policy) {
                match lock_moved(m, cold, interface, policy).await {
                    Ok(Some(n)) => {
                        if n > 0 {
                            tracing::info!(%interface, segments = n, store = %policy.store, "cold tier: segments moved before are locked too");
                        }
                        memory.locked.insert(interface.clone(), policy.clone());
                    }
                    Ok(None) => continue, // stopped by an older engine: the next pass says it
                    Err(e) => tracing::warn!(
                        %interface,
                        store = %policy.store,
                        error = %format!("{e:#}"),
                        "cold tier: locking segments moved before failed; trying again in ten minutes"
                    ),
                }
            }
        }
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

/// Why nothing is locked now, if so: an engine older than 1.3.8 on this database.
async fn lock_held(m: &Mover) -> Option<String> {
    match m.store.cold_lock_blocked().await {
        Ok(None) => None,
        Ok(Some(engine)) => Some(format!(
            "segments to be locked (`archive.cold.lock`) stay in Postgres while an engine older than 1.3.8 runs on \
             this database ({engine}): its purge doesn't know to leave them. Upgrade it, and they move"
        )),
        Err(e) => Some(format!("{e:#}")),
    }
}

/// Have the store keep `key`'s `version` until `until`, unless it does already, and read that back:
/// the date it's held until (later than asked where the bucket's own default is longer).
async fn lock(
    cold: &dyn ColdStore,
    store: &str,
    key: &str,
    state: ColdState,
    until: chrono::DateTime<Utc>,
) -> anyhow::Result<(String, chrono::DateTime<Utc>)> {
    use anyhow::Context;
    let holds = |s: &ColdState| s.locked_until.filter(|at| *at >= until);
    let Some(version) = state.version.clone() else {
        anyhow::bail!(
            "store `{store}` keeps no versions, so it can't lock {key}: turn on Object Lock for the S3 bucket, or \
             version-level immutability for the Azure container (`archive.cold.lock` needs one of them)"
        );
    };
    if let Some(at) = holds(&state) {
        return Ok((version, at));
    }
    cold.lock(store, key, &version, until).await.with_context(|| format!("locking {key}"))?;
    let after = cold.state(store, key, Some(&version)).await.with_context(|| format!("reading {key}'s lock back"))?;
    match after.as_ref().and_then(holds) {
        Some(at) => Ok((version, at)),
        None => anyhow::bail!(
            "store `{store}` accepted the lock on {key} until {until} but doesn't hold it (it says {}): it can't be \
             trusted to lock, so nothing is counted as locked",
            match after.and_then(|s| s.locked_until) {
                Some(at) => format!("until {at}"),
                None => "not locked".into(),
            }
        ),
    }
}

/// Lock `interface`'s segments that moved before its lock was asked for (or made longer), busy at
/// most half the time. Answers how many; `None`: an older engine started, so it stopped.
async fn lock_moved(
    m: &Mover,
    cold: &dyn ColdStore,
    interface: &str,
    policy: &ColdPolicy,
) -> anyhow::Result<Option<u64>> {
    use anyhow::Context;
    let Some(length) = lock_for(policy) else { return Ok(Some(0)) };
    let (mut done, mut after) = (0, 0);
    loop {
        let started = Instant::now();
        if held(m).await.is_some() || lock_held(m).await.is_some() {
            return Ok(None);
        }
        let batch = m.store.cold_to_lock(interface, &policy.store, length, after, STEP).await?;
        let Some(last) = batch.last() else { return Ok(Some(done)) };
        after = last.id;
        for c in &batch {
            let Some(until) = wanted(policy, c.received_to) else { continue };
            let state = cold.state(&policy.store, &c.cold_key, c.cold_version.as_deref()).await;
            let state = state.with_context(|| format!("looking at {}", c.cold_key))?;
            let state = state.with_context(|| format!("{} isn't in store `{}`", c.cold_key, policy.store))?;
            let (version, at) = lock(cold, &policy.store, &c.cold_key, state, until).await?;
            m.store.mark_locked(c, Some(&version), at).await?;
            done += 1;
        }
        tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
    }
}

/// Write segment `c` to its store, read it back and compare, and lock it when its interface asks:
/// its version and until when it's held.
///
/// An object already there with these bytes is used (a move cut off before its row said so): where
/// objects are locked, writing it again would leave a locked copy that nobody can delete and
/// nothing knows of.
async fn write(
    cold: &dyn ColdStore,
    policy: &ColdPolicy,
    key: &str,
    c: &ductus_store::cold::ColdCandidate,
) -> anyhow::Result<(Option<String>, Option<chrono::DateTime<Utc>>)> {
    use anyhow::Context;
    let store = policy.store.as_str();
    let until = wanted(policy, c.received_to);
    if let Some(until) = until
        && let Some(there) = cold.state(store, key, None).await.with_context(|| format!("looking for {key}"))?
        && cold.get(store, key, there.version.as_deref()).await.with_context(|| format!("reading {key}"))? == c.data
    {
        let (version, at) = lock(cold, store, key, there, until).await?;
        return Ok((Some(version), Some(at)));
    }
    let version = cold.put(store, key, c.data.clone()).await.with_context(|| format!("writing {key}"))?;
    let back = cold.get(store, key, version.as_deref()).await.with_context(|| format!("reading {key} back"))?;
    if back != c.data {
        anyhow::bail!(
            "{key} read back differs from what was written ({} bytes, {} read): the segment stays in Postgres",
            c.data.len(),
            back.len()
        );
    }
    let Some(until) = until else { return Ok((version, None)) };
    // A bucket's own default may hold it already, longer than asked: that can't be shortened.
    let state = cold.state(store, key, version.as_deref()).await.with_context(|| format!("looking at {key}"))?;
    let state = state.with_context(|| format!("{key} is gone right after it was written"))?;
    let (version, at) = lock(cold, store, key, state, until).await?;
    Ok((Some(version), Some(at)))
}

/// Move `interface`'s segments past `policy.after` to its store until none is left: each written,
/// read back and compared (and locked, when it asks), then marked. Busy at most half the time. Answers how many moved.
///
/// The gate (`held`) is asked again before every batch after the first, not once a pass: a pass
/// can run for a long time while segments keep aging past `after`, and an older engine that
/// starts meanwhile must stop the moves at once; the next pass says why.
async fn move_interface(m: &Mover, cold: &dyn ColdStore, interface: &str, policy: &ColdPolicy) -> anyhow::Result<u64> {
    let store = &m.store;
    let after = match test_after() {
        Some(s) => chrono::TimeDelta::seconds(s as i64),
        None => chrono::TimeDelta::days(policy.after_days() as i64),
    };
    let mut moved = 0;
    let mut first = true;
    loop {
        let started = Instant::now();
        if !std::mem::take(&mut first)
            && (held(m).await.is_some() || (policy.lock.is_some() && lock_held(m).await.is_some()))
        {
            return Ok(moved);
        }
        let batch = store.cold_candidates(interface, Utc::now() - after, STEP).await?;
        if batch.is_empty() {
            return Ok(moved);
        }
        for c in &batch {
            let key = c.key(interface);
            let (version, lock_until) = write(cold, policy, &key, c).await?;
            let at = ColdObject { store: &policy.store, key: &key, version: version.as_deref(), lock_until };
            if store.mark_cold(interface, c, at).await? {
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
            match cold.delete(&d.cold_store, &d.cold_key, d.cold_version.as_deref()).await {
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeDelta};
    use ductus_store::cold::{ColdCandidate, ColdFuture};
    use std::sync::Mutex;

    /// `(version, bytes, locked until)`.
    type Version = (String, Vec<u8>, Option<DateTime<Utc>>);

    /// A bucket that keeps versions, the last one current.
    #[derive(Default)]
    struct Bucket {
        versions: Mutex<Vec<Version>>,
        /// Keeps no versions (a plain bucket, a folder).
        plain: bool,
        /// Accepts a lock and ignores it, as Azurite does.
        ignores: bool,
        /// Its own default: every object is held until then.
        default: Option<DateTime<Utc>>,
    }

    impl ColdStore for Bucket {
        fn put<'a>(&'a self, _: &'a str, _: &'a str, bytes: Vec<u8>) -> ColdFuture<'a, Option<String>> {
            let mut all = self.versions.lock().unwrap();
            let version = format!("v{}", all.len() + 1);
            all.push((version.clone(), bytes, self.default));
            Box::pin(async move { Ok((!self.plain).then_some(version)) })
        }
        fn get<'a>(&'a self, _: &'a str, _: &'a str, version: Option<&'a str>) -> ColdFuture<'a, Vec<u8>> {
            let all = self.versions.lock().unwrap();
            let found = all.iter().rev().find(|v| version.is_none_or(|w| w == v.0)).map(|v| v.1.clone());
            Box::pin(async move { found.ok_or_else(|| anyhow::anyhow!("no such object")) })
        }
        fn delete<'a>(&'a self, _: &'a str, _: &'a str, _: Option<&'a str>) -> ColdFuture<'a, ()> {
            Box::pin(async { Ok(()) })
        }
        fn state<'a>(&'a self, _: &'a str, _: &'a str, version: Option<&'a str>) -> ColdFuture<'a, Option<ColdState>> {
            let all = self.versions.lock().unwrap();
            let found = all.iter().rev().find(|v| version.is_none_or(|w| w == v.0));
            let state = found.map(|v| ColdState { version: (!self.plain).then(|| v.0.clone()), locked_until: v.2 });
            Box::pin(async move { Ok(state) })
        }
        fn lock<'a>(&'a self, _: &'a str, _: &'a str, version: &'a str, until: DateTime<Utc>) -> ColdFuture<'a, ()> {
            if !self.ignores {
                let mut all = self.versions.lock().unwrap();
                let held = &mut all.iter_mut().find(|v| v.0 == version).unwrap().2;
                if held.is_some_and(|at| at > until) {
                    return Box::pin(async { anyhow::bail!("403 Forbidden: AccessDenied") }); // shortening
                }
                *held = Some(until);
            }
            Box::pin(async { Ok(()) })
        }
    }

    fn candidate() -> ColdCandidate {
        let at = Utc::now() - TimeDelta::days(100);
        ColdCandidate { id: 1, received_from: at, received_to: at, data: b"segment".to_vec() }
    }

    fn policy(lock: Option<&str>) -> ColdPolicy {
        let keep = |t: &str| ductus_core::archive::KeepFor::parse(t).unwrap();
        ColdPolicy { after: keep("90d"), store: "s".into(), lock: lock.map(keep) }
    }

    #[tokio::test]
    async fn a_segment_is_locked_once_and_a_cut_off_move_uses_the_object_that_is_there() {
        let bucket = Bucket::default();
        let (version, until) = write(&bucket, &policy(Some("1y")), "k", &candidate()).await.unwrap();
        let left = until.unwrap() - Utc::now();
        assert!(version.as_deref() == Some("v1") && (left - TimeDelta::days(266)).abs() < TimeDelta::minutes(1));
        // Cut off before its row said so: moved again, it's the same object, not a second locked one.
        let again = write(&bucket, &policy(Some("1y")), "k", &candidate()).await.unwrap();
        assert_eq!(again.0.as_deref(), Some("v1"));
        assert_eq!(bucket.versions.lock().unwrap().len(), 1);
        // Other bytes under its key (not ours): written beside them, as a version of its own.
        let other = ColdCandidate { data: b"other".to_vec(), ..candidate() };
        assert_eq!(write(&bucket, &policy(Some("1y")), "k", &other).await.unwrap().0.as_deref(), Some("v2"));
        // No lock asked, or one that would be over: only written.
        for lock in [None, Some("95d")] {
            let bucket = Bucket::default();
            assert_eq!(write(&bucket, &policy(lock), "k", &candidate()).await.unwrap(), (Some("v1".into()), None));
        }
    }

    #[tokio::test]
    async fn a_store_that_only_says_it_locked_is_refused() {
        let ignores = Bucket { ignores: true, ..Default::default() };
        let e = write(&ignores, &policy(Some("1y")), "k", &candidate()).await.unwrap_err().to_string();
        assert!(e.contains("accepted the lock on k") && e.contains("it says not locked"), "{e}");
        let plain = Bucket { plain: true, ..Default::default() };
        let e = write(&plain, &policy(Some("1y")), "k", &candidate()).await.unwrap_err().to_string();
        assert!(e.contains("keeps no versions, so it can't lock k") && e.contains("Object Lock"), "{e}");
    }

    /// A bucket whose own default holds objects longer than asked: that date is the one kept.
    #[tokio::test]
    async fn a_longer_lock_already_there_is_kept() {
        let far = Utc::now() + TimeDelta::days(9000);
        let bucket = Bucket { default: Some(far), ..Default::default() };
        let (_, until) = write(&bucket, &policy(Some("1y")), "k", &candidate()).await.unwrap();
        assert_eq!(until, Some(far));
    }
}
