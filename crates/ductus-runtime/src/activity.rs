//! Monitoring state that survives restarts and failover: when each interface last received
//! something and each destination last sent or failed (kept in `stats.rs` as it happens, saved
//! here every few seconds), and destinations and their keys paused on purpose (saved at once).
//!
//! Saving is one task and at most three statements every `SAVE_EVERY`, whatever the traffic (the
//! last-seen times, and since 1.3.5 what was stored by type, `message_days`; none while idle): the
//! cost doesn't grow with volume, and a crash loses at most those seconds of "last seen" and of
//! counts.
//!
//! The same task samples each destination's counts (`Trends`): the last few minutes' rates for
//! the diagnosis, and, at the end of each hour, what's normal for that hour of the week (saved,
//! one statement an hour), and each isolate's heap (`Isolates::sample`: whether what it keeps
//! rises hour after hour; in memory only).

use crate::stats::{DestinationStats, InterfaceStats};
use anyhow::Result;
use chrono::{DateTime, Utc};
use ductus_core::monitor::{Baseline, Recent, hour_of_week};
use ductus_core::zone::Zone;
use ductus_store::{BaselineRow, DestinationId, KeyPause, PauseRow, Seen, Store};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const SAVE_EVERY: Duration = Duration::from_secs(5);
/// How far back "recent" rates look: long enough to smooth a few slow sends, short enough to
/// show a change within minutes.
const WINDOW: Duration = Duration::from_secs(300);
/// An hour is learned from only if the engine watched at least this much of it (one that
/// started a minute before the hour ended says nothing about the hour).
const LEARN_FROM: Duration = Duration::from_secs(15 * 60);

/// One destination's counts at a moment.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    at: DateTime<Utc>,
    /// The interface's (every message goes to each of its destinations).
    received: u64,
    done: u64,
    sends: u64,
    send_time: Duration,
}

impl Sample {
    fn of(received: u64, d: &DestinationStats, at: DateTime<Utc>) -> Self {
        Self { at, received, done: d.done(), sends: d.send.count(), send_time: d.send.sum() }
    }
}

/// A destination's recent rates and its normal per hour of the week.
#[derive(Debug)]
pub struct Trends {
    samples: VecDeque<Sample>,
    /// When it last finished a message (or when watching started).
    progress: DateTime<Utc>,
    /// The first sample of the hour being watched.
    hour_start: Option<Sample>,
    pub baseline: Baseline,
    /// Whose clock the hours of the week are (ductus.yaml's `timezone`).
    zone: Zone,
}

impl Trends {
    pub fn new(baseline: Baseline, now: DateTime<Utc>, zone: Zone) -> Self {
        Self { samples: VecDeque::new(), progress: now, hour_start: None, baseline, zone }
    }

    /// Add a sample; returns true when an hour ended and the baseline learned from it.
    fn sample(&mut self, s: Sample) -> bool {
        if self.samples.back().is_some_and(|last| s.done > last.done) {
            self.progress = s.at;
        }
        let mut learned = false;
        match (self.hour_start, self.samples.back()) {
            (Some(start), Some(&last)) if hour_of_week(s.at, self.zone) != hour_of_week(start.at, self.zone) => {
                // `last` is the hour's last sample: the hour ran from `start` to it.
                let watched = (last.at - start.at).to_std().unwrap_or_default();
                if watched >= LEARN_FROM {
                    let minutes = watched.as_secs_f64() / 60.0;
                    let inflow = (last.received - start.received) as f64 / minutes;
                    let sends = last.sends - start.sends;
                    let send_ms =
                        (sends > 0).then(|| (last.send_time - start.send_time).as_secs_f64() * 1000.0 / sends as f64);
                    self.baseline.learn(hour_of_week(start.at, self.zone), inflow, send_ms);
                    learned = true;
                }
                self.hour_start = Some(s);
            }
            (None, _) => self.hour_start = Some(s),
            _ => {}
        }
        self.samples.push_back(s);
        while self.samples.front().is_some_and(|f| s.at - f.at > chrono::Duration::from_std(WINDOW).unwrap_or_default())
        {
            self.samples.pop_front();
        }
        learned
    }

