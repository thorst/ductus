//! What the engine has done since it started: counts and timings per interface, destination
//! and resource, for the REST API and Prometheus (`GET /api/v1/metrics`).
//!
//! Kept in memory as atomics (an increment per event, no locks, nothing written anywhere), so
//! they start at zero with the engine: Prometheus expects counters to reset on a restart, and
//! its `rate()` handles it. What monitoring must remember across a restart or a failover (last
//! activity, expectations) lives in the database instead.

use chrono::{DateTime, Utc};
use std::fmt::Write;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// Upper bounds of the histogram buckets, in seconds: 1, 2.5 and 5 per decade from half a
/// millisecond (a database lookup) to 10 s, then a minute, 5 minutes and an hour (a message that
/// waited in a backlog). Each bucket is a Prometheus series per destination, and big
/// installations have thousands of destinations, so no finer: exact averages come from the sums.
pub const BUCKETS: [f64; 17] =
    [0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 60.0, 300.0, 3600.0];

/// How long things took: counts per bucket (the last one is "longer than all"), plus the total.
#[derive(Default)]
pub struct Histogram {
    counts: [AtomicU64; BUCKETS.len() + 1],
    sum_micros: AtomicU64,
}

impl Histogram {
    pub fn observe(&self, took: Duration) {
        self.observe_many(took, 1);
    }

    /// `n` things that each took `took` (a batch stored at once: each message waited for all).
    pub fn observe_many(&self, took: Duration, n: u64) {
        let seconds = took.as_secs_f64();
        let bucket = BUCKETS.iter().position(|&b| seconds <= b).unwrap_or(BUCKETS.len());
        self.counts[bucket].fetch_add(n, Relaxed);
        self.sum_micros.fetch_add(took.as_micros() as u64 * n, Relaxed);
    }

    pub fn count(&self) -> u64 {
        self.counts.iter().map(|c| c.load(Relaxed)).sum()
    }

    /// Everything observed, added up.
    pub fn sum(&self) -> Duration {
        Duration::from_micros(self.sum_micros.load(Relaxed))
    }

    pub fn mean(&self) -> Option<Duration> {
        let count = self.count();
        (count > 0).then(|| Duration::from_micros(self.sum_micros.load(Relaxed) / count))
    }

    /// An estimate of the `q` quantile (0.5 = median), interpolated inside its bucket the way
    /// Prometheus's `histogram_quantile` does. Past the last bound it says the last bound.
    pub fn quantile(&self, q: f64) -> Option<Duration> {
        let counts: Vec<u64> = self.counts.iter().map(|c| c.load(Relaxed)).collect();
        let total: u64 = counts.iter().sum();
        if total == 0 {
            return None;
        }
        let rank = q.clamp(0.0, 1.0) * total as f64;
        let mut below = 0;
        for (i, &count) in counts.iter().enumerate() {
            if count > 0 && (below + count) as f64 >= rank {
                let Some(&upper) = BUCKETS.get(i) else { break };
                let lower = if i == 0 { 0.0 } else { BUCKETS[i - 1] };
                let within = (rank - below as f64) / count as f64;
                return Some(Duration::from_secs_f64(lower + (upper - lower) * within));
            }
            below += count;
        }
        Some(Duration::from_secs_f64(BUCKETS[BUCKETS.len() - 1]))
    }

    /// Each bucket's own count (not cumulative), the last one past every bound: one load each.
    pub fn buckets(&self) -> [u64; BUCKETS.len() + 1] {
        std::array::from_fn(|i| self.counts[i].load(Relaxed))
    }
}

/// When something last happened (to the millisecond), lock-free. Never moves back. Loaded from
/// the database at startup and saved by `activity.rs`, so unlike the counts it survives restarts.
#[derive(Default)]
pub struct Moment(AtomicI64);

impl Moment {
    pub fn now(&self) {
        self.at(Utc::now());
    }

    pub fn at(&self, t: DateTime<Utc>) {
        self.0.fetch_max(t.timestamp_millis(), Relaxed);
    }

    pub fn get(&self) -> Option<DateTime<Utc>> {
        match self.0.load(Relaxed) {
            0 => None,
            ms => DateTime::from_timestamp_millis(ms),
        }
    }
}

