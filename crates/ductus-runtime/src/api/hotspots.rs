//! Hotspots: per destination with a backlog, the lanes it waits in, what's first in each, and
//! which worker a failing message holds up (`ductus_core::hotspots`); and per interface, where its
//! latest messages went, by lane, worker, key and cluster member (`ductus_core::traffic`, 1.2.7).

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use axum::Json;
use axum::extract::{Path, Query};
use chrono::{DateTime, Utc};
use ductus_core::hotspots::{self, Head, Kind, Lane, Layout};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(hotspots)).routes(routes!(traffic))
}

/// Lanes listed per destination by default, and at most.
const LANES: usize = 10;
const MAX_LANES: usize = 1000;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HotspotQuery {
    /// Only this interface's destinations.
    interface: Option<String>,
    /// Lanes to list per destination, most waiting first (default 10, at most 1000). Lanes
    /// whose first message is failing, and lanes no worker reads, are always listed.
    /// While `ordering` changes, old lanes count among them.
    lanes: Option<usize>,
}

#[derive(Serialize, ToSchema)]
pub struct DestinationHotspots {
    interface: String,
    destination: String,
    paused: bool,
    /// Lanes the interface has (`ordering.partitions`; 1 without an ordering key). While
    /// `ordering` changes, old lanes are listed too (`LaneInfo::old`).
    lanes_total: u32,
    /// Workers each destination has (1 in the shared pool).
    workers_total: u32,
    waiting: u64,
    lanes_waiting: usize,
    /// In operations' words: "1,240 waiting in 3 of 64 lanes; worker 2 blocked by message ...".
    summary: String,
    findings: Vec<FindingInfo>,
    /// Workers with something waiting.
    workers: Vec<WorkerInfo>,
    /// The lanes with the most waiting, plus any blocked or unread one.
    lanes: Vec<LaneInfo>,
}

#[derive(Serialize, ToSchema)]
pub struct FindingInfo {
    /// `blocked` (a message keeps failing; its worker's lanes wait), `all_blocked` (every worker
    /// is retrying: the receiver looks down), `uneven` (one worker has most of the backlog),
    /// `hot_lane` (one lane has most of it), `unowned` (a lane no worker reads), `changing`
    /// (`ordering` changed: old lanes go first, new lanes sharing their keys wait).
    kind: &'static str,
    worker: Option<u32>,
    lane: Option<i32>,
    /// Its share of the backlog (0–1), for `uneven` and `hot_lane`.
    share: Option<f64>,
    text: String,
}