    /// The last few minutes (none until there's half a minute of samples).
    pub fn recent(&self, now: DateTime<Utc>) -> Option<Recent> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let covered = (last.at - first.at).to_std().ok()?;
        if covered < Duration::from_secs(30) {
            return None;
        }
        let sends = last.sends - first.sends;
        Some(Recent {
            minutes: covered.as_secs_f64() / 60.0,
            received: last.received - first.received,
            done: last.done - first.done,
            send_ms: (sends > 0).then(|| (last.send_time - first.send_time).as_secs_f64() * 1000.0 / sends as f64),
            since_progress: (now - self.progress).to_std().unwrap_or_default(),
        })
    }
}

/// A destination paused on purpose: who did it and when, and why once someone says.
#[derive(Debug, Clone, PartialEq)]
pub struct Paused {
    pub at: DateTime<Utc>,
    pub by: String,
    pub reason: Option<String>,
    pub reason_by: Option<String>,
    pub reason_at: Option<DateTime<Utc>>,
}

impl Paused {
    pub fn from_row(row: PauseRow) -> Option<Self> {
        Some(Self {
            at: row.paused_at?,
            by: row.paused_by.unwrap_or_default(),
            reason: row.pause_reason,
            reason_by: row.reason_by,
            reason_at: row.reason_at,
        })
    }
}

/// A destination's pause switch, shared by its workers (every slot) and the API, and its keys
/// paused (`KeyPauses`).
#[derive(Debug, Default)]
pub struct Pause {
    switch: watch::Sender<Option<Paused>>,
    keys: RwLock<KeyPauses>,
    /// The cluster's channel once the engine joined one (shared by every switch: `Activity`'s).
    cluster: Cluster,
}

/// The channel of the engine's cluster, set when it joins one (1.2.8): a pause or resume is told
/// to the other members (`P`), and each reads the pauses again (`Activity::refresh_pauses`).
pub type Cluster = Arc<std::sync::OnceLock<String>>;

/// A destination's paused keys, and how many pauses have ended since the engine started.
///
/// The count is what keeps a key's order across a resume: a worker notes it before reading its
/// lanes, and reads them again when it has changed (`KeyCheck::Ended`) instead of sending what
/// it read, since the resume may have put the key's earlier messages back ahead of it. A pause
/// ends here only after the database has put them back, and the map and the count change
/// together, under one lock.
#[derive(Debug, Default)]
pub struct KeyPauses {
    keys: HashMap<String, KeyPause>,
    ended: u64,
}

/// What a worker should do with a message, by its key (`Pause::check_key`).
#[derive(Debug, PartialEq)]
pub enum KeyCheck {
    /// Send it as usual.
    Go,
    /// Its key is paused: hold it.
    Hold,
    /// Its key is paused to quarantine its messages: quarantine it, with this reason.
    Quarantine(String),
    /// A key pause ended since the worker read its lanes: read them again first.
    Ended,
}

impl Pause {
    pub fn get(&self) -> Option<Paused> {
        self.switch.borrow().clone()
    }

    pub fn is_paused(&self) -> bool {
        self.switch.borrow().is_some()
    }

    /// Tell the cluster's other members that this destination's pauses changed (a pause, a resume,
    /// a key's), once the change is saved; nothing outside a cluster. A notice that can't be sent
    /// is said in the log: the other members learn at their next start or takeover.
    pub async fn tell(&self, store: &Store) {
        let Some(channel) = self.cluster.get() else { return };
        if let Err(e) = store.notify_cluster(channel, &["P".to_string()]).await {
            tracing::warn!(error = %format!("{e:#}"), "could not tell the cluster's other members about a pause");
        }
    }

    /// Set from a stored row (all `None`: not paused).
    pub fn set(&self, row: PauseRow) {
        self.switch.send_replace(Paused::from_row(row));
    }

    /// Returns once the destination isn't paused (at once if it isn't).
    pub async fn until_resumed(&self) {
        let mut state = self.switch.subscribe();
        let _ = state.wait_for(Option::is_none).await;
    }

    /// How many key pauses have ended: noted by a worker before it reads its lanes.
    pub fn keys_ended(&self) -> u64 {
        read(&self.keys).ended
    }