/// One interface's own counts: what it received. Each destination's are its own
/// (`DestinationStats`, kept with the interface's destination list: `control::RunningDestination`),
/// so destinations can be added or removed while these go on counting.
pub struct InterfaceStats {
    pub name: String,
    /// Messages stored and queued.
    pub received: AtomicU64,
    /// Stored as duplicates (seen within the dedupe window), not queued.
    pub duplicates: AtomicU64,
    /// Couldn't be stored (the sender was told to retry: AE, 503, the file stays).
    pub store_failures: AtomicU64,
    /// Respond-mode HTTP: each request's time in the engine, from the transform's start to its
    /// answer (the HTTP server adds microseconds).
    pub requests: Histogram,
    pub request_errors: AtomicU64,
    /// Each message's receipt: from read to stored (and so acknowledged), keys and dedupe
    /// included; a batch's time for each message in it (1.1.3).
    pub receive: Histogram,
    /// When a message (or a duplicate) last arrived.
    pub last_received: Moment,
    /// Messages stored whose `ordering.key` read empty (`ductus_empty_keys_total{key="ordering"}`).
    pub ordering_keys_empty: AtomicU64,
    /// Messages stored whose `dedupe.keys` all read empty, so weren't checked for duplicates.
    pub dedupe_keys_empty: AtomicU64,
    /// Linked messages whose signatures were missing or didn't check out (`signed`), taken or not.
    pub unproven: AtomicU64,
    /// Where sampled messages' spans go (`telemetry.otlp.traces`).
    pub traces: Option<std::sync::Arc<crate::traces::Traces>>,
    /// Messages stored since the activity saver last took them, by MSH-9 type (`""` for one that
    /// isn't HL7 v2): how many and their bytes as received (1.3.5, `message_days`).
    pub tally: std::sync::Mutex<Tally>,
}

/// Messages stored by MSH-9 type (`""`: not HL7 v2): how many, and their bytes as received.
pub type Tally = std::collections::HashMap<String, (u64, u64)>;

