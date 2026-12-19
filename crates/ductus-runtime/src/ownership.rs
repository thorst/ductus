//! One owner per interface across engines (0.6.2; `ductus_store` engines.rs).
//!
//! At start, before anything is changed for its interfaces (their lanes, reconcile, retention,
//! the workers), the engine takes its lock and claims its interfaces (`Owner::claim`). An
//! interface run by another live engine refuses the start: two engines running one interface
//! would both send its messages (duplicates), and per-key order would break. (A change of an
//! interface's lanes is never refused since 0.7.4.4.4: `crate::lanes`.)
//!
//! While running, `Owner::watch` checks the lock connection every few seconds. If it is lost (a
//! database restart, a failover), workers, file pickup and schedules pause (`Ownership`) and the
//! engine takes its lock and claims again; intake keeps storing (any number of engines can). If
//! another engine took an interface meanwhile, this one stops.
//!
//! Respond-mode HTTP interfaces aren't claimed: they have no queue, and several engines behind a
//! load balancer answering the same requests is a fine way to run them.
//!
//! A takeover (`crate::handover`) takes its lock at once but claims only once the engine it takes
//! over from let go (`Owner::prepare`, then `Owner::claim_now`); until then its workers wait as
//! after a lost lock. It checks first what a start would refuse, so a takeover that couldn't
//! start fails while the old engine still runs.

use anyhow::Result;
use chrono::{DateTime, Utc};
use ductus_store::{Audit, By, EngineLock, NewEngine, Owned, Store};
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// How often the lock connection is checked, and how long it may take to answer. Well inside
/// the ~25 s the server takes to notice a vanished engine (keepalives on that connection), so an
/// engine cut off from the database pauses before another can claim its interfaces.
const CHECK_EVERY: Duration = Duration::from_secs(2);
const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// The process exit code of a refused start: a person has to act, so service managers are told
/// not to restart it (`RestartPreventExitStatus=3` in the systemd unit).
pub const REFUSED_EXIT: i32 = 3;

/// A start refused (or an engine stopped) by these guards, with what to do about it.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// A standby's start (1.2.2) found its interfaces run by a live engine: not a refusal, nothing to
/// tell anyone; it waits again (`crate::standby`), on `owners` (the engines running them; empty
/// when it was taken over from, then on its environment's).
#[derive(Debug)]
pub struct NotYet {
    pub why: String,
    pub owners: Vec<String>,
}

impl std::fmt::Display for NotYet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for NotYet {}

/// Whether this engine holds its interfaces right now: false while its lock connection is lost.
/// Workers, file pickup and schedules wait while it is false.
#[derive(Debug)]
pub struct Ownership {
    held: watch::Sender<bool>,
    /// The interfaces whose file pickup and schedules run here (a cluster member's: those it
    /// owns, `crate::cluster`); None: every one it holds (an engine on its own).
    leads: watch::Sender<Option<std::collections::BTreeSet<String>>>,
    /// Cancelled when a worker found another engine owns its interface now (the fence): the
    /// engine stops (`Owner::taken_over`), with `why`.
    fenced: CancellationToken,
    why: std::sync::Mutex<Option<String>>,
}

impl Default for Ownership {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Ownership {
    pub(crate) fn new(held: bool) -> Self {
        Self {
            held: watch::Sender::new(held),
            leads: watch::Sender::new(None),
            fenced: CancellationToken::new(),
            why: std::sync::Mutex::new(None),
        }
    }

    /// A worker's status save met the fence (`ductus_store::fenced`): another engine took this
    /// one's interface over while it was cut off (a frozen VM, a lost network, long enough for a
    /// standby to claim). Every worker pauses now and the engine stops; what was sent and not
    /// recorded stays pending, and the engine that owns it now sends it (at least once).
    pub fn fenced(&self, why: String) {
        self.set(false);
        let mut said = self.why.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_none() {
            tracing::error!("{why}");
            *said = Some(why);
        }
        self.fenced.cancel();
    }

    pub fn is_held(&self) -> bool {
        *self.held.borrow()
    }