    /// What to do with a message of `key`, read when `ended` key pauses had ended.
    pub fn check_key(&self, key: Option<&str>, ended: u64) -> KeyCheck {
        let keys = read(&self.keys);
        if keys.ended != ended {
            return KeyCheck::Ended;
        }
        match key.and_then(|k| keys.keys.get(k)) {
            None => KeyCheck::Go,
            Some(p) if p.quarantine => KeyCheck::Quarantine(match &p.reason {
                Some(reason) => format!("key `{}` is paused to quarantine its messages: {reason}", p.key),
                None => format!("key `{}` is paused to quarantine its messages", p.key),
            }),
            Some(_) => KeyCheck::Hold,
        }
    }

    /// The paused keys, by key.
    pub fn key_pauses(&self) -> Vec<KeyPause> {
        let mut pauses: Vec<KeyPause> = read(&self.keys).keys.values().cloned().collect();
        pauses.sort_by(|a, b| a.key.cmp(&b.key));
        pauses
    }

    /// Paused keys past their `until` at `now`.
    pub fn expired_keys(&self, now: DateTime<Utc>) -> Vec<String> {
        read(&self.keys).keys.values().filter(|p| p.until.is_some_and(|u| u <= now)).map(|p| p.key.clone()).collect()
    }

    /// A key paused (or its pause changed), as stored.
    pub fn key_paused(&self, pause: KeyPause) {
        write(&self.keys).keys.insert(pause.key.clone(), pause);
    }

    /// A key's pause ended, once the database has put back what it held.
    pub fn key_resumed(&self, key: &str) {
        let mut keys = write(&self.keys);
        keys.keys.remove(key);
        keys.ended += 1;
    }

    /// Set every key pause from what's stored (at start, and when taking over).
    pub fn set_keys(&self, pauses: impl IntoIterator<Item = KeyPause>) {
        let mut keys = write(&self.keys);
        let before = keys.keys.len();
        keys.keys = pauses.into_iter().map(|p| (p.key.clone(), p)).collect();
        if before > 0 {
            keys.ended += 1; // some may have ended elsewhere
        }
    }
}

/// An interface to watch: its counts (with their last-seen times) and its destinations', in
/// `config.destinations()` order.
#[derive(Clone)]
pub struct Watched {
    pub stats: Arc<InterfaceStats>,
    pub destinations: Vec<(DestinationId, Arc<DestinationStats>)>,
}

type TrendsById = HashMap<DestinationId, Arc<Mutex<Trends>>>;

/// What was loaded at startup, and what a deploy in place adds (`Activity::watch`).
pub struct Activity {
    /// When an engine first ran each interface: deadlines before it don't count
    /// (`watched_since`).
    since: RwLock<HashMap<String, DateTime<Utc>>>,
    /// Every destination's pause switch.
    pauses: RwLock<HashMap<DestinationId, Arc<Pause>>>,
    /// Every destination's recent rates and normal (the saver samples them).
    trends: Arc<RwLock<TrendsById>>,
    /// The interfaces the saver samples and saves.
    watched: Arc<Mutex<Vec<Watched>>>,
    store: Store,
    /// The task that saves them (see `saved`).
    saver: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The isolates the saver samples too, once the engine has them (`watch_heaps`).
    heaps: Arc<std::sync::OnceLock<Arc<crate::stats::Isolates>>>,
    /// ductus.yaml's `timezone`: whose clock the hours of the week are.
    zone: Zone,
    /// The cluster's channel once the engine joined one (every pause switch shares it).
    cluster: Cluster,
}

impl Activity {
    /// The engine joined a cluster (1.2.8): pauses made here are told to the other members.
    pub fn join_cluster(&self, channel: String) {
        let _ = self.cluster.set(channel);
    }

    /// A destination's last few minutes, and what's normal now: (recent, inflow per minute, send ms).
    pub fn trend(&self, destination: DestinationId, now: DateTime<Utc>) -> (Option<Recent>, Option<f64>, Option<f64>) {
        let Some(trends) = read(&self.trends).get(&destination).cloned() else { return (None, None, None) };
        let t = lock(&trends);
        let hour = hour_of_week(now, self.zone);
        (t.recent(now), t.baseline.inflow(hour), t.baseline.send_ms(hour))
    }