impl InterfaceStats {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            received: AtomicU64::new(0),
            duplicates: AtomicU64::new(0),
            store_failures: AtomicU64::new(0),
            requests: Histogram::default(),
            request_errors: AtomicU64::new(0),
            receive: Histogram::default(),
            last_received: Moment::default(),
            ordering_keys_empty: AtomicU64::new(0),
            dedupe_keys_empty: AtomicU64::new(0),
            unproven: AtomicU64::new(0),
            traces: None,
            tally: Default::default(),
        }
    }

    /// Count `stored` (each a message just stored, as received) by type for storage analytics.
    /// The type is MSH-9's, read from the first segment: no more than the bytes up to it.
    pub fn tally<'a>(&self, stored: impl IntoIterator<Item = &'a [u8]>) {
        let mut tally = self.tally.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for payload in stored {
            let kind = ductus_store::message_type(payload).unwrap_or_default();
            let entry = tally.entry(kind).or_default();
            entry.0 += 1;
            entry.1 += payload.len() as u64;
        }
    }

    /// The tally so far, emptied (the saver writes it; a failed write puts it back with `untake`).
    pub fn take_tally(&self) -> Tally {
        std::mem::take(&mut *self.tally.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// Put back a tally the saver couldn't write: added to what was counted meanwhile.
    pub fn untake_tally(&self, taken: Tally) {
        let mut tally = self.tally.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (kind, (messages, bytes)) in taken {
            let entry = tally.entry(kind).or_default();
            entry.0 += messages;
            entry.1 += bytes;
        }
    }

    pub fn traced(self, traces: Option<std::sync::Arc<crate::traces::Traces>>) -> Self {
        Self { traces, ..self }
    }
}

/// Whether each of the latest `len` messages had an empty key (`monitor.empty_keys`): a ring of
/// bits, one per message, written without a lock (an interface stores from many connections at
/// once) and counted when health is read. Two 64-bit words for the default 100 messages.
pub struct EmptyWindow {
    bits: Box<[AtomicU64]>,
    len: u64,
    /// Messages recorded so far; the next one's bit is `next % len`.
    next: AtomicU64,
}

impl EmptyWindow {
    pub fn new(len: u32) -> Self {
        let len = u64::from(len.max(1));
        Self { bits: (0..len.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(), len, next: AtomicU64::new(0) }
    }

    pub fn record(&self, empty: bool) {
        let at = self.next.fetch_add(1, Relaxed) % self.len;
        let (word, bit) = (&self.bits[(at / 64) as usize], 1u64 << (at % 64));
        if empty {
            word.fetch_or(bit, Relaxed);
        } else {
            word.fetch_and(!bit, Relaxed);
        }
    }

    /// Messages looked at: up to `len`.
    pub fn seen(&self) -> u64 {
        self.next.load(Relaxed).min(self.len)
    }

    /// How many of them had an empty key (while messages arrive, give or take the ones being
    /// recorded).
    pub fn empty(&self) -> u64 {
        self.bits.iter().map(|w| u64::from(w.load(Relaxed).count_ones())).sum()
    }
}

/// The lanes of the latest `len` messages with an ordering key (`monitor.hotspot`, 1.2.7): a ring
/// written without a lock, as `EmptyWindow`, and counted when health is read. 4 KB for the
/// default 1,000 messages, kept only by interfaces with at least 2 lanes.
pub struct LaneWindow {
    lanes: Box<[AtomicI32]>,
    /// Lanes the interface has, and the first one's number (lanes are stored numbered after the
    /// previous `ordering`'s).
    count: u32,
    first: i32,
    /// Messages recorded so far; the next one goes at `next % len`.
    next: AtomicU64,
}

impl LaneWindow {
    /// The window of `len` messages, for lanes `first .. first + count`.
    pub fn new(len: u32, first: i32, count: u32) -> Self {
        let lanes = (0..len.max(1)).map(|_| AtomicI32::new(first)).collect();
        Self { lanes, count, first, next: AtomicU64::new(0) }
    }

    pub fn record(&self, lane: i32) {
        let at = self.next.fetch_add(1, Relaxed) % self.lanes.len() as u64;
        self.lanes[at as usize].store(lane, Relaxed);
    }

    /// The busiest lane of those seen (while messages arrive, give or take the ones being
    /// recorded), numbered as configured; the lowest of a tie.
    pub fn seen(&self) -> ductus_core::monitor::LanesSeen {
        let seen = self.next.load(Relaxed).min(self.lanes.len() as u64);
        let mut counts = vec![0u64; self.count.max(1) as usize];
        for lane in &self.lanes[..seen as usize] {
            // A lane outside the newest generation's can't be recorded; skip one if it were.
            if let Some(c) = usize::try_from(lane.load(Relaxed) - self.first).ok().and_then(|i| counts.get_mut(i)) {
                *c += 1;
            }
        }
        let (lane, busiest) = counts.iter().enumerate().fold((0, 0), |b, (l, &c)| if c > b.1 { (l, c) } else { b });
        ductus_core::monitor::LanesSeen { lane: lane as i32, busiest, seen, lanes: self.count }
    }
}

/// One destination's counts and timings.
pub struct DestinationStats {
    pub name: String,
    pub sent: AtomicU64,
    pub filtered: AtomicU64,
    pub quarantined: AtomicU64,
    /// Temporary failures (each retry of a message counts).
    pub retries: AtomicU64,
    /// Its function, per message (without retries' waits).
    pub transform: Histogram,
    /// Each successful send: what the receiver takes (a slow receiver shows here first).
    pub send: Histogram,
    /// From receipt to sent: what a message's journey through the engine took, backlog included.
    pub latency: Histogram,
    /// From stored to its worker's first pick-up: the backlog, a pause, the key's order (1.1.3).
    /// A message's first try only (not a retry, not a resend).
    pub wait: Histogram,
    /// When a message was last delivered (or routed).
    pub last_sent: Moment,
    /// The last failure (a retry or a quarantine) and when.
    pub last_error: std::sync::Mutex<Option<(DateTime<Utc>, String)>>,
    /// A `ductus:` destination: what its receiver last said (window, pause), from the link its
    /// workers use now (a deploy in place makes a new one).
    pub link: std::sync::Mutex<Option<tokio::sync::watch::Receiver<crate::link::Said>>>,
    /// Where sampled messages' spans go (`telemetry.otlp.traces`).
    pub traces: Option<std::sync::Arc<crate::traces::Traces>>,
    /// Messages sent to its `fallback:` receiver (1.2.8), counted in `sent` too.
    pub to_fallback: AtomicU64,
    /// Its receiver failing, as its workers here see it (1.2.8): `fallback:` and `hold_after`.
    pub outage: crate::fallback::Outage,
}

impl DestinationStats {
    /// What a `ductus:` destination's receiver last said (none for other destinations).
    pub fn link_said(&self) -> Option<crate::link::Said> {
        self.link.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|w| w.borrow().clone())
    }

    /// Remember a failure (a retry or a quarantine), as everyone may read it.
    pub fn failed(&self, fault: &crate::fault::Fault) {
        let error = fault.for_everyone().chars().take(2000).collect();
        *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = Some((Utc::now(), error));
    }

    pub fn last_error(&self) -> Option<(DateTime<Utc>, String)> {
        self.last_error.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Messages it finished (sent, filtered or quarantined): what shrinks its queue.
    pub fn done(&self) -> u64 {
        get(&self.sent) + get(&self.filtered) + get(&self.quarantined)
    }

    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            sent: AtomicU64::new(0),
            filtered: AtomicU64::new(0),
            quarantined: AtomicU64::new(0),
            retries: AtomicU64::new(0),
            transform: Histogram::default(),
            send: Histogram::default(),
            latency: Histogram::default(),
            wait: Histogram::default(),
            last_sent: Moment::default(),
            last_error: Default::default(),
            link: Default::default(),
            traces: None,
            to_fallback: AtomicU64::new(0),
            outage: Default::default(),
        }
    }

    pub fn traced(self, traces: Option<std::sync::Arc<crate::traces::Traces>>) -> Self {
        Self { traces, ..self }
    }
}

