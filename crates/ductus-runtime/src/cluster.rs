//! A cluster member's side (1.2.3, `ductus run --cluster NAME`): engines started with the same
//! cluster name share their interfaces. Every member listens and stores what it receives, for any
//! lane; each lane is read by the one member it's leased to (`lane_leases`, migration 0049), so
//! order per key holds as with one engine. The coordinator (`extensions::Coordinator`, the
//! official build's) decides the leases; this module makes a member follow them:
//!
//! - **Leases.** On `L` (the coordinator or a member changed some) the member reads its own and
//!   takes the lanes leased to it, gives up those moving away or no longer its own
//!   (`lanes::Lanes::give_up`: released once each worker of the lane's slot saved what it had in
//!   hand), and leads the interfaces it owns (their file pickup and schedules run on one member:
//!   `ownership::Ownership::leads`).
//! - **Hand-over.** A released lane goes to where the coordinator moves it, in one statement
//!   (`Store::hand_lanes_over`), and the members are told (`L`): only then does the other read it.
//! - **Wakes.** A message stored for a lane another member reads wakes it with `W` (batched: one
//!   statement for whatever was stored meanwhile); a member that missed one (its listening
//!   connection dropped) reads its leases again and wakes every worker, and the queue check finds
//!   anything else within 30 s, as for messages any other process wrote.
//! - **Membership.** A member that starts says `M`; the coordinator plans again then, and when a
//!   member's lock comes free (it ended). Nothing here runs while the cluster doesn't change: no
//!   timer, no polling.
//!
//! All of it goes over one channel per cluster (`ductus_store::cluster_channel`).

use crate::Wake;
use crate::lanes::Lanes;
use crate::ownership::Ownership;
use ductus_store::{Lease, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

/// At most this many lanes in one wake (a notification's payload is limited to 8,000 bytes).
const LANES_PER_WAKE: usize = 400;

/// What the community edition says to `--cluster`.
pub const NOT_IN_THIS_BUILD: &str = "clusters (`ductus run --cluster`) are part of the official build (getductus.com), \
     which runs the same engine and keeps this database as it is; in the community edition, run each interface on \
     one engine, with a standby started by hand for when it ends (docs/operate/high-availability.md)";

/// What a member of `cluster` says to a deploy in place, a reload or a handover (1.2.3): its
/// lanes and interfaces are the cluster's, and the other members run the same project.
pub fn changes_refused(cluster: &str) -> String {
    format!(
        "this engine is a member of cluster `{cluster}`, which doesn't take deploys in place, reloads or handovers yet \
         (rolling them through a cluster comes with 1.2.6): stop each member and start it with the new project or \
         binary, one at a time; the other members read its lanes meanwhile"
    )
}

/// A wake for a lane another member reads: the interface and the lane.
type Wakes = (mpsc::UnboundedSender<(Arc<str>, i32)>, mpsc::UnboundedReceiver<(Arc<str>, i32)>);

/// A running interface, as its member's cluster sees it.
struct Running {
    lanes: Arc<Lanes>,
    wake: Arc<Wake>,
}

/// A lane's wake, sent to the member that reads it (`Wake::lane`).
pub(crate) struct Elsewhere {
    interface: Arc<str>,
    lanes: Arc<Lanes>,
    tx: mpsc::UnboundedSender<(Arc<str>, i32)>,
}

impl Elsewhere {
    /// Sent to the cluster when this member doesn't read `lane`; false: wake it here.
    pub(crate) fn wake(&self, lane: i32) -> bool {
        if self.lanes.runs(lane) {
            return false;
        }
        let _ = self.tx.send((self.interface.clone(), lane));
        true
    }
}

/// What a start collects for its cluster while it sets its interfaces up.
pub(crate) struct Builder {
    released: Arc<Notify>,
    interfaces: BTreeMap<String, Running>,
    wakes: Wakes,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self { released: Arc::new(Notify::new()), interfaces: BTreeMap::new(), wakes: mpsc::unbounded_channel() }
    }

    /// `lanes` as a member's: none read until leased, and their releases reported here.
    pub(crate) fn lanes(&self, lanes: Lanes) -> Lanes {
        lanes.clustered().notify_releases(self.released.clone())
    }

    /// A queued interface of the member's: its wakes for other members' lanes go to them.
    pub(crate) fn add(&mut self, interface: &str, lanes: Arc<Lanes>, wake: Arc<Wake>) {
        wake.send_elsewhere(Elsewhere { interface: interface.into(), lanes: lanes.clone(), tx: self.wakes.0.clone() });
        self.interfaces.insert(interface.to_string(), Running { lanes, wake });
    }

    pub(crate) fn build(self, engine: Engine) -> Arc<Member> {
        Arc::new(Member {
            channel: ductus_store::cluster_channel(&engine.cluster),
            engine,
            interfaces: self.interfaces,
            released: self.released,
            membership: watch::Sender::new(0),
            wakes: std::sync::Mutex::new(Some(self.wakes.1)),
        })
    }
}