    /// A destination's pause switch (shared by its workers and the API); None for one that isn't
    /// watched here.
    pub fn pause(&self, destination: DestinationId) -> Option<Arc<Pause>> {
        read(&self.pauses).get(&destination).cloned()
    }
}

fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|p| p.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|p| p.into_inner())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// What's stored for `w`'s destinations (`by_id`) put into their counts: last sent, last error,
/// pause and what's normal. Returns each one's pause switch and trends.
fn load_destinations(
    w: &Watched,
    by_id: &mut HashMap<DestinationId, ductus_store::DestinationActivity>,
    now: DateTime<Utc>,
    zone: Zone,
    cluster: &Cluster,
) -> Vec<(DestinationId, Arc<Pause>, Arc<Mutex<Trends>>)> {
    w.destinations
        .iter()
        .map(|(id, stats)| {
            let pause = Arc::new(Pause { cluster: cluster.clone(), ..Default::default() });
            let mut baseline = Baseline::default();
            if let Some(stored) = by_id.get_mut(id) {
                baseline = Baseline::from_stored(stored.baseline_inflow.take(), stored.baseline_send_ms.take());
                if let Some(t) = stored.last_sent {
                    stats.last_sent.at(t);
                }
                if let (Some(at), Some(error)) = (stored.last_error_at, &stored.last_error) {
                    *lock(&stats.last_error) = Some((at, error.clone()));
                }
                pause.set(stored.pause.clone());
                if let Some(p) = pause.get() {
                    tracing::warn!(interface = %w.stats.name, destination = %stats.name, by = %p.by, since = %p.at, "destination is paused: nothing is sent until `ductus resume`");
                }
            }
            (*id, pause, Arc::new(Mutex::new(Trends::new(baseline, now, zone))))
        })
        .collect()
}

impl Activity {
    /// Load what's stored into the counts' last-seen times and the pause switches, then save
    /// changes every few seconds until `stop` (and once more then). `zone`: whose clock the
    /// hours of the week are.
    pub async fn start(store: Store, watched: Vec<Watched>, stop: CancellationToken, zone: Zone) -> Result<Self> {
        let names: Vec<&str> = watched.iter().map(|w| w.stats.name.as_str()).collect();
        let ids: Vec<DestinationId> = watched.iter().flat_map(|w| w.destinations.iter().map(|(id, _)| *id)).collect();
        // Both before any worker reads: a paused key's messages mustn't go out at start.
        let ((interfaces, destinations), key_pauses) =
            tokio::try_join!(store.activity(&names, &ids), store.key_pauses(&ids))?;
        let mut by_id: HashMap<DestinationId, _> = destinations.into_iter().map(|d| (d.destination_id, d)).collect();
        let mut pauses = HashMap::new();
        let mut trends = HashMap::new();
        let now = Utc::now();
        let cluster = Cluster::default();
        for w in &watched {
            for (id, pause, trend) in load_destinations(w, &mut by_id, now, zone, &cluster) {
                pause.set_keys(key_pauses.iter().filter(|k| k.destination_id == id).cloned());
                pauses.insert(id, pause);
                trends.insert(id, trend);
            }
        }
        let mut watched_since = HashMap::new();
        for i in interfaces {
            if let Some(w) = watched.iter().find(|w| w.stats.name == i.interface)
                && let Some(t) = i.last_received
            {
                w.stats.last_received.at(t);
            }
            watched_since.insert(i.interface, i.watched_since);
        }
        let trends = Arc::new(RwLock::new(trends));
        let watched = Arc::new(Mutex::new(watched));
        let heaps = Arc::new(std::sync::OnceLock::new());
        let saver = tokio::spawn(save(store.clone(), watched.clone(), trends.clone(), heaps.clone(), stop));
        Ok(Self {
            since: RwLock::new(watched_since),
            pauses: RwLock::new(pauses),
            trends,
            watched,
            store,
            saver: Mutex::new(Some(saver)),
            heaps,
            zone,
            cluster,
        })
    }

