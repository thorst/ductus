//! Retention as the engine runs it: each interface's configured retention is applied at
//! startup (one change at a time; shorter ones wait for a confirmation), changes run in the
//! background, and expired partitions are dropped every hour, their unfinished messages moved
//! to the held area first. See `ductus_store::retention`.

use anyhow::Result;
use chrono::{DateTime, Utc};
use ductus_store::{HeldArea, Kept, RetentionState, Store, Tier};
use std::sync::atomic::{AtomicI16, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Messages per batch of a change: small, so each statement holds its rows briefly.
const BATCH: i64 = 1_000;
/// How often expired partitions are dropped.
const DROP_EVERY: Duration = Duration::from_secs(3600);

/// One interface whose messages are stored (respond-mode interfaces store none).
#[derive(Clone)]
pub struct Managed {
    pub name: String,
    /// What interface.yaml (or ductus.yaml) says.
    pub configured: Tier,
    /// The tier its new messages go to; intake reads it for every insert.
    pub tier: Arc<AtomicI16>,
}

pub struct Retention {
    store: Store,
    /// This engine's interfaces (a deploy in place adds and removes some: `add`, `remove`).
    interfaces: RwLock<Vec<Managed>>,
    /// `quarantined: purge` per interface, set by `apply`.
    purge: Vec<(String, bool)>,
    /// Wakes the change runner (a confirmation came in).
    kick: Arc<Notify>,
    /// Wakes the partition dropper (a change finished: partitions it emptied can go).
    drop_now: Arc<Notify>,
    /// The last drop run.
    last_drop: Mutex<Option<LastDrop>>,
    /// The engine's run ended: the background work ends with it.
    ended: tokio_util::sync::CancellationToken,
    /// ductus.yaml's, for an interface a deploy adds (`configured`).
    defaults: Defaults,
    /// The archive's task (1.3.1): started once an interface archives.
    archiver: Arc<crate::archive::Archiver>,
    /// `archive:` per interface, set by `apply`.
    archive: Vec<(String, bool)>,
    /// Database health (1.3.2): run at the end of each hourly run.
    pub maintenance: Arc<crate::maintenance::Maintenance>,
}

/// What the last hourly run found.
#[derive(Debug, Clone)]
pub struct LastDrop {
    pub at: DateTime<Utc>,
    /// Expired partitions it had to keep, and why.
    pub kept: Vec<Kept>,
    /// The held area afterwards.
    pub held: HeldArea,
}

/// One interface's retention as configured.
pub struct Configured {
    pub name: String,
    pub days: Tier,
    /// `quarantined: purge`.
    pub purge_quarantined: bool,
    /// `archive: true` (1.3.1).
    pub archive: bool,
}

/// What ductus.yaml says for interfaces that don't say (`retention:`, `quarantined:`).
#[derive(Debug, Clone, Copy)]
pub struct Defaults {
    pub retention: ductus_core::Retention,
    pub quarantined: ductus_core::Quarantined,
}

impl Configured {
    /// `config`'s, with ductus.yaml's `defaults` where it doesn't say.
    pub fn of(config: &ductus_core::InterfaceConfig, defaults: Defaults) -> Self {
        Self {
            name: config.name.clone(),
            days: config.retention.unwrap_or(defaults.retention).days() as Tier,
            purge_quarantined: config.quarantined.unwrap_or(defaults.quarantined) == ductus_core::Quarantined::Purge,
            archive: config.archive,
        }
    }
}

impl Retention {
    /// Each interface's tier as stored now (a new interface's: its configured one), changing
    /// nothing: a takeover stores messages before it may change an interface's rows. `apply`
    /// applies what's configured.
    pub async fn new(
        store: Store,
        configured: Vec<Configured>,
        defaults: Defaults,
        maintenance: Arc<crate::maintenance::Maintenance>,
        ended: tokio_util::sync::CancellationToken,
    ) -> Result<Arc<Self>> {
        let stored: std::collections::HashMap<String, Tier> =
            store.retention().await?.into_iter().map(|s| (s.interface, s.days)).collect();
        let interfaces = configured
            .iter()
            .map(|c| Managed {
                name: c.name.clone(),
                configured: c.days,
                tier: Arc::new(AtomicI16::new(stored.get(&c.name).copied().unwrap_or(c.days))),
            })
            .collect();
        Ok(Arc::new(Self {
            archiver: crate::archive::Archiver::new(store.clone(), ended.clone()),
            archive: configured.iter().map(|c| (c.name.clone(), c.archive)).collect(),
            store,
            interfaces: RwLock::new(interfaces),
            purge: configured.into_iter().map(|c| (c.name, c.purge_quarantined)).collect(),
            kick: Arc::new(Notify::new()),
            drop_now: Arc::new(Notify::new()),
            last_drop: Mutex::new(None),
            ended,
            defaults,
            maintenance,
        }))
    }

    /// Apply every interface's configured retention and start the background work (once the
    /// interfaces are this engine's).
    pub async fn apply(self: &Arc<Self>) -> Result<()> {
        let interfaces = self.interfaces.read().unwrap_or_else(|e| e.into_inner()).clone();
        let wanted: Vec<(String, Tier)> = interfaces.iter().map(|m| (m.name.clone(), m.configured)).collect();
        let states = self.store.apply_retention_all(&wanted).await?;
        for (m, state) in interfaces.iter().zip(states) {
            self.applied(m, &state).await;
        }
        self.store.set_quarantined(&self.purge).await?;
        self.store.set_archiving(&self.archive).await?;
        if self.archive.iter().any(|(_, on)| *on) {
            self.archiver.start();
        } else {
            // Another engine's interfaces may archive (or one removed from every project, with
            // messages left): looked at beside the start, not in its path.
            let (store, archiver) = (self.store.clone(), self.archiver.clone());
            tokio::spawn(async move {
                match store.archive_progress().await {
                    Ok(all) if all.iter().any(|p| p.enabled) => archiver.start(),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %format!("{e:#}"), "archive: reading its progress failed"),
                }
            });
        }
        tokio::spawn(self.ended.clone().run_until_cancelled_owned(run_changes(Arc::downgrade(self))));
        tokio::spawn(self.ended.clone().run_until_cancelled_owned(drop_expired(Arc::downgrade(self))));
        Ok(())
    }

    /// `m`'s configured retention applied (`state`): said, recorded when a change began, and its
    /// new messages' tier set.
    async fn applied(&self, m: &Managed, state: &RetentionState) {
        report(state, m.configured);
        // A change that just began is a decision about patient data worth keeping a record of.
        if state.changing_from.is_some() && Utc::now() - state.changed_at < chrono::TimeDelta::minutes(1) {
            let detail = serde_json::json!({ "from": state.changing_from, "to": state.days, "waiting": state.waiting });
            let audit = ductus_store::Audit::new(ductus_store::By::engine(), "retention.change")
                .interface(&m.name)
                .detail(detail);
            if let Err(e) = self.store.record(&audit).await {
                tracing::error!(error = %format!("{e:#}"), interface = %m.name, "could not write the audit log (retention change)");
            }
        }
        m.tier.store(state.days, Relaxed);
    }

    /// `config`'s retention as configured (ductus.yaml's defaults where it doesn't say).
    pub fn configured(&self, config: &ductus_core::InterfaceConfig) -> Configured {
        Configured::of(config, self.defaults)
    }

    /// Manage `c`'s interface from now on (a deploy in place added it, and it is this engine's
    /// now): its configured retention applied as a start applies it (a shorter one than stored
    /// waits for a confirmation; a change runs in the background) and its `quarantined:` setting
    /// saved. Answers the tier its intake stores into. Called again for one it manages: its
    /// settings applied again, the same tier answered.
    pub async fn add(&self, c: Configured) -> Result<Arc<AtomicI16>> {
        let state = self.store.apply_retention(&c.name, c.days).await?;
        self.store.set_quarantined(&[(c.name.clone(), c.purge_quarantined)]).await?;
        self.store.set_archiving(&[(c.name.clone(), c.archive)]).await?;
        if c.archive {
            self.archiver.start();
        }
        let m = {
            let mut interfaces = self.interfaces.write().unwrap_or_else(|e| e.into_inner());
            match interfaces.iter_mut().find(|m| m.name == c.name) {
                // Its tier kept (its intake holds it); only the configured value changes.
                Some(m) => {
                    m.configured = c.days;
                    m.clone()
                }
                None => {
                    let m = Managed {
                        name: c.name.clone(),
                        configured: c.days,
                        tier: Arc::new(AtomicI16::new(state.days)),
                    };
                    interfaces.push(m.clone());
                    m
                }
            }
        };
        self.applied(&m, &state).await;
        if state.changing_from.is_some() {
            self.kick.notify_one();
        }
        Ok(m.tier)
    }

    /// Stop managing `interface` (a deploy in place removed it): a change of its running here
    /// stops after its batch in hand; its stored rows and retention stay as they are, for the
    /// engine that runs it next (whose start carries the change on).
    pub fn remove(&self, interface: &str) {
        self.interfaces.write().unwrap_or_else(|e| e.into_inner()).retain(|m| m.name != interface);
    }

    pub fn get(&self, interface: &str) -> Option<Managed> {
        self.interfaces.read().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.name == interface).cloned()
    }

    /// The tier an interface's new messages go to (shared with its intake).
    pub fn tier(&self, interface: &str) -> Arc<AtomicI16> {
        self.get(interface)
            .map(|m| m.tier.clone())
            .unwrap_or_else(|| Arc::new(AtomicI16::new(ductus_core::Retention::DEFAULT.days() as Tier)))
    }

    /// This engine's interfaces' retention, as stored.
    pub async fn states(&self) -> Result<Vec<RetentionState>> {
        let mut states = self.store.retention().await?;
        states.retain(|s| self.get(&s.interface).is_some());
        Ok(states)
    }

    /// How many messages the interface's waiting, shorter retention would delete now.
    pub async fn would_delete(&self, state: &RetentionState) -> Result<Option<i64>> {
        match state.waiting {
            Some(w) if w < state.days => Ok(Some(self.store.retention_would_delete(&state.interface, w).await?)),
            _ => Ok(None),
        }
    }

    /// Confirm an interface's waiting, shorter retention: it's applied now, or once the running
    /// change finishes. `None` if nothing waits for a confirmation.
    pub async fn confirm(&self, interface: &str, by: &str) -> Result<Option<RetentionState>> {
        let Some(m) = self.get(interface) else { return Ok(None) };
        let Some(confirmed) = self.store.confirm_retention(interface).await? else { return Ok(None) };
        tracing::warn!(%interface, retention = confirmed.confirmed.unwrap_or_default(), by, "shorter retention confirmed: messages past it will be deleted");
        let state = self.store.apply_retention(interface, m.configured).await?;
        m.tier.store(state.days, Relaxed);
        self.kick.notify_one();
        Ok(Some(state))
    }

    /// Every interface's archive (the database's: any engine's interfaces), as written.
    pub async fn archive(&self) -> Result<Vec<ductus_store::ArchiveProgress>> {
        self.store.archive_progress().await
    }

    /// The archive's task runs in this engine.
    pub fn archiving(&self) -> bool {
        self.archiver.running()
    }

    /// When expired partitions were last dropped, those that had to stay, and the held area.
    pub fn last_drop(&self) -> Option<LastDrop> {
        self.last_drop.lock().unwrap().clone()
    }

    /// The hourly run: drop expired partitions; move the unfinished messages of the ones that
    /// had to stay to the held area, then drop those too; drop the held area's finished months.
    async fn tidy(&self) -> Result<LastDrop> {
        let mut expired = self.store.drop_expired().await?;
        let mut moved_any = false;
        for kept in expired.kept.iter().filter(|k| k.to_hold()) {
            match self.hold(&kept.partition).await {
                Ok(moved) => {
                    moved_any |= moved > 0;
                    tracing::info!(
                        partition = %kept.partition,
                        moved,
                        pending = kept.pending,
                        quarantined = kept.quarantined,
                        "expired partition: messages still needed moved to the held area"
                    );
                }
                Err(e) => {
                    tracing::warn!(partition = %kept.partition, error = %format!("{e:#}"), "moving messages to the held area failed; trying again in an hour")
                }
            }
        }
        if moved_any {
            let again = self.store.drop_expired().await?;
            expired.dropped.extend(again.dropped);
            expired.kept = again.kept;
        }
        if !expired.dropped.is_empty() {
            tracing::info!(partitions = %expired.dropped.join(", "), "expired partitions dropped");
        }
        let finished = self.store.drop_finished_held().await?;
        if !finished.is_empty() {
            tracing::info!(partitions = %finished.join(", "), "held area: months with nothing left to deliver dropped");
        }
        let held = self.store.held_area().await?;
        Ok(LastDrop { at: Utc::now(), kept: expired.kept, held })
    }

    /// Move an expired partition's unfinished messages to the held area, in batches, busy at
    /// most half the time (it can be millions after a long outage). Returns how many moved.
    async fn hold(&self, partition: &str) -> Result<u64> {
        let (mut after, mut moved) = (0, 0);
        loop {
            let started = Instant::now();
            let (n, last) = self.store.hold_step(partition, after, BATCH).await?;
            moved += n;
            let Some(last) = last else { return Ok(moved) };
            after = last;
            tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
        }
    }

    /// Run one interface's change to the end: move (or delete) its rows in other tiers, in
    /// batches, busy at most half the time; then apply what's configured now (a value that
    /// waited may start the next change).
    async fn run_change(&self, m: &Managed, state: &RetentionState) -> Result<()> {
        let (name, days) = (&m.name, state.days);
        let rows = self.store.start_retention_change(name, days).await?;
        tracing::info!(interface = %name, from = state.changing_from.unwrap_or_default(), to = days, rows, "retention change: moving messages into the new tier (deleting those past it)");
        let (mut deleted, mut moved) = (0, 0);
        loop {
            if self.get(name).is_none() {
                // Removed by a deploy: the engine that runs it next carries the change on.
                tracing::info!(interface = %name, moved, deleted, "retention change paused: the interface no longer runs here");
                return Ok(());
            }
            let started = Instant::now();
            let step = self.store.retention_step(name, days, BATCH).await?;
            if step.is_empty() {
                let waiting = self.store.retention_waiting_for_delivery(name, days).await?;
                if waiting == 0 {
                    break;
                }
                // They move once delivered.
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
            deleted += step.deleted;
            moved += step.moved;
            tokio::time::sleep(started.elapsed().max(Duration::from_millis(20))).await;
        }
        let left = self.store.finish_retention_change(name).await?;
        tracing::info!(interface = %name, retention = days, moved, deleted, kept_in_old_tier = left, "retention change done");
        if left > 0 {
            tracing::info!(interface = %name, count = left, "messages past the new retention that were pending or quarantined stay in their old tier (or the held area) until they're finished");
        }
        self.drop_now.notify_one();
        let next = self.store.apply_retention(name, m.configured).await?;
        m.tier.store(next.days, Relaxed);
        report(&next, m.configured);
        Ok(())
    }
}