/// Who the member is.
pub(crate) struct Engine {
    pub store: Store,
    pub instance: String,
    pub cluster: String,
    pub environment: String,
    pub ownership: Arc<Ownership>,
    pub ended: CancellationToken,
}

/// An engine's membership of its cluster, while it runs: what the coordinator works with.
pub struct Member {
    engine: Engine,
    channel: String,
    interfaces: BTreeMap<String, Running>,
    released: Arc<Notify>,
    /// Bumped on `M`: a member started (the coordinator plans again).
    membership: watch::Sender<u64>,
    wakes: std::sync::Mutex<Option<WakesIn>>,
}

type WakesIn = mpsc::UnboundedReceiver<(Arc<str>, i32)>;

impl Member {
    pub fn store(&self) -> &Store {
        &self.engine.store
    }

    pub fn instance(&self) -> &str {
        &self.engine.instance
    }

    pub fn cluster(&self) -> &str {
        &self.engine.cluster
    }

    pub fn environment(&self) -> &str {
        &self.engine.environment
    }

    /// Cancelled when the engine's run ends.
    pub fn ended(&self) -> &CancellationToken {
        &self.engine.ended
    }

    /// Changes when a member says it started (`M`).
    pub fn membership(&self) -> watch::Receiver<u64> {
        self.membership.subscribe()
    }

    /// Tell every member that leases changed (`L`): each reads its own.
    pub async fn leases_changed(&self) -> anyhow::Result<()> {
        self.tell("L").await
    }

    async fn tell(&self, what: &str) -> anyhow::Result<()> {
        self.engine.store.notify_cluster(&self.channel, &[what.to_string()]).await
    }

    /// Follow the cluster until the engine's run ends (see the module): started once the engine
    /// started, beside the coordinator.
    pub(crate) async fn run(self: Arc<Self>) {
        let ended = self.engine.ended.clone();
        if let Some(wakes) = self.wakes.lock().unwrap_or_else(|e| e.into_inner()).take() {
            tokio::spawn(ended.clone().run_until_cancelled_owned(self.clone().send_wakes(wakes)));
        }
        tokio::spawn(ended.clone().run_until_cancelled_owned(self.clone().hand_over()));
        ended.clone().run_until_cancelled_owned(self.listen()).await;
    }