    /// Sample these isolates too from now on (the worker threads' registry, made after the
    /// activity is loaded). Set once; a second call is ignored.
    pub fn watch_heaps(&self, isolates: Arc<crate::stats::Isolates>) {
        let _ = self.heaps.set(isolates);
    }

    /// Watch `w` from now on in place of the interface of its name (a deploy in place that adds
    /// or removes destinations, or adds the interface). A destination new here gets what's stored
    /// for it first (a pause, last sent and error, what's normal): its workers start paused if it
    /// was; an interface new here, when it last received and since when it is watched. Removed
    /// destinations are no longer sampled or saved; their switches stay (nothing reaches them).
    pub async fn watch(&self, w: Watched) -> Result<()> {
        let new: Vec<DestinationId> = {
            let pauses = read(&self.pauses);
            w.destinations.iter().map(|(id, _)| *id).filter(|id| !pauses.contains_key(id)).collect()
        };
        let new_interface = !lock(&self.watched).iter().any(|o| o.stats.name == w.stats.name);
        if new_interface || !new.is_empty() {
            let names: &[&str] = if new_interface { &[w.stats.name.as_str()] } else { &[] };
            let (interfaces, stored) = self.store.activity(names, &new).await?;
            for i in interfaces {
                if let Some(t) = i.last_received {
                    w.stats.last_received.at(t);
                }
                write(&self.since).insert(i.interface, i.watched_since);
            }
            let mut by_id: HashMap<DestinationId, _> = stored.into_iter().map(|d| (d.destination_id, d)).collect();
            let fresh = Watched {
                stats: w.stats.clone(),
                destinations: w.destinations.iter().filter(|(id, _)| new.contains(id)).cloned().collect(),
            };
            let loaded = load_destinations(&fresh, &mut by_id, Utc::now(), self.zone, &self.cluster);
            let (mut pauses, mut trends) = (write(&self.pauses), write(&self.trends));
            for (id, pause, trend) in loaded {
                pauses.entry(id).or_insert(pause);
                trends.entry(id).or_insert(trend);
            }
        }
        let mut watched = lock(&self.watched);
        match watched.iter_mut().find(|o| o.stats.name == w.stats.name) {
            Some(old) => *old = w,
            None => watched.push(w),
        }
        Ok(())
    }

    /// Watch interface `name` no more (a deploy in place removed it): its last activity saved
    /// now (the saver saves only what it watches), then no longer sampled or saved. Its
    /// destinations' switches stay: one added again later finds its pause as it was.
    pub async fn unwatch(&self, name: &str) -> Result<()> {
        let removed = {
            let mut watched = lock(&self.watched);
            let Some(at) = watched.iter().position(|w| w.stats.name == name) else { return Ok(()) };
            watched.remove(at)
        };
        let received: Vec<(&str, DateTime<Utc>)> =
            removed.stats.last_received.get().map(|t| (name, t)).into_iter().collect();
        let seen: Vec<Seen> = removed
            .destinations
            .iter()
            .map(|(id, s)| Seen { destination: *id, last_sent: s.last_sent.get(), last_error: s.last_error() })
            .collect();
        save_tallies(&self.store, std::iter::once(&removed.stats)).await;
        self.store.save_activity(&received, &seen).await
    }

    /// When an engine first ran `interface` (deadlines before it don't count); None for one
    /// never watched here.
    pub fn watched_since(&self, interface: &str) -> Option<DateTime<Utc>> {
        read(&self.since).get(interface).copied()
    }

    /// Nothing watched and nothing saved: for tests that never reach the store.
    #[cfg(test)]
    pub(crate) fn idle(store: Store, pauses: impl IntoIterator<Item = DestinationId>) -> Self {
        let pauses = pauses.into_iter().map(|id| (id, Arc::default())).collect();
        Self {
            since: Default::default(),
            pauses: RwLock::new(pauses),
            trends: Default::default(),
            watched: Default::default(),
            store,
            saver: Mutex::new(None),
            heaps: Default::default(),
            zone: Zone::Server,
            cluster: Default::default(),
        }
    }