/// Calls to one resource (a database or API in resources.yaml; `fetch` for URLs called
/// directly), from every interface.
#[derive(Default)]
pub struct CallStats {
    pub calls: Histogram,
    /// Calls that failed (any error: network, SQL, timeout). HTTP answers with an error status
    /// count as calls, not errors: the code decides what they mean.
    pub errors: AtomicU64,
    /// Answers given from the shared cache instead of a call (`{ cache: "1h" }`).
    pub kept: AtomicU64,
    /// Of answers past their time, those given because the source couldn't be reached (`stale`).
    pub stale: AtomicU64,
    /// When that was last logged.
    stale_told: std::sync::Mutex<Option<std::time::Instant>>,
}

/// How often the log says a source's old answers are in use.
const STALE_TOLD_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

impl CallStats {
    /// Count an old answer used in place of `name`'s, and say so at most once a minute.
    pub fn used_stale(&self, kind: &str, name: &str) {
        add(&self.stale);
        let mut told = self.stale_told.lock().unwrap_or_else(|e| e.into_inner());
        if told.is_none_or(|t| t.elapsed() >= STALE_TOLD_EVERY) {
            *told = Some(std::time::Instant::now());
            let used = get(&self.stale);
            tracing::warn!(
                kind,
                resource = name,
                used,
                "can't be reached: answers kept past their time are used (`stale`)"
            );
        }
    }

    /// Time a call and count it.
    pub async fn time<T>(&self, call: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
        let started = std::time::Instant::now();
        let result = call.await;
        self.calls.observe(started.elapsed());
        if result.is_err() {
            add(&self.errors);
        }
        result
    }
}

/// Calls per resource, fixed at startup (resources.yaml doesn't change while the engine runs),
/// so counting a call takes no lock.
#[derive(Default)]
pub struct ResourceCalls {
    /// By (kind, name): kind is `db` or `api`.
    named: std::collections::BTreeMap<(&'static str, String), CallStats>,
    /// `fetch()` of a URL, not through a named API.
    fetch: CallStats,
}

impl ResourceCalls {
    pub fn new(databases: impl IntoIterator<Item = String>, apis: impl IntoIterator<Item = String>) -> Self {
        let named = databases.into_iter().map(|d| (("db", d), CallStats::default()));
        let named = named.chain(apis.into_iter().map(|a| (("api", a), CallStats::default()))).collect();
        Self { named, fetch: CallStats::default() }
    }

    /// An HTTP call's stats: the named API's for `api(name)`, else plain `fetch`'s. `None` for a
    /// name resources.yaml doesn't have (that call fails before it's made).
    pub fn http(&self, api: Option<&str>) -> Option<&CallStats> {
        match api {
            Some(name) => self.named.get(&("api", name.to_string())),
            None => Some(&self.fetch),
        }
    }

    /// A database's stats; `None` for a name resources.yaml doesn't have (that call fails anyway).
    pub fn db(&self, name: &str) -> Option<&CallStats> {
        self.named.get(&("db", name.to_string()))
    }

    /// The stats of `kind` (`db`, `api` or `fetch`) `name`.
    pub fn of(&self, kind: &'static str, name: &str) -> Option<&CallStats> {
        if kind == "fetch" { Some(&self.fetch) } else { self.named.get(&(kind, name.to_string())) }
    }

