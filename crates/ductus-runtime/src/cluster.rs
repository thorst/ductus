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
//!   member's lock comes free (it ended).
//! - **Load (1.2.4).** Each worker times the messages it handles, by lane (`Lanes::add_work`:
//!   handling them, not waiting out a retry, a rate limit or a pause). Every `REPORT_EVERY` a
//!   member that did any work says `S`: how much of that time each lane kept its busiest
//!   destination's worker busy (a lane gone quiet: 0, once). Every member keeps the last reports
//!   (`Member::loads`); the coordinator moves lanes by them. A member with nothing to report says
//!   nothing, so an idle cluster sends nothing at all.
//!
//! - **Pauses (1.2.8).** A destination paused or resumed on one member (by a person, or by its
//!   `hold_after`), or a key's, is said with `P`; every member reads the pauses again
//!   (`control::Engine::pauses_changed_elsewhere`) and wakes its workers.
//!
//! All of it goes over one channel per cluster (`ductus_store::cluster_channel`).

use crate::Wake;
use crate::lanes::Lanes;
use crate::ownership::Ownership;
use ductus_store::{Lease, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

/// At most this many lanes in one wake or load report (a notification's payload is limited to
/// 8,000 bytes).
const LANES_PER_WAKE: usize = 400;

/// How often a member that did any work reports how busy its lanes kept their workers (`S`).
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// A lane's last report is forgotten after this long (its member ended, or it went quiet and its
/// member had nothing more to say about it): three reports missed.
pub const REPORT_KEPT: Duration = Duration::from_secs(30);

/// How busy one lane keeps its worker, as its reader last said.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneLoad {
    /// The member that reads it.
    pub reader: String,
    /// The share of the report's time its busiest destination's worker spent on its messages,
    /// 0 to 1.
    pub busy: f64,
}

/// What the members last reported (`S`, kept `REPORT_KEPT`): what the coordinator moves lanes by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loads {
    /// Each reported interface's workers per destination: lane `l` is read by worker `l % slots`.
    pub slots: HashMap<String, u32>,
    /// Each reported lane, by `(interface, lane)`.
    pub lanes: HashMap<(String, i32), LaneLoad>,
}

impl Loads {
    /// How busy `lane` keeps its worker (0 when nobody reported it: quiet).
    pub fn busy(&self, interface: &str, lane: i32) -> f64 {
        self.lanes.get(&(interface.to_string(), lane)).map_or(0.0, |l| l.busy)
    }
}

/// What the community edition says to `--cluster`.
pub const NOT_IN_THIS_BUILD: &str = "clusters (`ductus run --cluster`) are part of the official build (getductus.com), \
     which runs the same engine and keeps this database as it is; in the community edition, run each interface on \
     one engine, with a standby started by hand for when it ends (docs/operate/high-availability.md)";

/// What a member of `cluster` says to a change in place (a deploy through the API, `ductus handover
/// --in-place`): its lanes and interfaces are the cluster's, so it changes only by a handover (1.2.6).
pub fn changes_refused(cluster: &str) -> String {
    format!(
        "this engine is a member of cluster `{cluster}`: it changes only by a handover, never in place. Put the new \
         project or binary on each member, then hand the members over one at a time (`systemctl reload`, or `ductus \
         handover`): each new engine joins the cluster beside the old one, which then stops; its lanes move to the \
         other members meanwhile"
    )
}

/// What a cluster member does (1.2.5, `ductus run --role`): separate tiers are pools of members
/// with a role each, nothing more.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    /// Listens, stores, and reads the lanes the coordinator leases it.
    #[default]
    Both,
    /// Listens and stores (its interfaces' listeners, file pickup and schedules); reads no lane, so
    /// it sends nothing and runs no code but what intake runs (key functions, respond mode).
    Intake,
    /// Reads the lanes the coordinator leases it; listens for nothing, and runs no file pickup,
    /// schedule or respond-mode interface.
    Deliver,
}

impl Role {
    /// As `engines.role` keeps it: None for both.
    pub fn as_db(self) -> Option<&'static str> {
        match self {
            Role::Both => None,
            Role::Intake => Some(ductus_store::INTAKE),
            Role::Deliver => Some(ductus_store::DELIVER),
        }
    }

    /// It listens, stores, and may lead file pickup and schedules.
    pub fn takes_input(self) -> bool {
        self != Role::Deliver
    }
}