    /// Read the pauses again: a takeover's, once the engine it took over from let go (a
    /// destination paused or resumed there meanwhile is so here too).
    pub async fn refresh_pauses(&self, store: &Store) -> Result<()> {
        let ids: Vec<DestinationId> = read(&self.pauses).keys().copied().collect();
        let ((_, destinations), key_pauses) = tokio::try_join!(store.activity(&[], &ids), store.key_pauses(&ids))?;
        for d in destinations {
            if let Some(pause) = self.pause(d.destination_id) {
                pause.set(d.pause);
                pause.set_keys(key_pauses.iter().filter(|k| k.destination_id == d.destination_id).cloned());
            }
        }
        Ok(())
    }

    /// After the engine's stop: wait for the last save.
    pub async fn saved(&self) {
        let saver = lock(&self.saver).take();
        if let Some(saver) = saver {
            let _ = saver.await;
        }
    }
}

/// What the interfaces stored since the last save, by type, added to today's `message_days`
/// (1.3.5): one statement, and none when nothing was stored. A failed write puts the counts
/// back, to be tried with the next.
async fn save_tallies<'a>(store: &Store, stats: impl Iterator<Item = &'a Arc<InterfaceStats>>) {
    let taken: Vec<(&Arc<InterfaceStats>, crate::stats::Tally)> =
        stats.map(|s| (s, s.take_tally())).filter(|(_, t)| !t.is_empty()).collect();
    if taken.is_empty() {
        return;
    }
    let rows: Vec<ductus_store::Tallied> = taken
        .iter()
        .flat_map(|(s, t)| {
            t.iter().map(|(kind, (messages, bytes))| ductus_store::Tallied {
                interface: s.name.clone(),
                message_type: kind.clone(),
                messages: *messages as i64,
                bytes: *bytes as i64,
            })
        })
        .collect();
    if let Err(e) = store.add_message_days(&rows).await {
        tracing::warn!(error = %format!("{e:#}"), "saving the day's message counts failed");
        for (s, t) in taken {
            s.untake_tally(t);
        }
    }
}

/// Every few seconds, sample each destination's counts and each isolate's heap, and save the
/// last-seen times that changed; once an hour, save what was learned about each destination.
async fn save(
    store: Store,
    watching: Arc<Mutex<Vec<Watched>>>,
    trends: Arc<RwLock<TrendsById>>,
    heaps: Arc<std::sync::OnceLock<Arc<crate::stats::Isolates>>>,
    stop: CancellationToken,
) {
    let mut unsaved: Vec<BaselineRow> = Vec::new();
    // What was saved last (or loaded): only changes are written.
    let mut received: HashMap<String, Option<DateTime<Utc>>> = HashMap::new();
    // (last sent, last error's time) per destination.
    let mut seen: HashMap<DestinationId, Saved> = HashMap::new();
    loaded(&lock(&watching), &mut received, &mut seen);
    loop {
        // Stopping: one last save, so a restart starts from now rather than a few seconds ago.
        let last = tokio::select! {
            _ = tokio::time::sleep(SAVE_EVERY) => false,
            _ = stop.cancelled() => true,
        };
        let now = Utc::now();
        if let Some(isolates) = heaps.get() {
            isolates.sample(now);
        }
        // This round's list: a deploy in place may change it meanwhile.
        let watched = lock(&watching).clone();
        loaded(&watched, &mut received, &mut seen);
        let trends = read(&trends).clone();
        for w in &watched {
            let arrived = crate::stats::get(&w.stats.received);
            for (id, s) in &w.destinations {
                let Some(trend) = trends.get(id) else { continue };
                let mut t = lock(trend);
                if t.sample(Sample::of(arrived, s, now)) {
                    unsaved.retain(|r| r.destination != *id);
                    let b = &t.baseline;
                    unsaved.push(BaselineRow {
                        destination: *id,
                        inflow: b.inflow.clone(),
                        send_ms: b.send_ms.clone(),
                    });
                }
            }
        }
        if !unsaved.is_empty() {
            match store.save_baselines(&unsaved).await {
                Ok(()) => unsaved.clear(),
                // Tried again next time; learning goes on in memory.
                Err(e) => tracing::warn!(error = %format!("{e:#}"), "saving what's normal for destinations failed"),
            }
        }
        save_tallies(&store, watched.iter().map(|w| &w.stats)).await;
        let mut changed_received = Vec::new();
        let mut changed_seen = Vec::new();
        for w in &watched {
            let now = w.stats.last_received.get();
            if let Some(t) = now
                && received.get(&w.stats.name) != Some(&now)
            {
                changed_received.push((w.stats.name.clone(), t));
            }
            for (id, s) in &w.destinations {
                let (sent, error) = (s.last_sent.get(), s.last_error());
                if seen.get(id) != Some(&(sent, error.as_ref().map(|e| e.0))) {
                    changed_seen.push(Seen { destination: *id, last_sent: sent, last_error: error });
                }
            }
        }
        if changed_received.is_empty() && changed_seen.is_empty() {
            if last {
                return;
            }
            continue;
        }
        let names: Vec<(&str, DateTime<Utc>)> = changed_received.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        match store.save_activity(&names, &changed_seen).await {
            Ok(()) => {
                for (name, t) in changed_received {
                    received.insert(name, Some(t));
                }
                for s in changed_seen {
                    seen.insert(s.destination, (s.last_sent, s.last_error.map(|e| e.0)));
                }
            }
            // Tried again next time: the times are still in memory.
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "saving last activity failed"),
        }
        if last {
            return;
        }
    }
}