    /// Changes when the engine starts or stops holding its interfaces (a lost lock taken back).
    pub fn watch_held(&self) -> watch::Receiver<bool> {
        self.held.subscribe()
    }

    /// Returns once held (at once if it is).
    pub async fn until_held(&self) {
        let mut state = self.held.subscribe();
        let _ = state.wait_for(|held| *held).await;
    }

    fn set(&self, held: bool) {
        self.held.send_replace(held);
    }

    /// Whether `interface`'s file pickup and schedules run here now: held, and (in a cluster)
    /// this member owns it. In a cluster every member stores what its listeners receive, but a
    /// directory is picked up and a schedule fires on one member only.
    pub fn leads(&self, interface: &str) -> bool {
        self.is_held() && self.leads.borrow().as_ref().is_none_or(|leads| leads.contains(interface))
    }

    /// Returns once `interface`'s file pickup and schedules run here (`leads`).
    pub async fn until_leads(&self, interface: &str) {
        let mut held = self.held.subscribe();
        let mut leads = self.leads.subscribe();
        while !self.leads(interface) {
            tokio::select! {
                r = held.changed() => if r.is_err() { return },
                r = leads.changed() => if r.is_err() { return },
            }
        }
    }

    /// A cluster member's interfaces to lead now (`crate::cluster`): those it owns.
    pub fn set_leads(&self, leads: std::collections::BTreeSet<String>) {
        self.leads.send_if_modified(|now| {
            let changed = now.as_ref() != Some(&leads);
            *now = Some(leads);
            changed
        });
    }
}

/// This engine, as the database knows it.
pub struct Me {
    pub instance: String,
    pub host: String,
    pub environment: String,
    /// The cluster it's a member of (`ductus run --cluster`, 1.2.3), if any.
    pub cluster: Option<String>,
    /// A member's pools and role (1.2.5, `--pool`, `--role`), as the coordinator and the Overview
    /// see them.
    pub pools: Vec<String>,
    pub role: crate::cluster::Role,
}

impl Me {
    fn row(&self) -> NewEngine<'_> {
        NewEngine {
            instance: &self.instance,
            host: &self.host,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION"),
            environment: &self.environment,
            standby: false,
            cluster: self.cluster.as_deref(),
            pools: &self.pools,
            role: self.role.as_db(),
        }
    }
}

/// The engine's lock and claims.
pub struct Owner {
    me: Me,
    key: i64,
    lock: tokio::sync::Mutex<Option<EngineLock>>,
    /// The interfaces it claimed (a deploy in place adds and removes some: `add`, `remove`).
    interfaces: std::sync::Mutex<Vec<String>>,
    pub ownership: Arc<Ownership>,
    /// Cancelled when another engine took an interface while the lock was lost (`why`).
    taken: CancellationToken,
    why: std::sync::Mutex<Option<String>>,
}

impl Owner {
    /// Take the engine's lock and claim `interfaces` (the queued ones). Refused (a `Refused`
    /// error) when a live engine runs any of them: then nothing is claimed, the refusal is in the
    /// audit log, and the engine leaves no record. A standby's start (`standby`) gets `NotYet`
    /// instead, with nothing written: it waits again.
    pub async fn claim(store: &Store, me: Me, interfaces: Vec<String>, standby: bool) -> Result<Self> {
        let started = std::time::Instant::now();
        let lock = store.lock_engine(&me.row(), None).await?;
        let owned = store.claim(&me.instance, &interfaces, me.cluster.as_deref()).await?;
        let count = interfaces.len();
        let owner = Self {
            key: lock.key,
            lock: tokio::sync::Mutex::new(Some(lock)),
            interfaces: std::sync::Mutex::new(interfaces),
            ownership: Arc::new(Ownership::default()),
            taken: CancellationToken::new(),
            why: std::sync::Mutex::new(None),
            me,
        };
        if !owned.is_empty() && standby {
            owner.let_go(store).await;
            let mut owners: Vec<String> = owned.iter().map(|o| o.instance.clone()).collect();
            owners.dedup();
            return Err(NotYet { why: owned_message(&owned), owners }.into());
        }
        if !owned.is_empty() {
            let detail = json!({
                "reason": "owned",
                "instance": owner.me.instance,
                "interfaces": owned.iter().map(|o| &o.interface).collect::<Vec<_>>(),
                "owners": owners_detail(&owned),
            });
            return Err(owner.refuse(store, detail, owned_message(&owned)).await);
        }
        tracing::debug!(interfaces = count, took = ?started.elapsed(), "interfaces claimed");
        Ok(owner)
    }