    async fn listen(self: Arc<Self>) {
        let mut listener = loop {
            match self.engine.store.listen(&self.channel).await {
                Ok(listener) => break listener,
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "could not listen to the cluster; trying again in 2 s");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        };
        tracing::info!(cluster = %self.engine.cluster, "joined the cluster");
        self.follow().await;
        if let Err(e) = self.tell("M").await {
            tracing::warn!(error = %format!("{e:#}"), "could not tell the cluster this engine joined");
        }
        // Its lock lost and taken back (claimed again): the coordinator may have given its lanes
        // to the others meanwhile, and plans again when told it's back.
        let (mut held, mut watching) = (self.engine.ownership.watch_held(), true);
        loop {
            let heard = tokio::select! {
                heard = listener.try_recv() => heard,
                changed = held.changed(), if watching => {
                    watching = changed.is_ok();
                    if watching && *held.borrow_and_update() {
                        tracing::info!("holding the interfaces again: telling the cluster");
                        self.follow().await;
                        if let Err(e) = self.tell("M").await {
                            tracing::warn!(error = %format!("{e:#}"), "could not tell the cluster this engine is back");
                        }
                    }
                    continue;
                }
            };
            match heard {
                Ok(Some(n)) => self.heard(n.payload()).await,
                // The connection dropped and came back: what was said meanwhile is lost.
                Ok(None) => {
                    tracing::warn!("the cluster's listening connection dropped; reading this engine's lanes again");
                    self.follow().await;
                    self.interfaces.values().for_each(|r| r.wake.everyone());
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "listening to the cluster failed; trying again in 1 s");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    async fn heard(&self, payload: &str) {
        match payload.split_once('\t').unwrap_or((payload, "")) {
            ("L", _) => self.follow().await,
            ("M", _) => self.membership.send_modify(|n| *n = n.wrapping_add(1)),
            ("W", rest) => {
                let Some((interface, lanes)) = rest.split_once('\t') else { return };
                let Some(running) = self.interfaces.get(interface) else { return };
                for lane in lanes.split(',').filter_map(|l| l.parse::<i32>().ok()) {
                    if running.lanes.runs(lane) {
                        running.wake.local_lane(lane);
                    }
                }
            }
            _ => tracing::debug!(%payload, "unknown cluster notification ignored"),
        }
    }

    /// Read this member's leases and follow them, trying again each second while the database
    /// refuses.
    async fn follow(&self) {
        loop {
            match self.engine.store.my_leases(&self.engine.instance).await {
                Ok((leases, owns)) => return self.apply(&leases, owns),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "could not read this engine's lanes; trying again in 1 s");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn apply(&self, leases: &[Lease], owns: Vec<String>) {
        let mut by_interface: HashMap<&str, Vec<&Lease>> = HashMap::new();
        for lease in leases {
            by_interface.entry(lease.interface.as_str()).or_default().push(lease);
        }
        for (name, running) in &self.interfaces {
            let mine = by_interface.remove(name.as_str()).unwrap_or_default();
            let change = Change::of(&mine, &running.lanes.share().unwrap_or_default(), |l| running.lanes.pending(l));
            if change.is_empty() {
                continue;
            }
            tracing::info!(
                interface = %name, takes = ?change.take, gives_up = ?change.give_up,
                "this engine's lanes changed"
            );
            running.lanes.take(&change.take);
            running.lanes.give_up(&change.give_up);
            running.lanes.release_unread(&change.unread);
            change.take.iter().for_each(|&l| running.wake.local_lane(l));
        }
        self.engine.ownership.set_leads(owns.into_iter().collect());
    }

    /// Hand released lanes over (see the module), retrying each second while the database refuses.
    async fn hand_over(self: Arc<Self>) {
        let mut pending: Vec<(String, i32)> = Vec::new();
        loop {
            tokio::select! {
                _ = self.released.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(1)), if !pending.is_empty() => {}
            }
            for (name, running) in &self.interfaces {
                pending.extend(running.lanes.take_released().into_iter().map(|l| (name.clone(), l)));
            }
            if pending.is_empty() {
                continue;
            }
            match self.engine.store.hand_lanes_over(&self.engine.instance, &pending).await {
                Ok(handed) => {
                    pending.clear();
                    if !handed.is_empty() {
                        tracing::info!(lanes = ?handed, "lanes handed over");
                        if let Err(e) = self.tell("L").await {
                            tracing::warn!(error = %format!("{e:#}"), "could not tell the cluster lanes were handed over");
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %format!("{e:#}"), "could not hand lanes over; trying again in 1 s"),
            }
        }
    }

    /// Send wakes for other members' lanes: whatever was stored while the last statement ran
    /// goes in the next (one statement, one payload per interface and up to `LANES_PER_WAKE`
    /// lanes). A wake that can't be sent is found by the queue check within 30 s.
    async fn send_wakes(self: Arc<Self>, mut wakes: mpsc::UnboundedReceiver<(Arc<str>, i32)>) {
        let mut failing = false;
        while let Some(first) = wakes.recv().await {
            let mut by: BTreeMap<Arc<str>, BTreeSet<i32>> = BTreeMap::new();
            by.entry(first.0).or_default().insert(first.1);
            while let Ok((interface, lane)) = wakes.try_recv() {
                by.entry(interface).or_default().insert(lane);
            }
            let payloads = wake_payloads(&by);
            match self.engine.store.notify_cluster(&self.channel, &payloads).await {
                Ok(()) => failing = false,
                Err(e) if !failing => {
                    failing = true;
                    tracing::warn!(error = %format!("{e:#}"), "could not wake another member: it reads within 30 s (the queue check)");
                }
                Err(_) => {}
            }
        }
    }
}

/// `W` payloads for `by` (interface → lanes).
fn wake_payloads(by: &BTreeMap<Arc<str>, BTreeSet<i32>>) -> Vec<String> {
    let mut payloads = Vec::new();
    for (interface, lanes) in by {
        let lanes: Vec<String> = lanes.iter().map(i32::to_string).collect();
        for chunk in lanes.chunks(LANES_PER_WAKE) {
            payloads.push(format!("W\t{interface}\t{}", chunk.join(",")));
        }
    }
    payloads
}

/// What a member changes for one interface when its leases are read (`Member::apply`).
#[derive(Debug, Default, PartialEq)]
struct Change {
    /// Leased here and not moving: read from now on.
    take: Vec<i32>,
    /// Read here, but moving away or no longer leased here.
    give_up: Vec<i32>,
    /// Leased here and moving away, never read here (nor waiting to be released): nothing in
    /// hand, so released at once.
    unread: Vec<i32>,
}

impl Change {
    fn of(mine: &[&Lease], share: &BTreeSet<i32>, pending: impl Fn(i32) -> bool) -> Self {
        let keep: BTreeSet<i32> = mine.iter().filter(|l| l.moving_to.is_none()).map(|l| l.lane).collect();
        Self {
            take: keep.difference(share).copied().collect(),
            give_up: share.difference(&keep).copied().collect(),
            unread: mine
                .iter()
                .filter(|l| l.moving_to.is_some() && !share.contains(&l.lane) && !pending(l.lane))
                .map(|l| l.lane)
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.take.is_empty() && self.give_up.is_empty() && self.unread.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(lane: i32, moving_to: Option<&str>) -> Lease {
        Lease { interface: "adt".into(), lane, instance: "me".into(), moving_to: moving_to.map(Into::into) }
    }

    #[test]
    fn a_member_takes_what_is_leased_to_it_and_gives_up_what_moves_away() {
        let (a, b, c, d) = (lease(0, None), lease(1, Some("other")), lease(2, Some("other")), lease(3, Some("other")));
        let mine = [&a, &b, &c, &d];
        // Reads 1 and 5 now; 3 was given up already and waits for its workers.
        let change = Change::of(&mine, &[1, 5].into(), |l| l == 3);
        assert_eq!(
            change,
            Change { take: vec![0], give_up: vec![1, 5], unread: vec![2] },
            "0 is new; 1 moves away and 5 is no longer its own; 2 was never read here; 3 is on its way"
        );
        assert!(Change::of(&[&a], &[0].into(), |_| false).is_empty(), "nothing changed");
    }

    #[test]
    fn wakes_are_one_payload_per_interface_within_the_limit() {
        let mut by: BTreeMap<Arc<str>, BTreeSet<i32>> = BTreeMap::new();
        by.insert("adt".into(), [3, 1].into());
        by.insert("orders".into(), (0..LANES_PER_WAKE as i32 + 1).collect());
        let payloads = wake_payloads(&by);
        assert_eq!(payloads[0], "W\tadt\t1,3");
        assert_eq!(payloads.len(), 3, "the long one split");
        assert!(payloads.iter().all(|p| p.len() < 8000));
    }
}