/// (last sent, last error's time) as saved.
type Saved = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// What `watched` has that the saver hasn't seen yet (at its start, or a destination a deploy in
/// place added) was just loaded from the store: count it as saved.
fn loaded(
    watched: &[Watched],
    received: &mut HashMap<String, Option<DateTime<Utc>>>,
    seen: &mut HashMap<DestinationId, Saved>,
) {
    for w in watched {
        received.entry(w.stats.name.clone()).or_insert_with(|| w.stats.last_received.get());
        for (id, s) in &w.destinations {
            seen.entry(*id).or_insert_with(|| (s.last_sent.get(), s.last_error().map(|e| e.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_pause(key: &str, quarantine: bool, reason: Option<&str>, until: Option<DateTime<Utc>>) -> KeyPause {
        KeyPause {
            destination_id: 1,
            key: key.into(),
            quarantine,
            reason: reason.map(Into::into),
            paused_by: "ops".into(),
            paused_at: Utc::now(),
            until,
        }
    }

    /// What a worker does with a message by its key: send, hold, quarantine, or read its lanes
    /// again once any key pause has ended since it read them.
    #[test]
    fn a_worker_holds_a_paused_key_and_reads_again_after_a_resume() {
        let pause = Pause::default();
        let read_at = pause.keys_ended();
        assert_eq!(pause.check_key(Some("p1"), read_at), KeyCheck::Go);
        assert_eq!(pause.check_key(None, read_at), KeyCheck::Go, "no ordering key: nothing to pause");
        let soon = Utc::now() + chrono::Duration::minutes(5);
        pause.key_paused(key_pause("p1", false, None, Some(soon)));
        pause.key_paused(key_pause("p2", true, Some("look at each"), None));
        assert_eq!(pause.check_key(Some("p1"), read_at), KeyCheck::Hold);
        assert_eq!(
            pause.check_key(Some("p2"), read_at),
            KeyCheck::Quarantine("key `p2` is paused to quarantine its messages: look at each".into())
        );
        assert_eq!(pause.check_key(Some("p3"), read_at), KeyCheck::Go, "other keys go on");
        assert_eq!(pause.key_pauses().iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["p1", "p2"]);
        assert!(pause.expired_keys(Utc::now()).is_empty());
        assert_eq!(pause.expired_keys(soon), ["p1"], "due at its `until`");

        pause.key_resumed("p1");
        assert_eq!(pause.check_key(Some("p3"), read_at), KeyCheck::Ended, "read before the resume: read again");
        let read_again = pause.keys_ended();
        assert_eq!(pause.check_key(Some("p1"), read_again), KeyCheck::Go);
        // Loading what's stored (a takeover) may drop pauses ended elsewhere: read again then too.
        pause.set_keys([key_pause("p2", true, None, None)]);
        assert_eq!(pause.check_key(Some("p9"), read_again), KeyCheck::Ended);
    }

    /// A named zone, so the hours are the same on any machine.
    fn zone() -> Zone {
        Zone::parse("America/Chicago").unwrap()
    }

    fn local(text: &str) -> DateTime<Utc> {
        zone().moment(chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap())
    }

    /// Samples every 5 s from `from` for `secs`: `per_min` arriving and finished, sends of `ms`.
    fn feed(t: &mut Trends, from: DateTime<Utc>, secs: i64, per_min: u64, ms: u64, start: &mut Sample) -> bool {
        let mut learned = false;
        for i in (0..secs).step_by(5) {
            let n = per_min / 12; // per 5 s
            *start = Sample {
                at: from + chrono::Duration::seconds(i),
                received: start.received + n,
                done: start.done + n,
                sends: start.sends + n,
                send_time: start.send_time + Duration::from_millis(ms * n),
            };
            learned |= t.sample(*start);
        }
        learned
    }

    #[test]
    fn recent_rates_and_each_hour_learned() {
        // 2026-10-05 is a Monday: 07:00 is hour 7 of the week.
        let mut t = Trends::new(Baseline::default(), local("2026-10-05 07:00:00"), zone());
        let mut s =
            Sample { at: local("2026-10-05 07:00:00"), received: 0, done: 0, sends: 0, send_time: Duration::ZERO };
        assert!(t.recent(s.at).is_none(), "nothing sampled yet");
        assert!(!feed(&mut t, local("2026-10-05 07:30:00"), 30 * 60, 120, 10, &mut s));
        let r = t.recent(local("2026-10-05 07:59:55")).unwrap();
        assert!((r.minutes - 5.0).abs() < 0.1, "the window: {}", r.minutes);
        assert!((r.received as f64 / r.minutes - 120.0).abs() < 1.0);
        assert_eq!(r.send_ms, Some(10.0));
        assert!(r.since_progress < Duration::from_secs(10));

        // The next hour's first sample: 07:00-08:00 is learned (30 minutes watched).
        assert!(feed(&mut t, local("2026-10-05 08:00:00"), 5, 120, 10, &mut s));
        assert!((t.baseline.inflow(7).unwrap() - 120.0).abs() < 1.0);
        assert_eq!(t.baseline.send_ms(7), Some(10.0));

        // Nothing finished for two minutes: progress stays where it was.
        let still = s;
        for i in 1..=24 {
            t.sample(Sample { at: still.at + chrono::Duration::seconds(5 * i), ..still });
        }
        let r = t.recent(still.at + chrono::Duration::seconds(120)).unwrap();
        assert_eq!(r.since_progress, Duration::from_secs(120));

        // An hour watched for less than 15 minutes teaches nothing.
        let mut late = Trends::new(Baseline::default(), local("2026-10-05 09:50:00"), zone());
        let mut s = Sample { at: local("2026-10-05 09:50:00"), ..s };
        feed(&mut late, local("2026-10-05 09:50:00"), 10 * 60 + 5, 60, 5, &mut s);
        assert_eq!(late.baseline, Baseline::default());
    }

    #[test]
    fn the_hours_learned_are_the_sites() {
        // The same instants watched by an engine on UTC with `timezone: America/Chicago` learn
        // Monday 07:00 Chicago (hour 7), not 12:00 UTC (hour 12).
        let start = local("2026-10-05 07:00:00");
        let mut t = Trends::new(Baseline::default(), start, zone());
        let mut s = Sample { at: start, received: 0, done: 0, sends: 0, send_time: Duration::ZERO };
        feed(&mut t, start, 60 * 60 + 5, 60, 5, &mut s);
        assert!(t.baseline.inflow(7).is_some() && t.baseline.inflow(12).is_none());
        let mut utc = Trends::new(Baseline::default(), start, Zone::parse("UTC").unwrap());
        let mut s = Sample { at: start, received: 0, done: 0, sends: 0, send_time: Duration::ZERO };
        feed(&mut utc, start, 60 * 60 + 5, 60, 5, &mut s);
        assert!(utc.baseline.inflow(12).is_some() && utc.baseline.inflow(7).is_none());
    }
}