    /// A takeover's start: the lock and the engine's record, nothing claimed (the engine it takes
    /// over from, `from`, still runs them), and `Ownership` not held. Refused as a start would be
    /// when another live engine runs any of `interfaces`.
    pub async fn prepare(store: &Store, me: Me, interfaces: Vec<String>, from: &str) -> Result<Self> {
        let lock = store.lock_engine(&me.row(), None).await?;
        let owner = Self {
            key: lock.key,
            lock: tokio::sync::Mutex::new(Some(lock)),
            interfaces: std::sync::Mutex::new(interfaces),
            ownership: Arc::new(Ownership::new(false)),
            taken: CancellationToken::new(),
            why: std::sync::Mutex::new(None),
            me,
        };
        let owned = store.live_owners(&owner.claimed(), &[&owner.me.instance, from]).await?;
        if !owned.is_empty() {
            let detail = json!({
                "reason": "owned",
                "instance": owner.me.instance,
                "interfaces": owned.iter().map(|o| &o.interface).collect::<Vec<_>>(),
                "owners": owners_detail(&owned),
            });
            return Err(owner.refuse(store, detail, owned_message(&owned)).await);
        }
        Ok(owner)
    }

    /// A takeover, once the engine it took over from let go: claim, as a start does (refused only
    /// if a third engine took one of them meanwhile).
    pub async fn claim_now(&self, store: &Store) -> Result<()> {
        let owned = store.claim(&self.me.instance, &self.claimed(), self.me.cluster.as_deref()).await?;
        if owned.is_empty() {
            return Ok(());
        }
        let detail = json!({
            "reason": "owned",
            "instance": self.me.instance,
            "interfaces": owned.iter().map(|o| &o.interface).collect::<Vec<_>>(),
            "owners": owners_detail(&owned),
        });
        Err(self.refuse(store, detail, owned_message(&owned)).await)
    }

    /// The interfaces it claims now.
    fn claimed(&self) -> Vec<String> {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Claim `names` too (interfaces a deploy in place adds), all or none, as a start claims: a
    /// `Refused` error naming the engines that run any of them, nothing claimed. Not written to the
    /// audit log here: the deploy refused records itself.
    pub async fn add(&self, store: &Store, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let owned = store.claim(&self.me.instance, names, self.me.cluster.as_deref()).await?;
        if !owned.is_empty() {
            return Err(Refused(owned_message(&owned)).into());
        }
        let mut interfaces = self.interfaces.lock().unwrap_or_else(|e| e.into_inner());
        for name in names {
            if !interfaces.contains(name) {
                interfaces.push(name.clone());
            }
        }
        Ok(())
    }

    /// Let go of `names` (interfaces a deploy in place removed, once their workers stopped): from
    /// then on another engine may claim them, and a lost lock doesn't claim them again.
    pub async fn remove(&self, store: &Store, names: &[String]) -> Result<()> {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| !names.contains(i));
        store.unclaim(&self.me.instance, names).await
    }

    /// The interfaces are this engine's: workers, file pickup and schedules go.
    pub fn hold(&self) {
        self.ownership.set(true);
    }

    pub fn instance(&self) -> &str {
        &self.me.instance
    }

    /// The cluster this engine is a member of, if any.
    pub fn cluster(&self) -> Option<&str> {
        self.me.cluster.as_deref()
    }

    /// A cluster member's pools (`--pool`, 1.2.5): empty for `default`.
    pub fn pools(&self) -> &[String] {
        &self.me.pools
    }

    /// A cluster member's role (`--role`, 1.2.5).
    pub fn role(&self) -> crate::cluster::Role {
        self.me.role
    }