impl std::str::FromStr for Role {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "intake" => Ok(Role::Intake),
            "deliver" => Ok(Role::Deliver),
            "both" => Ok(Role::Both),
            _ => {
                Err(format!("`{s}`: a role is `intake` (listen and store), `deliver` (read lanes and send) or `both`"))
            }
        }
    }
}

/// The interfaces a member of a cluster runs, of the project's (1.2.5): those of its `pools` (none
/// given: `default`, the pool of interfaces without `pool:`), less respond-mode ones on a member that
/// only delivers (they answer requests, and it listens for none). Refuses a member left with
/// nothing to run, naming the pools there are.
pub fn member_runs(
    configs: Vec<ductus_core::InterfaceConfig>,
    pools: &[String],
    role: Role,
) -> anyhow::Result<Vec<ductus_core::InterfaceConfig>> {
    use ductus_core::config::DEFAULT_POOL;
    let mine = |pool: &str| if pools.is_empty() { pool == DEFAULT_POOL } else { pools.iter().any(|p| p == pool) };
    let all: std::collections::BTreeSet<String> = configs.iter().map(|c| c.pool().to_string()).collect();
    let total = configs.len();
    let runs: Vec<_> =
        configs.into_iter().filter(|c| mine(c.pool()) && (role.takes_input() || !c.responds())).collect();
    let named = if pools.is_empty() { DEFAULT_POOL.to_string() } else { pools.join(", ") };
    if runs.is_empty() {
        anyhow::bail!(
            "this member runs no interface: none of the project's is in its pools ({named}{}); the project's pools: {} \
             (an interface's `pool:`; one without is in `default`)",
            if role.takes_input() { "" } else { ", less respond-mode ones: it only delivers" },
            all.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    if runs.len() < total {
        tracing::info!(
            pools = %named, role = ?role, runs = runs.len(), of = total,
            "this member runs its pools' interfaces only: the cluster's members in other pools run the rest"
        );
    }
    Ok(runs)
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
            reports: Default::default(),
            reported: watch::Sender::new(0),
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
    /// Notified on `P` (another member changed a pause): the engine reads the pauses again.
    pub pauses: Arc<Notify>,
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
    /// The members' load reports as heard (`S`), each lane's with when it was heard.
    reports: std::sync::Mutex<Reports>,
    /// Bumped when a report is heard.
    reported: watch::Sender<u64>,
}

type WakesIn = mpsc::UnboundedReceiver<(Arc<str>, i32)>;

#[derive(Debug, Default)]
struct Reports {
    slots: HashMap<String, u32>,
    lanes: HashMap<(String, i32), (LaneLoad, Instant)>,
}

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

    /// Wake every worker of this member's interfaces: they read their lanes again (after the
    /// pauses changed elsewhere: a resumed key's messages are pending again).
    pub fn wake_everyone(&self) {
        self.interfaces.values().for_each(|r| r.wake.everyone());
    }

    /// Changes when a member says it started (`M`).
    pub fn membership(&self) -> watch::Receiver<u64> {
        self.membership.subscribe()
    }

    /// What the members reported in the last `REPORT_KEPT` (see the module).
    pub fn loads(&self) -> Loads {
        let mut reports = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        reports.lanes.retain(|_, (_, heard)| heard.elapsed() < REPORT_KEPT);
        Loads {
            slots: reports.slots.clone(),
            lanes: reports.lanes.iter().map(|(k, (load, _))| (k.clone(), load.clone())).collect(),
        }
    }

    /// Changes when a member's load report is heard (`S`).
    pub fn watch_loads(&self) -> watch::Receiver<u64> {
        self.reported.subscribe()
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
        tokio::spawn(ended.clone().run_until_cancelled_owned(self.clone().report()));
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
                    self.engine.pauses.notify_one();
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
            ("P", _) => self.engine.pauses.notify_one(),
            ("W", rest) => {
                let Some((interface, lanes)) = rest.split_once('\t') else { return };
                let Some(running) = self.interfaces.get(interface) else { return };
                for lane in lanes.split(',').filter_map(|l| l.parse::<i32>().ok()) {
                    if running.lanes.runs(lane) {
                        running.wake.local_lane(lane);
                    }
                }
            }
            ("S", rest) => {
                let Some(report) = Report::parse(rest) else { return };
                let mut reports = self.reports.lock().unwrap_or_else(|e| e.into_inner());
                let heard = Instant::now();
                reports.slots.insert(report.interface.clone(), report.slots);
                for (lane, busy) in report.lanes {
                    let load = LaneLoad { reader: report.reader.clone(), busy };
                    reports.lanes.insert((report.interface.clone(), lane), (load, heard));
                }
                drop(reports);
                self.reported.send_modify(|n| *n = n.wrapping_add(1));
            }
            _ => tracing::debug!(%payload, "unknown cluster notification ignored"),
        }
    }

    /// Every `REPORT_EVERY`, say how busy this member's lanes kept their workers (`S`), if they
    /// did anything; a report that can't be sent is dropped (the next one says what's true then).
    async fn report(self: Arc<Self>) {
        let (mut since, mut failing) = (Instant::now(), false);
        // The lanes each interface's last report said were busy: one gone quiet is said once, as
        // 0, so the coordinator doesn't go on by its old load.
        let mut busy: HashMap<&str, BTreeSet<i32>> = HashMap::new();
        loop {
            tokio::time::sleep(REPORT_EVERY).await;
            let window = since.elapsed();
            since = Instant::now();
            let mut payloads = Vec::new();
            for (name, running) in &self.interfaces {
                let work = running.lanes.take_work();
                let mut report = Report::of(&self.engine.instance, name, running.lanes.slots(), &work, window);
                let said: BTreeSet<i32> = report.lanes.iter().map(|(lane, _)| *lane).collect();
                for &quiet in busy.get(name.as_str()).into_iter().flatten().filter(|l| !said.contains(l)) {
                    report.lanes.push((quiet, 0.0));
                }
                report.lanes.sort_by_key(|(lane, _)| *lane);
                busy.insert(name, said);
                payloads.extend(report.payloads());
            }
            if payloads.is_empty() {
                continue;
            }
            match self.engine.store.notify_cluster(&self.channel, &payloads).await {
                Ok(()) => failing = false,
                Err(e) if !failing => {
                    failing = true;
                    tracing::warn!(error = %format!("{e:#}"), "could not tell the cluster how busy this engine's lanes are");
                }
                Err(_) => {}
            }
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

/// One interface's load report (`S`): `S\t<reader>\t<interface>\t<slots>\t<lane>:<permille>,…`,
/// each lane's busy share in thousandths. Lanes under a thousandth aren't said (quiet), but for a 0 in
/// the report after one that said they were busy.
#[derive(Debug, PartialEq)]
struct Report {
    reader: String,
    interface: String,
    slots: u32,
    lanes: Vec<(i32, f64)>,
}

impl Report {
    /// From the time workers spent on each lane (`Lanes::take_work`) over `window`.
    fn of(reader: &str, interface: &str, slots: u32, work: &BTreeMap<i32, Duration>, window: Duration) -> Self {
        let window = window.as_secs_f64().max(0.001);
        let lanes = work
            .iter()
            .map(|(&lane, took)| (lane, (took.as_secs_f64() / window).min(1.0)))
            .filter(|(_, busy)| *busy >= 0.0005)
            .collect();
        Self { reader: reader.to_string(), interface: interface.to_string(), slots, lanes }
    }

    fn payloads(&self) -> Vec<String> {
        let lanes: Vec<String> =
            self.lanes.iter().map(|(lane, busy)| format!("{lane}:{}", (busy * 1000.0).round() as u32)).collect();
        lanes
            .chunks(LANES_PER_WAKE)
            .map(|chunk| format!("S\t{}\t{}\t{}\t{}", self.reader, self.interface, self.slots, chunk.join(",")))
            .collect()
    }

    /// From a payload without its `S\t`; `None` if it isn't one.
    fn parse(rest: &str) -> Option<Self> {
        let mut parts = rest.splitn(4, '\t');
        let (reader, interface) = (parts.next()?.to_string(), parts.next()?.to_string());
        let slots = parts.next()?.parse().ok()?;
        let lanes = parts
            .next()?
            .split(',')
            .filter_map(|l| {
                let (lane, permille) = l.split_once(':')?;
                Some((lane.parse().ok()?, f64::from(permille.parse::<u32>().ok()?.min(1000)) / 1000.0))
            })
            .collect();
        Some(Self { reader, interface, slots, lanes })
    }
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
        Lease {
            interface: "adt".into(),
            lane,
            instance: "me".into(),
            moving_to: moving_to.map(Into::into),
            since: chrono::Utc::now(),
        }
    }

    fn interface(name: &str, extra: &str) -> ductus_core::InterfaceConfig {
        serde_yaml_ng::from_str(&format!("name: {name}\n{extra}\ndestinations: {{ f: {{ file: {{ dir: o }} }} }}\n"))
            .unwrap()
    }

    #[test]
    fn a_member_runs_its_pools_interfaces_and_one_that_only_delivers_answers_no_requests() {
        let project = || {
            vec![
                interface("adt", "source: { mllp: { port: 1 } }\npool: epic"),
                interface("labs", "source: { mllp: { port: 2 } }"),
                interface("lookup", "source: { http: { port: 3, path: /p, mode: respond } }\nscript: t.ts"),
            ]
        };
        let names = |pools: &[&str], role| -> Vec<String> {
            let pools: Vec<String> = pools.iter().map(|p| p.to_string()).collect();
            member_runs(project(), &pools, role).unwrap().into_iter().map(|c| c.name).collect()
        };
        assert_eq!(names(&[], Role::Both), ["labs", "lookup"], "no `--pool`: the pool `default`");
        assert_eq!(names(&["default"], Role::Both), ["labs", "lookup"]);
        assert_eq!(names(&["epic"], Role::Both), ["adt"]);
        assert_eq!(names(&["default", "epic"], Role::Intake), ["adt", "labs", "lookup"]);
        assert_eq!(names(&[], Role::Deliver), ["labs"], "respond mode only answers requests");
        let none = member_runs(project(), &["billing".to_string()], Role::Both).unwrap_err();
        assert_eq!(
            format!("{none:#}"),
            "this member runs no interface: none of the project's is in its pools (billing); the project's pools: \
             default, epic (an interface's `pool:`; one without is in `default`)"
        );
        let only_respond =
            vec![interface("lookup", "source: { http: { port: 3, path: /p, mode: respond } }\nscript: t.ts")];
        assert!(
            format!("{:#}", member_runs(only_respond, &[], Role::Deliver).unwrap_err()).contains("it only delivers")
        );
    }

    #[test]
    fn a_role_is_intake_deliver_or_both() {
        assert_eq!("intake".parse::<Role>().unwrap().as_db(), Some("intake"));
        assert_eq!("deliver".parse::<Role>().unwrap().as_db(), Some("deliver"));
        assert_eq!("both".parse::<Role>().unwrap(), Role::Both);
        assert!(!Role::Deliver.takes_input() && Role::Intake.takes_input() && Role::Both.takes_input());
        assert!("ingest".parse::<Role>().unwrap_err().contains("`intake` (listen and store)"));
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
    fn a_load_report_says_each_busy_lane_in_thousandths_and_reads_back() {
        let work: BTreeMap<i32, Duration> = [
            (0, Duration::from_millis(2_500)), // a quarter of 10 s
            (1, Duration::from_micros(100)),   // under a thousandth: quiet, not said
            (7, Duration::from_secs(12)),      // more than the window (rounding): all of it
        ]
        .into();
        let report = Report::of("e1", "adt", 4, &work, Duration::from_secs(10));
        let payloads = report.payloads();
        assert_eq!(payloads, vec!["S\te1\tadt\t4\t0:250,7:1000".to_string()]);
        let back = Report::parse(payloads[0].strip_prefix("S\t").unwrap()).unwrap();
        assert_eq!(back, Report { lanes: vec![(0, 0.25), (7, 1.0)], ..report });
        assert!(Report::of("e1", "adt", 4, &BTreeMap::new(), REPORT_EVERY).payloads().is_empty(), "idle: nothing");
        assert_eq!(Report::parse("e1\tadt\tfour\t0:1"), None, "not a report");
        // Many lanes: split within the payload limit.
        let many: BTreeMap<i32, Duration> = (0..1000).map(|l| (l, Duration::from_secs(1))).collect();
        let payloads = Report::of("e1", "adt", 1, &many, Duration::from_secs(10)).payloads();
        assert!(payloads.len() == 3 && payloads.iter().all(|p| p.len() < 8000));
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