    /// Every resource's stats: (kind, name, stats), `fetch` last.
    pub fn all(&self) -> impl Iterator<Item = (&str, &str, &CallStats)> {
        let named = self.named.iter().map(|((kind, name), s)| (*kind, name.as_str(), s));
        named.chain(std::iter::once(("fetch", "fetch", &self.fetch)))
    }
}

/// Every worker thread's isolate, by its heap watch (`ductus_script::HeapWatch`: V8's GC callbacks
/// write it on the isolate's thread, at each collection). A thread registers once, when its
/// isolate is made; a watch whose isolate has ended is dropped at the next read. Nothing here runs
/// on its own: reading it is what `/metrics` and `GET /engine` do, and the activity task samples it
/// every few seconds for each isolate's hours (`heap_trend`).
#[derive(Default)]
pub struct Isolates(std::sync::Mutex<Vec<Watched>>);

struct Watched {
    thread: String,
    interface: Option<String>,
    watch: std::sync::Weak<ductus_script::HeapWatch>,
    hosts: std::sync::Arc<Hosts>,
    trend: crate::heap_trend::HeapTrend,
}

/// The interfaces whose code a thread's isolate runs, by name: set by the thread itself when that
/// changes (its start, a deploy in place, a renewal moving them), never per message.
#[derive(Default)]
pub struct Hosts(std::sync::Mutex<Vec<String>>);

impl Hosts {
    pub fn set(&self, names: impl IntoIterator<Item = String>) {
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = names;
    }

    fn get(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// One isolate's heap as `Isolates::read` gives it.
pub struct IsolateHeap {
    /// Its worker thread: `pool-N` (the shared pool), `<interface>-wN` (a dedicated interface's
    /// worker N), `<interface>-debug` (`ductus dev --inspect`).
    pub thread: String,
    /// The one interface it runs (a dedicated or debugged thread); None for a pool thread, whose
    /// heap is all its interfaces' together.
    pub interface: Option<String>,
    /// The interfaces whose code it runs now, sorted (a pool thread's may be many).
    pub hosts: Vec<String>,
    pub heap: ductus_script::Heap,
    /// What it keeps after each full collection has risen for hours of steady traffic
    /// (`heap_trend`); None otherwise.
    pub rising: Option<crate::heap_trend::Rise>,
}

impl IsolateHeap {
    /// Does it run `interface`'s code now?
    pub fn runs(&self, interface: &str) -> bool {
        self.hosts.binary_search_by(|h| h.as_str().cmp(interface)).is_ok()
    }
}

impl Isolates {
    /// Watch a thread's isolate from now on; the thread keeps the `Hosts` it is given current. A
    /// renewed thread (`in_place::Kept::renew`: the same name, a fresh isolate, no interface known
    /// yet) takes the interface of the one it replaces.
    pub fn add(
        &self,
        thread: &str,
        interface: Option<String>,
        watch: &std::sync::Arc<ductus_script::HeapWatch>,
    ) -> std::sync::Arc<Hosts> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let interface = interface.or_else(|| all.iter().rev().find(|w| w.thread == thread)?.interface.clone());
        let hosts = std::sync::Arc::new(Hosts::default());
        let watch = std::sync::Arc::downgrade(watch);
        let trend = Default::default();
        all.push(Watched { thread: thread.to_string(), interface, watch, hosts: hosts.clone(), trend });
        hosts
    }

    /// Each isolate's sample for its hours (the activity task's, every few seconds: a lock and a
    /// few atomics per isolate). An isolate that starts rising is said in the log, once.
    pub fn sample(&self, at: chrono::DateTime<chrono::Utc>) {
        let mut started = Vec::new();
        {
            let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|w| w.watch.strong_count() > 0);
            for w in all.iter_mut() {
                let Some(watch) = w.watch.upgrade() else { continue };
                let hosts = w.hosts.get();
                if w.trend.sample(at, watch.read(), &hosts)
                    && let Some(rise) = w.trend.rising()
                {
                    started.push((w.thread.clone(), hosts, rise));
                }
            }
        }
        let mb = |b: u64| format!("{:.1} MB", b as f64 / (1u64 << 20) as f64);
        for (thread, hosts, rise) in started {
            tracing::warn!(
                %thread,
                interfaces = %hosts.join(", "),
                from = %mb(rise.from),
                to = %mb(rise.to),
                "the memory this isolate keeps after each full collection rose for {} hours of steady traffic: its code may keep something per message (a module-level array or Map); `GET /interfaces/{{name}}` and the interface's page say more",
                rise.hours
            );
        }
    }

    /// The isolates alive, by thread name, each as of its last collection. While a renewal runs
    /// the old thread and its replacement both live: the replacement (the newer) is given.
    pub fn read(&self) -> Vec<IsolateHeap> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.watch.strong_count() > 0);
        let mut newest = std::collections::BTreeMap::new();
        for w in all.iter() {
            if let Some(watch) = w.watch.upgrade() {
                let read = (w.interface.clone(), w.hosts.get(), watch.read(), w.trend.rising());
                newest.insert(w.thread.clone(), read);
            }
        }
        let read = newest.into_iter();
        read.map(|(thread, (interface, hosts, heap, rising))| IsolateHeap { thread, interface, hosts, heap, rising })
            .collect()
    }

    /// The isolates that run `interface`'s code: a dedicated interface's own threads (one per
    /// worker), a shared one's pool thread.
    pub fn running(&self, interface: &str) -> Vec<IsolateHeap> {
        let mut read = self.read();
        read.retain(|i| i.runs(interface));
        read
    }
}

