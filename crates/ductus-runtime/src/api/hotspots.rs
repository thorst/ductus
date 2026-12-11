//! Hotspots: per destination with a backlog, the lanes it waits in, what's first in each, and
//! which worker a failing message holds up (`ductus_core::hotspots`).

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use axum::Json;
use axum::extract::Query;
use chrono::{DateTime, Utc};
use ductus_core::hotspots::{self, Head, Kind, Lane, Layout};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(hotspots))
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