#[derive(Serialize, ToSchema)]
pub struct WorkerInfo {
    worker: u32,
    lanes_waiting: usize,
    waiting: u64,
    /// The lane whose first message it keeps retrying.
    blocked_by: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct LaneInfo {
    /// Its number as stored (lanes are numbered after the previous `ordering`'s, so after a
    /// change they no longer start at 0): what `held_by` names.
    lane: i32,
    /// As configured: "lane 8", or "old lane 40" (of an earlier `ordering`, sent first).
    name: String,
    /// In an earlier `ordering`'s lanes: its messages go before new ones of the same keys.
    old: bool,
    /// None: this engine doesn't read it (stored under another `ordering`: by an older version,
    /// or by a handover that failed; the next start or handover takes it in).
    worker: Option<u32>,
    waiting: u64,
    /// Held: the old lanes (`lane` numbers) it waits for, which may hold the same keys. Empty
    /// when it's read.
    held_by: Vec<i32>,
    /// The same, in words: "waits for old lanes 1, 5".
    held: Option<String>,
    head: HeadInfo,
}

/// The first message waiting in a lane: the next one its worker handles.
#[derive(Serialize, ToSchema)]
pub struct HeadInfo {
    /// The message (`GET /messages/{id}`).
    id: i64,
    /// Absent for callers without the `payloads` permission (`keys_hidden`).
    ordering_key: Option<String>,
    received_at: DateTime<Utc>,
    waiting_seconds: u64,
    /// Failed attempts: above zero, its worker is retrying it and its lanes wait.
    attempts: i32,
    /// Its last failure. `hidden (needs the payloads
    /// permission)` for callers without it: the text can quote the message.
    last_error: Option<String>,
    last_attempt_at: Option<DateTime<Utc>>,
}

fn finding(f: hotspots::Finding) -> FindingInfo {
    let (kind, worker, lane, share) = match f.kind {
        Kind::Blocked { worker, lane, .. } => ("blocked", Some(worker), Some(lane), None),
        Kind::AllBlocked => ("all_blocked", None, None, None),
        Kind::Uneven { worker, share } => ("uneven", Some(worker), None, Some(share)),
        Kind::HotLane { lane, share } => ("hot_lane", None, Some(lane), Some(share)),
        Kind::Unowned { lane, .. } => ("unowned", None, Some(lane), None),
        Kind::Changing { .. } => ("changing", None, None, None),
    };
    FindingInfo { kind, worker, lane, share: share.map(|s| (s * 1000.0).round() / 1000.0), text: f.text }
}

/// One page of destinations with a backlog.
#[derive(Serialize, ToSchema)]
pub struct HotspotPage {
    /// Most waiting first (then by interface and destination).
    destinations: Vec<DestinationHotspots>,
    /// Pass as `before` for the next page; absent on the last page. A destination whose backlog
    /// changes between two pages can be listed twice or missed once.
    next_before: Option<String>,
    /// How many destinations with a backlog match `interface` and `q`, on every page.
    matched: usize,
    /// The caller may not read payloads, so ordering keys are left out of the heads, the
    /// summaries and the findings (keys are usually patient identifiers).
    keys_hidden: bool,
}

/// Where each destination's backlog sits: the lanes messages wait in (the ordering key's
/// hash), the first message of each, and which worker a failing message holds up. Only
/// destinations with messages waiting are listed, most waiting first, a page at a time (each
/// one listed reads its lanes from the database; those not on the page aren't read). `q`
/// searches the interface and destination names.
#[utoipa::path(
    get, path = "/hotspots", operation_id = "get_hotspots", tag = "engine", params(HotspotQuery, super::page::Search),
    responses((status = 200, body = HotspotPage), (status = 404, body = super::ErrorBody))
)]
async fn hotspots(
    engine: Eng,
    caller: Caller,
    Query(q): Query<HotspotQuery>,
    Query(search): Query<super::page::Search>,
) -> ApiResult<HotspotPage> {
    if let Some(name) = &q.interface
        && engine.interface(name).is_none()
    {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    let listed = q.lanes.unwrap_or(LANES).min(MAX_LANES);
    let snapshot = engine.snapshot().await?;
    let now = Utc::now();
    let interfaces = engine.interfaces();
    // Which destinations, from the snapshot alone (no database read per destination yet).
    type Waiting<'a> = (u64, &'a crate::control::Running, usize);
    let mut backlog: Vec<Waiting> = Vec::new();
    for i in interfaces.iter().filter(|i| q.interface.as_ref().is_none_or(|n| *n == i.config.name)) {
        for (n, d) in i.destinations.iter().enumerate() {
            let pending = snapshot.queue(d.id).pending.max(0) as u64;
            if pending > 0 {
                backlog.push((pending, i.as_ref(), n));
            }
        }
    }
    let key = |(pending, i, n): &Waiting| {
        format!("{}{}\0{}", super::page::descending(*pending), i.config.name, i.destinations[*n].name)
    };
    backlog.sort_by_cached_key(key);
    let (page, next_before, matched) =
        search.page(backlog, key, |(_, i, n)| vec![i.config.name.as_str(), &i.destinations[*n].name]);
    let mut out = Vec::new();
    for (_, i, n) in page {
        let generations = i.lanes.layout.generations.iter().map(|g| (g.first, g.lanes as u32)).collect();
        let layout = Layout { generations, workers: i.config.slots() };
        let d = &i.destinations[n];
        let (name, id) = (&d.name, &d.id);
        let lanes: Vec<Lane> = engine
            .store
            .lanes(*id)
            .await?
            .into_iter()
            .map(|r| Lane {
                lane: r.lane,
                waiting: r.waiting.max(0) as u64,
                head: Head {
                    id: r.head_id,
                    key: caller.key(r.ordering_key),
                    received_at: r.received_at,
                    attempts: r.attempts,
                    last_error: caller.error(r.last_error),
                    last_attempt: (r.attempts > 0).then_some(r.updated_at),
                },
            })
            .collect();
        let paused = engine.paused(*id).is_some();
        let last_sent = d.stats.last_sent.get();
        let held = i.lanes.holding(n);
        let h = hotspots::analyze(&lanes, &layout, &held, paused, last_sent, now);
        let blocked: Vec<i32> = h.workers.iter().filter_map(|w| w.blocked_by).collect();
        let held_by = |lane: i32| held.iter().find(|(l, _)| *l == lane).map(|(_, by)| by.clone()).unwrap_or_default();
        // Most waiting first (as stored), then anything that must be seen.
        let shown = lanes
            .iter()
            .enumerate()
            .filter(|(n, l)| *n < listed || blocked.contains(&l.lane) || layout.worker_of(l.lane).is_none());
        out.push(DestinationHotspots {
            interface: i.config.name.clone(),
            destination: name.clone(),
            paused,
            lanes_total: layout.lanes(),
            workers_total: layout.workers,
            waiting: h.waiting,
            lanes_waiting: h.lanes_waiting,
            summary: h.summary,
            findings: h.findings.into_iter().map(finding).collect(),
            workers: h
                .workers
                .iter()
                .map(|w| WorkerInfo {
                    worker: w.worker,
                    lanes_waiting: w.lanes_waiting,
                    waiting: w.waiting,
                    blocked_by: w.blocked_by,
                })
                .collect(),
            lanes: shown
                .map(|(_, l)| LaneInfo {
                    lane: l.lane,
                    name: layout.name(l.lane),
                    old: layout.is_old(l.lane),
                    worker: layout.worker_of(l.lane),
                    waiting: l.waiting,
                    held: Some(held_by(l.lane)).filter(|by| !by.is_empty()).map(|by| {
                        let names: Vec<String> =
                            by.iter().map(|&b| layout.name(b).trim_start_matches("old lane ").to_string()).collect();
                        format!("waits for old lane{} {}", if names.len() == 1 { "" } else { "s" }, names.join(", "))
                    }),
                    held_by: held_by(l.lane),
                    head: HeadInfo {
                        id: l.head.id,
                        ordering_key: l.head.key.clone(),
                        received_at: l.head.received_at,
                        waiting_seconds: (now - l.head.received_at).num_seconds().max(0) as u64,
                        attempts: l.head.attempts,
                        last_error: l.head.last_error.clone(),
                        last_attempt_at: l.head.last_attempt,
                    },
                })
                .collect(),
        });
    }
    Ok(Json(HotspotPage { destinations: out, next_before, matched, keys_hidden: caller.keys_hidden() }))
}