/// Log what applying a retention did, when there's something to say.
fn report(state: &RetentionState, configured: Tier) {
    let name = &state.interface;
    if let Some(from) = state.changing_from {
        tracing::info!(interface = %name, from, to = state.days, "retention change running");
    }
    if state.needs_confirmation() {
        tracing::warn!(
            interface = %name,
            applied = state.days,
            configured,
            "shorter retention not applied: it deletes messages, so it needs a confirmation (`ductus retention confirm {name}`)"
        );
    } else if let Some(waiting) = state.waiting {
        tracing::warn!(interface = %name, applied = state.days, configured = waiting, "retention change still running: the new value waits for it");
    }
}

/// Runs changes as they come (at startup, after confirmations, after a change finishes). Ends
/// with the engine.
async fn run_changes(retention: std::sync::Weak<Retention>) {
    loop {
        let Some(r) = retention.upgrade() else { return };
        match r.store.retention().await {
            Ok(states) => {
                for state in states.iter().filter(|s| s.changing_from.is_some()) {
                    let Some(m) = r.get(&state.interface) else { continue };
                    if let Err(e) = r.run_change(&m, state).await {
                        tracing::warn!(interface = %m.name, error = %format!("{e:#}"), "retention change interrupted; trying again in a minute");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "reading retention failed"),
        }
        let kick = r.kick.clone();
        drop(r); // don't keep the engine's retention alive while waiting
        tokio::select! {
            _ = kick.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

/// Drops expired partitions (`Retention::tidy`) every hour and after each retention change, the
/// first time just after startup; then reads the database's health and maintains it
/// (`maintenance::Maintenance::run`).
async fn drop_expired(retention: std::sync::Weak<Retention>) {
    let mut wait = Duration::from_secs(5);
    loop {
        let Some(now) = retention.upgrade().map(|r| r.drop_now.clone()) else { return };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = now.notified() => {}
        }
        wait = DROP_EVERY;
        let Some(r) = retention.upgrade() else { return };
        match r.tidy().await {
            Ok(run) => {
                for kept in &run.kept {
                    tracing::warn!(
                        partition = %kept.partition,
                        pending = kept.pending,
                        quarantined = kept.quarantined,
                        kept_for = %kept.kept_for.join(", "),
                        archiving = %kept.archiving.join(", "),
                        "expired partition kept: it still holds messages someone needs, or the archive doesn't have yet"
                    );
                }
                let quarantined: i64 = run.held.interfaces.iter().map(|i| i.quarantined).sum();
                if quarantined > 0 {
                    tracing::warn!(
                        quarantined,
                        "quarantined messages past their retention are kept in the held area until someone resolves them"
                    );
                }
                *r.last_drop.lock().unwrap() = Some(run);
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "dropping expired partitions failed; trying again in an hour")
            }
        }
        // Database health after the drops (1.3.2): what they freed isn't counted as needing work.
        match r.maintenance.run().await {
            Ok(report) => {
                for f in report.findings.iter().filter(|f| f.severity == "warning" && !f.automatic) {
                    tracing::warn!(code = f.code, target = %f.target, statement = f.statement.as_deref().unwrap_or(""), "database health: {}", f.text);
                }
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "reading the database's health failed; trying again in an hour")
            }
        }
    }
}