pub fn add(counter: &AtomicU64) {
    counter.fetch_add(1, Relaxed);
}

pub fn get(counter: &AtomicU64) -> u64 {
    counter.load(Relaxed)
}

/// A label value for Prometheus: backslash, quote and newline escaped.
pub fn label(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// A sample's value: counts stay whole numbers (OTLP's `as_int`), the rest are floats. Printed
/// as Rust prints them (`3`, `0.25`), which is what Prometheus's text format takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Int(n) => write!(f, "{n}"),
            Value::Float(x) => write!(f, "{x}"),
        }
    }
}

macro_rules! whole {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Value::Int(i64::try_from(n).unwrap_or(i64::MAX))
            }
        }
    )*};
}
whole!(u8, u32, u64, usize, i64);

impl From<f64> for Value {
    fn from(x: f64) -> Self {
        Value::Float(x)
    }
}

/// A sample's labels, in order: `[("interface", "adt"), ("destination", "lab")]`.
pub type Labels<'a> = &'a [(&'a str, &'a str)];

/// Where the metrics go, family by family: Prometheus's text (`/metrics`) or OTLP's data points
/// (`otlp.rs`). The engine's numbers are read once, by one pass (`api::metrics::collect`), so the
/// two can't differ in what they carry.
pub trait Sink {
    /// Start a family: each sample after it belongs to it, until the next.
    fn family(&mut self, metric: &'static crate::api::Metric);
    fn sample(&mut self, labels: Labels, value: Value);
    fn histogram(&mut self, labels: Labels, histogram: &Histogram);
}

/// Prometheus's text format (0.0.4): each family's HELP and TYPE once, then its samples.
pub struct Prometheus {
    out: String,
    name: &'static str,
}

impl Prometheus {
    pub fn new() -> Self {
        Self { out: String::with_capacity(64 * 1024), name: "" }
    }

    pub fn finish(self) -> String {
        self.out
    }

    /// `{a="x",b="y"` (open: a histogram's `le` goes after it), or nothing without labels.
    fn labels(&mut self, labels: Labels) {
        for (n, (key, value)) in labels.iter().enumerate() {
            let _ = write!(self.out, "{}{key}=\"{}\"", if n == 0 { "{" } else { "," }, label(value));
        }
    }
}

impl Default for Prometheus {
    fn default() -> Self {
        Self::new()
    }
}

impl Sink for Prometheus {
    fn family(&mut self, m: &'static crate::api::Metric) {
        self.name = m.name;
        let _ = writeln!(self.out, "# HELP {0} {1}\n# TYPE {0} {2}", m.name, m.help, m.kind);
    }

    fn sample(&mut self, labels: Labels, value: Value) {
        self.out.push_str(self.name);
        self.labels(labels);
        let close = if labels.is_empty() { "" } else { "}" };
        let _ = writeln!(self.out, "{close} {value}");
    }