    /// Refuse the start after the claim, for `why`: what it claimed is let go (a cluster member's
    /// interfaces stay the other members'), the refusal written to the audit log.
    pub async fn refused(&self, store: &Store, why: String) -> anyhow::Error {
        if let Err(e) = store.release_engine(&self.me.instance).await {
            tracing::warn!(error = %format!("{e:#}"), "could not let go of the interfaces (start refused)");
        }
        let detail = json!({ "reason": "cluster_lanes", "instance": self.me.instance, "why": why });
        self.refuse(store, detail, why).await
    }

    /// Write the refusal to the audit log, let go of everything, and make the error to return.
    async fn refuse(&self, store: &Store, detail: serde_json::Value, message: String) -> anyhow::Error {
        if let Err(e) = store.record(&Audit::new(By::engine(), "engine.refused").detail(detail)).await {
            tracing::error!(error = %format!("{e:#}"), "could not write the audit log (start refused)");
        }
        self.let_go(store).await;
        Refused(message).into()
    }

    /// Leave no record and free the lock: a start that didn't happen.
    async fn let_go(&self, store: &Store) {
        if let Err(e) = store.forget_engine(&self.me.instance).await {
            tracing::warn!(error = %format!("{e:#}"), "could not remove the refused engine's record");
        }
        if let Some(lock) = self.lock.lock().await.take() {
            lock.release().await;
        }
    }

    /// Check the lock every few seconds until `stop`; see the module.
    pub fn watch(self: &Arc<Self>, store: Store, stop: CancellationToken) {
        let owner = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(CHECK_EVERY) => {}
                    _ = stop.cancelled() => return,
                }
                let lost = {
                    let mut lock = owner.lock.lock().await;
                    match lock.as_mut() {
                        None => return, // released
                        Some(l) => l.check(CHECK_TIMEOUT).await.err(),
                    }
                };
                let Some(error) = lost else { continue };
                owner.ownership.set(false);
                tracing::error!(error = %format!("{error:#}"), "lost the connection that holds this engine's interfaces: sending, file pickup and schedules pause until it is back (receiving goes on)");
                if !owner.regain(&store, &stop).await {
                    return;
                }
            }
        });
    }

    /// Take the lock again and claim again. False when the engine should stop (another took an
    /// interface over, or it is stopping anyway).
    async fn regain(&self, store: &Store, stop: &CancellationToken) -> bool {
        let mut announced = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(CHECK_EVERY) => {}
                _ = stop.cancelled() => return false,
            }
            let lock = match store.lock_engine(&self.me.row(), Some(self.key)).await {
                Ok(lock) => lock,
                Err(e) => {
                    if !announced {
                        tracing::warn!(error = %format!("{e:#}"), "can't take the engine's lock again yet; retrying every {CHECK_EVERY:?}");
                        announced = true;
                    }
                    continue;
                }
            };
            *self.lock.lock().await = Some(lock);
            match store.claim(&self.me.instance, &self.claimed(), self.me.cluster.as_deref()).await {
                Ok(owned) if owned.is_empty() => {
                    self.ownership.set(true);
                    tracing::info!("the engine's lock is back: sending, file pickup and schedules go on");
                    return true;
                }
                Ok(owned) => {
                    let message = format!(
                        "while this engine was cut off from the database, another took over its interfaces; stopping.\n{}",
                        owned_message(&owned)
                    );
                    tracing::error!("{message}");
                    *self.why.lock().unwrap() = Some(message);
                    self.taken.cancel();
                    return false;
                }
                Err(e) => tracing::warn!(error = %format!("{e:#}"), "claiming the interfaces again failed; retrying"),
            }
        }
    }

    /// Resolves when another engine took this one's interfaces over: found when the lock came back
    /// (`regain`), or by a worker's status save (the fence, `Ownership::fenced`).
    pub async fn taken_over(&self) {
        tokio::select! {
            _ = self.taken.cancelled() => {}
            _ = self.ownership.fenced.cancelled() => {}
        }
    }

    /// Why the engine had to stop, if another took it over.
    pub fn taken_why(&self) -> Option<String> {
        let fenced = || self.ownership.why.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.why.lock().unwrap().clone().or_else(fenced)
    }

    /// A clean stop, after the workers finished: let go of the interfaces and the lock.
    pub async fn release(&self, store: &Store) {
        if let Err(e) = store.release_engine(&self.me.instance).await {
            tracing::warn!(error = %format!("{e:#}"), "could not record the engine's stop (its interfaces are free anyway: its lock goes with it)");
        }
        if let Some(lock) = self.lock.lock().await.take() {
            lock.release().await;
        }
    }

    /// A handover's end, after the workers finished: the interfaces become engine `to`'s (the new
    /// engine, whose start claims them as its own already), then the lock goes. A standby waiting
    /// for this engine to end finds them owned by a live engine and waits on that one. If passing
    /// fails, they're released as a stop releases them: the new engine claims them all the same.
    pub async fn pass(&self, store: &Store, to: &str) {
        if let Err(e) = store.pass_engine(&self.me.instance, to).await {
            tracing::warn!(error = %format!("{e:#}"), "could not pass the interfaces to the new engine; releasing them for it to claim");
            return self.release(store).await;
        }
        if let Some(lock) = self.lock.lock().await.take() {
            lock.release().await;
        }
    }
}