/// Messages read by default, and at most (`last`).
const LAST: usize = 1000;
const MAX_LAST: usize = 10_000;
/// Keys listed by default, and at most.
const KEYS: usize = 10;
const MAX_KEYS: usize = 100;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TrafficQuery {
    /// How many of the interface's latest messages to count (default 1000, at most 10000): more
    /// smooths out a burst, fewer shows what's happening now. A quiet feed's 10,000 can reach days
    /// back, into partitions read from disk: seconds instead of milliseconds.
    last: Option<usize>,
    /// The busiest keys to list (default 10, at most 100).
    keys: Option<usize>,
}

/// Where an interface's latest messages went.
#[derive(Serialize, ToSchema)]
pub struct TrafficInfo {
    interface: String,
    /// Messages counted (up to `last`).
    seen: u64,
    /// The oldest and newest of them.
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    /// The interface has an ordering key; without one, every message is in one lane.
    keyed: bool,
    /// Lanes configured (`ordering.partitions`), and workers per destination.
    lanes_total: u32,
    workers_total: u32,
    /// Messages whose key read empty: all in one lane (*keyless*), not counted in `lanes`,
    /// `workers` or `keys`.
    empty_keys: u64,
    /// Messages per lane, most first; lanes that got none aren't listed.
    lanes: Vec<LaneTraffic>,
    /// Messages per worker, most first (each destination has a worker of each number).
    workers: Vec<WorkerTraffic>,
    /// The busiest keys, most first.
    keys: Vec<KeyTraffic>,
    /// How many different keys there were.
    distinct_keys: u64,
    /// In a cluster: messages per member, by the lanes each reads (`lane_leases`), most first.
    /// Empty for an engine on its own.
    members: Vec<MemberTraffic>,
    /// In a cluster: messages in lanes no member reads yet.
    unread: u64,
    /// The busiest lane's share of the newest `ordering`'s lanes (0–1), as `monitor.hotspot`
    /// judges it; absent with fewer than 2 lanes.
    busiest_share: Option<f64>,
    /// `monitor.hotspot` would call these messages a hotspot (the interface's state uses its own
    /// latest `monitor.hotspot.last`, counted as they arrive at this engine).
    hot: bool,
    /// In operations' words: "1,000 messages in 4 min (4.0 a second) over 14 of 16 lanes; the
    /// busiest, lane 7, carried 64% (an even share is 6%); one key carried 61%".
    summary: String,
    /// The caller may not read payloads, so the keys' values are left out (keys are usually
    /// patient identifiers); their counts are still listed.
    keys_hidden: bool,
}