    /// Cumulative `_bucket` lines, `_sum` (seconds) and `_count`.
    fn histogram(&mut self, labels: Labels, histogram: &Histogram) {
        let name = self.name;
        let mut cumulative = 0;
        for (i, count) in histogram.buckets().into_iter().enumerate() {
            cumulative += count;
            let le = BUCKETS.get(i).map_or("+Inf".to_string(), |b| b.to_string());
            let _ = write!(self.out, "{name}_bucket");
            self.labels(labels);
            let comma = if labels.is_empty() { "{" } else { "," };
            let _ = writeln!(self.out, "{comma}le=\"{le}\"}} {cumulative}");
        }
        let sum = histogram.sum_micros.load(Relaxed) as f64 / 1e6;
        for (part, value) in [("sum", Value::Float(sum)), ("count", Value::Int(cumulative as i64))] {
            let _ = write!(self.out, "{name}_{part}");
            self.labels(labels);
            let close = if labels.is_empty() { "" } else { "}" };
            let _ = writeln!(self.out, "{close} {value}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tally_counts_by_type_and_a_failed_save_puts_it_back() {
        let s = InterfaceStats::new("t");
        let adt: &[u8] = b"MSH|^~\\&|A|B|C|D|20261226||ADT^A01|1|P|2.5\rPID|1";
        s.tally([adt, adt, b"{\"resourceType\":\"Patient\"}".as_slice()]);
        let taken = s.take_tally();
        assert_eq!(taken.get("ADT^A01"), Some(&(2, 2 * adt.len() as u64)));
        assert_eq!(taken.get(""), Some(&(1, 26)));
        assert!(s.take_tally().is_empty());
        // Counted meanwhile, then the failed save's put back: both.
        s.tally([adt]);
        s.untake_tally(taken);
        assert_eq!(s.take_tally().get("ADT^A01"), Some(&(3, 3 * adt.len() as u64)));
    }

    #[test]
    fn the_lane_window_finds_the_busiest_lane_of_the_latest_messages() {
        // Lanes 40-43 (a second `ordering`), a window of 10.
        let w = LaneWindow::new(10, 40, 4);
        assert_eq!(w.seen(), ductus_core::monitor::LanesSeen { lane: 0, busiest: 0, seen: 0, lanes: 4 });
        for lane in [40, 42, 42, 41] {
            w.record(lane);
        }
        let s = w.seen();
        assert_eq!((s.lane, s.busiest, s.seen), (2, 2, 4));
        // Only the latest 10 count: twelve in lane 43 push the others out.
        for _ in 0..12 {
            w.record(43);
        }
        let s = w.seen();
        assert_eq!((s.lane, s.busiest, s.seen, s.lanes), (3, 10, 10, 4));
    }

    /// The isolates' registry: by thread name, a renewal's new isolate (same name, no interface
    /// known) taking the old one's interface and given instead of it while both live, an ended
    /// isolate gone at the next read.
    #[test]
    fn isolates_are_read_by_thread_and_a_renewed_one_replaces_its_old() {
        use ductus_script::HeapWatch;
        use std::sync::Arc;
        let isolates = Isolates::default();
        let (pool, old, new) = (Arc::new(HeapWatch::default()), Arc::new(HeapWatch::default()), Arc::default());
        let pool_hosts = isolates.add("pool-0", None, &pool);
        let old_hosts = isolates.add("adt-w0", Some("adt".into()), &old);
        let new_hosts = isolates.add("adt-w0", None, &new);
        let read = || isolates.read().into_iter().map(|i| (i.thread, i.interface)).collect::<Vec<_>>();
        let both = [("adt-w0".to_string(), Some("adt".to_string())), ("pool-0".to_string(), None)];
        assert_eq!(read(), both);

        // Which run an interface: by what each thread says it hosts, the renewal's new thread's.
        pool_hosts.set(["orders".to_string(), "lab".to_string()]);
        old_hosts.set(["adt".to_string()]);
        let running = |name| isolates.running(name).into_iter().map(|i| i.thread).collect::<Vec<_>>();
        assert_eq!(
            (running("lab"), running("adt")),
            (vec!["pool-0".to_string()], vec![]),
            "the new one hosts nothing yet"
        );
        new_hosts.set(["adt".to_string()]);
        assert_eq!(running("adt"), ["adt-w0"]);
        assert_eq!(isolates.read()[1].hosts, ["lab", "orders"], "sorted");

        // The activity task's samples: no full collection yet, so nothing rising.
        isolates.sample(chrono::Utc::now());
        assert!(isolates.read().iter().all(|i| i.rising.is_none()));

        drop(old);
        isolates.sample(chrono::Utc::now());
        assert_eq!(read(), both, "the new one, with the old one's interface");
        assert_eq!(isolates.0.lock().unwrap().len(), 2, "the ended one is let go");
        drop(new);
        assert_eq!(read(), [("pool-0".to_string(), None)]);
        assert!(running("adt").is_empty());
    }

    /// A batch counts once per message, each with the batch's time.
    #[test]
    fn a_batch_counts_each_message() {
        let h = Histogram::default();
        h.observe_many(Duration::from_millis(3), 4);
        h.observe(Duration::from_millis(30));
        assert_eq!(h.count(), 5);
        assert_eq!(h.sum(), Duration::from_millis(42));
        assert!(h.quantile(0.5).unwrap() <= Duration::from_millis(5), "the median is a batch message's");
    }

    #[test]
    fn quantiles_interpolate_inside_their_bucket() {
        let h = Histogram::default();
        assert_eq!(h.quantile(0.5), None);
        // 10 calls between 10 and 25 ms (one bucket), 10 between 50 and 100 ms.
        for _ in 0..10 {
            h.observe(Duration::from_millis(20));
            h.observe(Duration::from_millis(70));
        }
        let ms = |q| h.quantile(q).unwrap().as_secs_f64() * 1000.0;
        assert!((ms(0.5) - 25.0).abs() < 0.01, "median at the bucket boundary: {}", ms(0.5));
        assert!((ms(0.75) - 75.0).abs() < 0.01, "halfway into 50–100 ms: {}", ms(0.75));
        assert_eq!(h.mean(), Some(Duration::from_millis(45)));
        // Past the last bound: the last bound.
        h.observe(Duration::from_secs(7200));
        assert_eq!(h.quantile(1.0), Some(Duration::from_secs(3600)));
    }

    #[test]
    fn histograms_print_cumulative_buckets() {
        let h = Histogram::default();
        h.observe(Duration::from_micros(500));
        h.observe(Duration::from_millis(3));
        h.observe(Duration::from_secs(4000));
        let mut out = Prometheus::new();
        out.family(metric("ductus_send_seconds"));
        out.histogram(&[("interface", "a")], &h);
        let text = out.finish();
        let x = "ductus_send_seconds";
        assert!(text.contains(&format!("{x}_bucket{{interface=\"a\",le=\"0.001\"}} 1\n")), "{text}");
        assert!(text.contains(&format!("{x}_bucket{{interface=\"a\",le=\"0.005\"}} 2\n")), "{text}");
        assert!(text.contains(&format!("{x}_bucket{{interface=\"a\",le=\"3600\"}} 2\n")), "{text}");
        assert!(text.contains(&format!("{x}_bucket{{interface=\"a\",le=\"+Inf\"}} 3\n")), "{text}");
        assert!(text.contains(&format!("{x}_count{{interface=\"a\"}} 3\n")), "{text}");
        assert!(text.contains(&format!("{x}_sum{{interface=\"a\"}} 4000.0035\n")), "{text}");
    }

    fn metric(name: &'static str) -> &'static crate::api::Metric {
        crate::api::METRICS.iter().find(|m| m.name == name).unwrap()
    }

    /// The text `/metrics` has always served, byte for byte, from the `Sink`: HELP and TYPE, no
    /// braces without labels, values escaped, numbers as Rust prints them. (Checked against the
    /// whole of a real engine's `/metrics` before and after the `Sink` came in: 0.8.3.3.)
    #[test]
    fn prometheus_text_is_what_it_was() {
        let mut out = Prometheus::new();
        out.family(metric("ductus_draining"));
        out.sample(&[], 0u8.into());
        out.family(metric("ductus_queue_oldest_seconds"));
        out.sample(&[("interface", "a\"b"), ("destination", "c\\d")], 0.25.into());
        out.sample(&[("interface", "a"), ("destination", "x")], 0.0.into());
        out.family(metric("ductus_certificate_expiry_seconds"));
        out.sample(&[("side", "remote"), ("resource", "lab"), ("host", "h"), ("port", "443")], (-86_400i64).into());
        let help = |name| metric(name).help;
        assert_eq!(
            out.finish(),
            format!(
                "# HELP ductus_draining {}\n# TYPE ductus_draining gauge\nductus_draining 0\n\
                 # HELP ductus_queue_oldest_seconds {}\n# TYPE ductus_queue_oldest_seconds gauge\n\
                 ductus_queue_oldest_seconds{{interface=\"a\\\"b\",destination=\"c\\\\d\"}} 0.25\n\
                 ductus_queue_oldest_seconds{{interface=\"a\",destination=\"x\"}} 0\n\
                 # HELP ductus_certificate_expiry_seconds {}\n# TYPE ductus_certificate_expiry_seconds gauge\n\
                 ductus_certificate_expiry_seconds{{side=\"remote\",resource=\"lab\",host=\"h\",port=\"443\"}} -86400\n",
                help("ductus_draining"),
                help("ductus_queue_oldest_seconds"),
                help("ductus_certificate_expiry_seconds"),
            )
        );
    }

    #[test]
    fn the_window_counts_only_the_latest_messages() {
        let w = EmptyWindow::new(100);
        assert_eq!((w.seen(), w.empty()), (0, 0));
        for _ in 0..30 {
            w.record(true);
        }
        assert_eq!((w.seen(), w.empty()), (30, 30));
        for _ in 0..100 {
            w.record(false);
        }
        assert_eq!((w.seen(), w.empty()), (100, 0), "the empty ones scrolled out");
        for n in 0..150 {
            w.record(n % 2 == 0);
        }
        assert_eq!((w.seen(), w.empty()), (100, 50));
        // A length that isn't a multiple of 64 never counts bits past it.
        let w = EmptyWindow::new(20);
        for _ in 0..1000 {
            w.record(true);
        }
        assert_eq!((w.seen(), w.empty()), (20, 20));
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