/// The refusal for interfaces owned by live engines, grouped by engine.
pub fn owned_message(owned: &[Owned]) -> String {
    let mut by_engine: BTreeMap<(DateTime<Utc>, &str), Vec<&Owned>> = BTreeMap::new();
    for o in owned {
        by_engine.entry((o.started_at, o.instance.as_str())).or_default().push(o);
    }
    let mut text = format!(
        "another engine is running {} of this engine's interfaces on this database:\n",
        if owned.len() == 1 { "one".to_string() } else { owned.len().to_string() }
    );
    for rows in by_engine.values() {
        let names: Vec<&str> = rows.iter().map(|o| o.interface.as_str()).collect();
        let shown = if names.len() > 10 {
            format!("{} and {} more", names[..10].join(", "), names.len() - 10)
        } else {
            names.join(", ")
        };
        let e = rows[0];
        let _ = writeln!(
            text,
            "  {shown}\n    owned by: {}, pid {}, ductus {}, started {} (instance {})",
            e.host,
            e.pid,
            e.version,
            e.started_at.format("%Y-%m-%d %H:%M:%S UTC"),
            e.instance
        );
    }
    text.push_str(
        "Two engines running one interface would both send its messages: duplicates, and per-patient order breaks.\n\
         Stop that engine first, or remove these interfaces from this one's project.",
    );
    text
}

fn owners_detail(owned: &[Owned]) -> Vec<serde_json::Value> {
    let mut seen = std::collections::BTreeSet::new();
    owned
        .iter()
        .filter(|o| seen.insert(o.instance.clone()))
        .map(|o| {
            json!({ "instance": o.instance, "host": o.host, "pid": o.pid, "version": o.version, "started_at": o.started_at.to_rfc3339() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_names_the_other_engine() {
        let at = DateTime::parse_from_rfc3339("2026-10-20T09:14:03Z").unwrap().with_timezone(&Utc);
        let owned: Vec<Owned> = (0..12)
            .map(|i| Owned {
                interface: format!("feed-{i:02}"),
                instance: "abc-1".into(),
                host: "host-b".into(),
                pid: 4120,
                version: "0.6.0".into(),
                started_at: at,
            })
            .collect();
        let text = owned_message(&owned);
        assert!(text.starts_with("another engine is running 12 of this engine's interfaces"), "{text}");
        assert!(text.contains("feed-09 and 2 more\n    owned by: host-b, pid 4120, ductus 0.6.0, started 2026-10-20 09:14:03 UTC (instance abc-1)"), "{text}");
        assert!(text.contains("Stop that engine first"), "{text}");
    }

    #[tokio::test]
    async fn ownership_waits_until_held() {
        let o = Arc::new(Ownership::default());
        assert!(o.is_held());
        o.set(false);
        let waiter = tokio::spawn({
            let o = o.clone();
            async move { o.until_held().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiter.is_finished());
        o.set(true);
        tokio::time::timeout(Duration::from_secs(1), waiter).await.unwrap().unwrap();
    }
}