#[derive(Serialize, ToSchema)]
pub struct LaneTraffic {
    /// Its number as stored (as `GET /hotspots` names it).
    lane: i32,
    /// As configured: "lane 8", or "old lane 40" (of an earlier `ordering`).
    name: String,
    /// The worker that sends it, per destination; none for a lane of no `ordering` this engine
    /// knows.
    worker: Option<u32>,
    messages: u64,
    /// Of the messages counted in lanes (0–1).
    share: f64,
    /// In a cluster: the member that reads it (`engines.instance`); none yet, or on its own.
    reader: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct WorkerTraffic {
    worker: u32,
    messages: u64,
    share: f64,
}

#[derive(Serialize, ToSchema)]
pub struct KeyTraffic {
    /// Absent for callers without the `payloads` permission (`keys_hidden`).
    key: Option<String>,
    messages: u64,
    share: f64,
    /// The lane its messages go to.
    lane: i32,
}

#[derive(Serialize, ToSchema)]
pub struct MemberTraffic {
    /// `engines.instance`.
    member: String,
    host: String,
    /// Lanes of this interface it reads.
    lanes: u32,
    messages: u64,
    share: f64,
}

/// Where an interface's latest messages went: per lane, per worker, its busiest keys and, in a
/// cluster, per member (by the lanes each reads). Each lane is sent by one worker per
/// destination, one message at a time, so a lane that gets most of the messages is sent no faster
/// than one worker sends: the usual cause is one key sending far more than the rest. Read from
/// the database when asked (the interface's latest `last` messages, every member's intake);
/// nothing is counted in the background but the lanes `monitor.hotspot` watches.
#[utoipa::path(
    get, path = "/interfaces/{name}/traffic", operation_id = "get_interface_traffic", tag = "engine",
    params(("name" = String, Path, description = "The interface."), TrafficQuery),
    responses((status = 200, body = TrafficInfo), (status = 404, body = super::ErrorBody))
)]
async fn traffic(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    Query(q): Query<TrafficQuery>,
) -> ApiResult<TrafficInfo> {
    let i = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    let last = q.last.unwrap_or(LAST).clamp(1, MAX_LAST);
    let top = q.keys.unwrap_or(KEYS).min(MAX_KEYS);
    let generations = i.lanes.layout.generations.iter().map(|g| (g.first, g.lanes as u32)).collect();
    let layout = Layout { generations, workers: i.config.slots() };
    let arrivals = engine.store.recent_arrivals(&name, last as i64).await?;
    let readers = engine.store.lane_readers(&name).await?;
    let counted: Vec<ductus_core::traffic::Arrival> = arrivals
        .iter()
        .map(|a| ductus_core::traffic::Arrival { lane: a.lane, key: a.key.as_deref(), received_at: a.received_at })
        .collect();
    let by: Vec<(i32, &str, &str)> = readers.iter().map(|r| (r.lane, r.instance.as_str(), r.host.as_str())).collect();
    let t = ductus_core::traffic::traffic(&counted, &layout, &by, top, &i.config.monitor.hotspot);
    let in_lanes = (t.seen - t.empty).max(1) as f64;
    let share = |n: u64| (n as f64 / in_lanes * 1000.0).round() / 1000.0;
    let reader = |lane: i32| readers.iter().find(|r| r.lane == lane).map(|r| r.instance.clone());
    Ok(Json(TrafficInfo {
        interface: name.clone(),
        seen: t.seen,
        from: t.from,
        to: t.to,
        keyed: t.keyed,
        lanes_total: layout.lanes(),
        workers_total: layout.workers,
        empty_keys: t.empty,
        lanes: t
            .lanes
            .iter()
            .map(|l| LaneTraffic {
                lane: l.at,
                name: layout.name(l.at),
                worker: layout.worker_of(l.at),
                messages: l.messages,
                share: share(l.messages),
                reader: reader(l.at),
            })
            .collect(),
        workers: t
            .workers
            .iter()
            .map(|w| WorkerTraffic { worker: w.at as u32, messages: w.messages, share: share(w.messages) })
            .collect(),
        keys: t
            .keys
            .iter()
            .map(|k| KeyTraffic {
                key: caller.key(Some(k.key.clone())),
                messages: k.messages,
                share: share(k.messages),
                lane: k.lane,
            })
            .collect(),
        distinct_keys: t.distinct_keys,
        members: t
            .members
            .iter()
            .map(|m| MemberTraffic {
                member: m.instance.clone(),
                host: m.host.clone(),
                lanes: m.lanes,
                messages: m.messages,
                share: share(m.messages),
            })
            .collect(),
        unread: t.unread,
        busiest_share: t
            .busiest
            .as_ref()
            .filter(|b| b.seen > 0)
            .map(|b| (b.busiest as f64 / b.seen as f64 * 1000.0).round() / 1000.0),
        hot: t.hot,
        summary: t.summary,
        keys_hidden: caller.keys_hidden(),
    }))
}
