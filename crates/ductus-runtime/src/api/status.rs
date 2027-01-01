//! The engine, its interfaces, drain mode and live updates.

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use crate::activity::Paused;
use crate::control::{DrainState, Engine, Running, Snapshot};
use crate::stats::{self, DestinationStats, Histogram, InterfaceStats};
use axum::Json;
use axum::extract::Path;
use axum::response::sse::{Event, KeepAlive, Sse};
use chrono::{DateTime, Utc};
use ductus_core::about::given;
use ductus_core::config::{Destination, HttpMode, Isolation, Source};
use ductus_store::Role;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new()
        .routes(routes!(health))
        .routes(routes!(ready))
        .routes(routes!(engine))
        .routes(routes!(interfaces))
        .routes(routes!(interface))
        .routes(routes!(interface_openapi))
        .routes(routes!(history))
        .routes(routes!(drain_status, drain, resume))
        .routes(routes!(clear_lookups))
        .routes(routes!(pause, unpause))
        .routes(routes!(pause_key, resume_key))
        .routes(routes!(key_pauses))
        .routes(routes!(pause_link, resume_link))
        .routes(routes!(console, end_console))
        .routes(routes!(events))
}

/// How much history to read.
#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HistoryQuery {
    /// Entries older than this one (the previous page's `next_before`).
    before: Option<String>,
    /// Page size, at most 200 (default 50).
    limit: Option<usize>,
    /// Every start that ran it, not only those that changed it; with the `audit` permission, also
    /// payload reads and refused attempts from the audit log.
    all: Option<bool>,
    /// Only what touches its source (`source:`, `format`, `ordering`, `dedupe`, `durability`,
    /// `about.from`, `monitor`'s times; an HTTP `respond` interface's code). Not with `destination`.
    source: Option<bool>,
    /// Only what touches this destination (one of the page's `destinations`): its block in
    /// interface.yaml, the interface's settings it has none of its own for, the files its code
    /// loads, its pauses, resends and alerts, its documentation.
    destination: Option<String>,
}

/// One timeline of who changed what and why for an interface, newest first: the git commits that
/// changed its files (its interface.yaml, its code and the shared files it imports), the
/// deployments that changed its code, the audit log's entries naming it and its documentation's
/// changes. Each entry says which parts it touches (`touches`); `source=true` or
/// `destination=NAME` returns only one part's.
#[utoipa::path(
    get, path = "/interfaces/{name}/history", tag = "engine", operation_id = "get_interface_history",
    params(("name" = String, Path, description = "Interface name"), HistoryQuery),
    responses(
        (status = 200, body = crate::history::Page),
        (status = 400, body = super::ErrorBody),
        (status = 404, body = super::ErrorBody)
    )
)]
async fn history(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    axum::extract::Query(q): axum::extract::Query<HistoryQuery>,
) -> ApiResult<crate::history::Page> {
    let Some(running) = engine.interface(&name) else {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    };
    let destinations = running.config.destinations().map(|(n, _)| n.to_string()).collect();
    use crate::history::Part;
    let part = match (q.source.unwrap_or(false), q.destination.filter(|d| !d.trim().is_empty())) {
        (true, Some(_)) => return Err(ApiError::bad_request("`source` and `destination` can't be asked together")),
        (true, None) => Some(Part::Source),
        (false, Some(d)) => Some(Part::Destination(d)),
        (false, None) => None,
    };
    let all = q.all.unwrap_or(false);
    let query = crate::history::Query {
        interface: name,
        before: q.before.filter(|b| !b.trim().is_empty()),
        limit: q.limit.unwrap_or(50).clamp(1, 200),
        all,
        reads: all && caller.can("audit"),
        part,
    };
    let sources = crate::history::Sources {
        store: Some(&engine.store),
        root: &engine.root,
        paths: Default::default(),
        current: None,
        destinations,
    };
    let page = crate::history::read(sources, &query).await.map_err(|e| {
        let unknown = e.downcast_ref::<crate::history::UnknownPart>().is_some();
        if unknown || (query.before.is_some() && format!("{e:#}").contains("isn't a place in the timeline")) {
            ApiError::bad_request(format!("{e:#}"))
        } else {
            ApiError::from(e)
        }
    })?;
    Ok(Json(page))
}

#[derive(Serialize, ToSchema)]
pub struct Health {
    /// Always `ok` when the engine answers.
    status: &'static str,
    /// `accepting`, `draining` or `drained`: a load balancer can stop sending when it isn't
    /// `accepting`.
    drain: &'static str,
}

/// Is the engine up? Needs no token (for load balancers and monitoring).
#[utoipa::path(get, path = "/health", operation_id = "get_health", tag = "engine", security(()), responses((status = 200, body = Health)))]
async fn health(engine: Eng) -> Json<Health> {
    Json(Health { status: "ok", drain: drain_label(engine.drain_state()) })
}

#[derive(Serialize, ToSchema)]
pub struct Ready {
    /// True once the engine has started, holds its interfaces and takes messages, until it begins
    /// to stop.
    ready: bool,
    /// Why not, when it isn't: `starting`, `stopping`, `draining`, `drained` or `cut off from the
    /// database` (its lock connection is lost: sending, file pickup and schedules wait).
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
}

/// Should this engine get traffic? 200 once it has started and holds its interfaces, 503 with
/// why while it starts, stops, drains, or has lost its database lock connection. Needs no token:
/// for load balancers and Kubernetes' readiness probe (`/health` is the liveness probe: it answers
/// whenever the process does).
#[utoipa::path(get, path = "/ready", operation_id = "get_ready", tag = "engine", security(()),
    responses((status = 200, body = Ready), (status = 503, body = Ready)))]
async fn ready(engine: Eng) -> (axum::http::StatusCode, Json<Ready>) {
    let why = ready_why(
        engine.ready.load(std::sync::atomic::Ordering::SeqCst),
        engine.shutdown.is_cancelled(),
        engine.drain_state(),
        engine.ownership.is_held(),
    );
    let status = if why.is_none() { axum::http::StatusCode::OK } else { axum::http::StatusCode::SERVICE_UNAVAILABLE };
    (status, Json(Ready { ready: why.is_none(), why }))
}

/// Why an engine isn't ready (`ready`), if it isn't: stopping first (it never comes back), then
/// starting, a drain, a lost lock.
fn ready_why(started: bool, stopping: bool, drain: DrainState, holds: bool) -> Option<&'static str> {
    match drain {
        _ if stopping => Some("stopping"),
        DrainState::Draining { .. } => Some("draining"),
        DrainState::Drained { .. } => Some("drained"),
        DrainState::Accepting if !started => Some("starting"),
        DrainState::Accepting if !holds => Some("cut off from the database"),
        DrainState::Accepting => None,
    }
}

#[derive(Serialize, ToSchema)]
pub struct DrainStatus {
    /// `accepting`, `draining` or `drained`.
    state: &'static str,
    /// When draining started, or when it finished.
    since: Option<DateTime<Utc>>,
    /// The engine exits once drained.
    stop_when_drained: bool,
    /// Deliveries still to go, over all interfaces.
    pending: i64,
    /// Interfaces still holding pending deliveries (a destination that's down, or a stopped
    /// interface, keeps a drain from finishing).
    waiting_for: Vec<String>,
    /// Paused destinations (`interface/destination`): they keep their messages and don't hold
    /// the drain up.
    paused: Vec<String>,
}

fn drain_label(state: DrainState) -> &'static str {
    match state {
        DrainState::Accepting => "accepting",
        DrainState::Draining { .. } => "draining",
        DrainState::Drained { .. } => "drained",
    }
}

fn drain_report(engine: &Engine, snapshot: &Snapshot) -> DrainStatus {
    let interfaces = engine.interfaces();
    let state = engine.drain_state();
    let (since, stop) = match state {
        DrainState::Accepting => (None, false),
        DrainState::Draining { since, stop } | DrainState::Drained { since, stop } => (Some(since), stop),
    };
    let pending = |i: &Running| {
        let live = i.destinations.iter().filter(|d| engine.paused(d.id).is_none());
        live.map(|d| snapshot.queue(d.id).pending).sum::<i64>()
    };
    let paused = interfaces.iter().flat_map(|i| {
        let paused = i.destinations.iter().filter(|d| engine.paused(d.id).is_some());
        paused.map(|d| format!("{}/{}", i.config.name, d.name))
    });
    DrainStatus {
        state: drain_label(state),
        since,
        stop_when_drained: stop,
        pending: interfaces.iter().map(|i| pending(i)).sum(),
        waiting_for: interfaces.iter().filter(|i| pending(i) > 0).map(|i| i.config.name.clone()).collect(),
        paused: paused.collect(),
    }
}

#[derive(Serialize, ToSchema)]
pub struct EngineInfo {
    version: &'static str,
    environment: String,
    /// The server's name.
    host: String,
    started_at: DateTime<Utc>,
    uptime_seconds: i64,
    interfaces: usize,
    /// Interfaces stopped because their code ran away (their messages wait).
    stopped: usize,
    drain: DrainStatus,
    /// Calls from interface code to each database and API in resources.yaml (`fetch`: URLs
    /// called directly), since the engine started.
    resources: Vec<ResourceCalls>,
    /// The cache every interface's lookups share (`cache` in the code).
    lookups: LookupsHeld,
    /// Each worker thread's JavaScript isolate, by thread name: its heap and garbage collections as
    /// of its last collection (an isolate that allocates nothing collects nothing: its numbers
    /// then stand still, since nothing changed).
    isolates: Vec<IsolateInfo>,
    /// False while the engine has lost the database connection that holds its interfaces:
    /// sending, file pickup and schedules wait until it is back (receiving goes on).
    holds_interfaces: bool,
    /// The cluster this engine is a member of (`ductus run --cluster`, the official build): its
    /// interfaces' lanes are shared with the other members. Absent: an engine on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    cluster: Option<String>,
    /// A cluster member's pools (`ductus run --pool`): it runs only the interfaces whose `pool:` is
    /// one of them. Absent: the pool `default`, or not in a cluster.
    #[serde(skip_serializing_if = "Option::is_none")]
    pools: Option<Vec<String>>,
    /// A cluster member's role (`ductus run --role`): `intake` (listens and stores, sends nothing)
    /// or `deliver` (sends, listens for nothing). Absent: both, or not in a cluster.
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    /// How many lanes this cluster member reads (the coordinator leases each lane of a clustered
    /// interface to one member). Absent: not in a cluster.
    #[serde(skip_serializing_if = "Option::is_none")]
    lanes: Option<i64>,
    /// Other engines running on this database, oldest first, and the interfaces each runs.
    /// An interface runs on one engine at a time.
    others: Vec<OtherEngine>,
    /// How this engine took over from the one before it (`systemctl reload`: an upgrade or a
    /// project deploy); none after a plain start.
    handover: Option<Handover>,
    /// What this engine's start (or handover) recorded about the code it runs: by whom, why, the
    /// git commit, how many interfaces changed. None while it's being recorded, or when it couldn't
    /// be (the log says why).
    deployment: Option<DeploymentInfo>,
    /// Release mode (`ductus run --releases`): what it runs and this environment's rules for
    /// deploys. None in folder mode: deploys are refused there (`ductus handover` applies the folder).
    releases: Option<ReleaseMode>,
}

/// An engine in release mode, and what this environment takes.
#[derive(Serialize, ToSchema)]
pub struct ReleaseMode {
    /// The project it runs (its release's, or `DUCTUS_RELEASE_PROJECT`); none before the first
    /// deploy when no project is named.
    project: Option<String>,
    /// The release it runs, in hex; none before the first deploy.
    running: Option<String>,
    /// Environments a release must have been deployed to first (`DUCTUS_DEPLOY_REQUIRES`); empty: none.
    requires: Vec<String>,
    /// Branches a release must be made on (`DUCTUS_DEPLOY_BRANCHES`, a trailing `*` matches the
    /// start); empty: any.
    branches: Vec<String>,
    /// How long a deploy may reuse a passing check instead of running the gate again
    /// (`DUCTUS_DEPLOY_REUSE_CHECK`); 0: the gate runs at every deploy.
    reuse_check_seconds: u64,
    /// The engine this one pulls releases from (`DUCTUS_PROMOTE_FROM`); none: releases come by
    /// upload, `ductus deploy` or `--from`.
    promote_from: Option<String>,
}

impl ReleaseMode {
    fn of(r: &crate::deploy::Releases) -> Self {
        Self {
            project: r.project(),
            running: r.running().map(|r| r.hex()),
            requires: r.mode.requires.clone(),
            branches: r.mode.branches.clone(),
            reuse_check_seconds: r.mode.reuse_check.as_secs(),
            promote_from: r.mode.promote_from.as_ref().map(|u| u.url.clone()),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct DeploymentInfo {
    /// The deployment's id (`deployments.id`).
    id: i32,
    at: DateTime<Utc>,
    /// `start` (someone ran it), `service` (systemd or the Windows service started it), `handover`,
    /// `deploy` (a release applied in place: the engine kept running, only the changed interfaces
    /// took their new code) or `reload` (the project folder applied in place, the same way).
    how: &'static str,
    /// The account that started it, the person who asked for the handover, deploy or reload, or
    /// `systemd (systemctl reload)`.
    by: String,
    /// Why (`ductus handover -m`); none when nobody said.
    reason: Option<String>,
    /// The project's git commit (HEAD); none without a git repository.
    git_commit: Option<String>,
    /// Files the interfaces run that aren't the commit's (changed since, or not in it); none
    /// without git.
    uncommitted: Option<Vec<String>>,
    /// Interfaces whose code version is new for them with this deployment.
    changed: usize,
    /// Release mode (`ductus run --releases`): the release it runs, in hex; none in folder mode.
    /// Its commit and files not committed are then the release's.
    release: Option<String>,
}

/// What an interface runs, and the deployment it came with.
#[derive(Serialize, ToSchema)]
pub struct CodeInfo {
    /// The code version: a hash of its interface.yaml and every file its code loads, shown as its
    /// first 12 hex characters (the same for the same files on any machine).
    version: String,
    /// All 64 hex characters.
    hash: String,
    /// The deployment this version came with (an earlier one when this start changed nothing).
    since: DeploymentRef,
}

#[derive(Serialize, ToSchema)]
pub struct DeploymentRef {
    deployment: i32,
    at: DateTime<Utc>,
    by: String,
    reason: Option<String>,
    git_commit: Option<String>,
}

impl DeploymentInfo {
    fn of(d: &crate::deployment::Deployment) -> Self {
        Self {
            id: d.id,
            at: d.at,
            how: d.how,
            by: d.by.clone(),
            reason: d.reason.clone(),
            git_commit: d.git_commit.clone(),
            uncommitted: d.uncommitted.clone(),
            changed: d.changed,
            release: d.release.clone(),
        }
    }
}

impl CodeInfo {
    fn of(r: &ductus_store::Running) -> Self {
        Self {
            version: crate::code::short(&r.version),
            hash: crate::code::hex(&r.version),
            since: DeploymentRef {
                deployment: r.since.deployment,
                at: r.since.at,
                by: r.since.by.clone(),
                reason: r.since.reason.clone(),
                git_commit: r.since.git_commit.clone(),
            },
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Handover {
    /// The version it took over from.
    from_version: String,
    from_pid: u32,
    /// When it held the interfaces.
    at: DateTime<Utc>,
    /// From the old engine's stop until this one sent (receiving never stopped).
    sending_paused_ms: u64,
    /// In the same process as the engine it took over from (containers, a plain `ductus run`:
    /// `from_pid` is this one's); false: a new process (Linux under systemd, the Windows service).
    in_process: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OtherEngine {
    host: String,
    pid: i32,
    version: String,
    environment: String,
    started_at: DateTime<Utc>,
    /// The interfaces it runs (respond-mode HTTP interfaces aren't claimed, so not listed). A
    /// cluster member: those it shares with the other members, whether or not it holds their owner
    /// row (the member that runs their file pickup and schedules).
    interfaces: Vec<String>,
    /// A standby (`ductus run --standby`, the official build): it runs nothing and takes this
    /// environment's interfaces over if the engine running them ends.
    standby: bool,
    /// The cluster it's a member of (`ductus run --cluster`, the official build). Absent: none.
    #[serde(skip_serializing_if = "Option::is_none")]
    cluster: Option<String>,
    /// A cluster member's pools (`ductus run --pool`). Absent: the pool `default`, or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pools: Option<Vec<String>>,
    /// A cluster member's role (`ductus run --role`): `intake` or `deliver`. Absent: both.
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    /// How many lanes a cluster member reads. Absent: not in a cluster.
    #[serde(skip_serializing_if = "Option::is_none")]
    lanes: Option<i64>,
}

impl OtherEngine {
    fn of(e: ductus_store::EngineRow) -> Self {
        // A member runs what it shares (`runs`) and what it owns: an owner row can outlast the
        // member's rows for a moment while the coordinator passes it on.
        let mut interfaces = e.interfaces;
        if e.cluster.is_some() {
            interfaces.extend(e.runs);
            interfaces.sort();
            interfaces.dedup();
        }
        Self {
            lanes: e.cluster.is_some().then_some(e.lanes),
            host: e.host,
            pid: e.pid,
            version: e.version,
            environment: e.environment,
            started_at: e.started_at,
            interfaces,
            standby: e.standby,
            cluster: e.cluster,
            pools: e.pools,
            role: e.role,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct ResourceCalls {
    /// `db`, `api` or `fetch`.
    kind: String,
    name: String,
    calls: Timing,
    /// Calls that failed (network, SQL, timeout; an HTTP error status is an answer, not a failure).
    errors: u64,
    /// Lookups answered from the shared cache instead of a call.
    kept: u64,
    /// Lookups answered with a kept answer past its time, as the source couldn't be reached.
    stale: u64,
}

/// What the shared lookup cache holds (never the answers themselves: they may be patient data).
#[derive(Serialize, ToSchema)]
pub struct LookupsHeld {
    answers: usize,
    /// About how much memory they take.
    bytes: usize,
    /// The most it may hold (`lookups.cache_mb` in ductus.yaml).
    limit_bytes: usize,
}

impl LookupsHeld {
    fn of(held: crate::lookup_cache::Held, limit_bytes: usize) -> Self {
        Self { answers: held.answers, bytes: held.bytes, limit_bytes }
    }
}

/// A worker thread's isolate (`GET /engine` `isolates`).
#[derive(Serialize, ToSchema)]
pub struct IsolateInfo {
    /// `pool-N` (a shared pool thread), `<interface>-wN` (a dedicated interface's worker N) or
    /// `<interface>-debug` (`ductus dev --inspect`).
    thread: String,
    /// The one interface it runs (a dedicated or debugged thread); none for a pool thread, whose
    /// isolate holds all its interfaces (its heap can't be told apart per interface).
    interface: Option<String>,
    /// The interfaces whose code it runs now, by name (a pool thread's may be many).
    runs: Vec<String>,
    #[serde(flatten)]
    heap: HeapNumbers,
    /// Set while what it keeps after each full collection has risen for hours of steady traffic:
    /// its code may keep something per message.
    rising: Option<HeapRise>,
}

/// What an isolate keeps after a full collection (`old_live_bytes`) rose at each of its last three
/// full collections, over at least 3 hours of steady traffic, by at least 1 MB and 10% in all. V8
/// runs full collections rarely (code that keeps something runs one each time its old generation
/// about doubles), so it stands between them; it ends at a full collection that doesn't rise, and
/// with a deploy to its thread or a restart.
#[derive(Serialize, ToSchema)]
pub struct HeapRise {
    /// `old_live_bytes` at the first of those collections.
    from_bytes: u64,
    /// At the last.
    to_bytes: u64,
    /// Whole hours from the first to the last (3 or more).
    hours: u32,
}

impl HeapRise {
    fn of(r: crate::heap_trend::Rise) -> Self {
        Self { from_bytes: r.from, to_bytes: r.to, hours: r.hours }
    }
}

/// An interface's isolate (`GET /interfaces/{name}` `isolates`).
#[derive(Serialize, ToSchema)]
pub struct InterfaceIsolate {
    /// Its worker thread: `<interface>-wN` (a dedicated interface's worker N), `pool-N` (the
    /// shared pool thread it was placed on) or `<interface>-debug` (`ductus dev --inspect`).
    thread: String,
    /// Other interfaces whose code runs in the same isolate: 0 on a dedicated thread. On a pool
    /// thread the heap is theirs and this one's together (it can't be told apart per interface).
    shared_with: usize,
    #[serde(flatten)]
    heap: HeapNumbers,
    /// Set while what it keeps after each full collection has risen for hours of steady traffic
    /// (on a pool thread: any of its interfaces' code may be the cause).
    rising: Option<HeapRise>,
}

/// An isolate's heap and garbage collections, as of its last collection.
#[derive(Serialize, ToSchema)]
pub struct HeapNumbers {
    /// Bytes its objects take after the last collection.
    heap_used_bytes: u64,
    /// Bytes V8 has reserved for its heap.
    heap_total_bytes: u64,
    /// Its heap limit (`isolates.heap_mb`, raised by a quarter each time code that reached it is
    /// stopped).
    heap_limit_bytes: u64,
    /// The old generation right after the last full collection: what the code keeps (0 before
    /// the first one). Rising across hours of steady traffic means code keeps something per message.
    old_live_bytes: u64,
    /// Bytes it has allocated since it was made.
    allocated_bytes: u64,
    /// Minor (young generation) collections and the time they paused its code.
    minor_collections: u64,
    minor_pause_ms: f64,
    /// Major (full) collections and the time they paused its code.
    major_collections: u64,
    major_pause_ms: f64,
}

impl IsolateInfo {
    fn of(i: stats::IsolateHeap) -> Self {
        let rising = i.rising.map(HeapRise::of);
        Self { thread: i.thread, interface: i.interface, runs: i.hosts, heap: HeapNumbers::of(&i.heap), rising }
    }
}

impl InterfaceIsolate {
    fn of(i: stats::IsolateHeap) -> Self {
        let (shared_with, rising) = (i.hosts.len().saturating_sub(1), i.rising.map(HeapRise::of));
        Self { thread: i.thread, shared_with, heap: HeapNumbers::of(&i.heap), rising }
    }
}

/// `InterfaceStatus::memory`: the advice when an isolate its code runs in is rising.
fn memory(isolates: &[stats::IsolateHeap], interface: &str) -> Option<String> {
    let mut threads = 0;
    let mut rising = Vec::new();
    for i in isolates.iter().filter(|i| i.runs(interface)) {
        threads += 1;
        if let Some(r) = i.rising {
            rising.push((i.thread.as_str(), r, i.hosts.len().saturating_sub(1)));
        }
    }
    crate::heap_trend::advice(&rising, threads)
}

impl HeapNumbers {
    fn of(h: &ductus_script::Heap) -> Self {
        let ms = |nanos: u64| nanos as f64 / 1e6;
        let (minor, major) = (ductus_script::GcKind::Minor as usize, ductus_script::GcKind::Major as usize);
        Self {
            heap_used_bytes: h.used,
            heap_total_bytes: h.total,
            heap_limit_bytes: h.limit,
            old_live_bytes: h.old_live,
            allocated_bytes: h.allocated,
            minor_collections: h.collections[minor],
            minor_pause_ms: ms(h.pause_nanos[minor]),
            major_collections: h.collections[major],
            major_pause_ms: ms(h.pause_nanos[major]),
        }
    }
}

/// The engine: version, environment, uptime, drain state.
#[utoipa::path(get, path = "/engine", operation_id = "get_engine", tag = "engine", responses((status = 200, body = EngineInfo)))]
async fn engine(engine: Eng, _caller: Caller) -> ApiResult<EngineInfo> {
    let interfaces = engine.interfaces();
    let snapshot = engine.snapshot().await?;
    // One read for every live engine: this one's row gives its lane count.
    let (me, others): (Vec<_>, Vec<_>) =
        engine.store.live_engines().await?.into_iter().partition(|e| e.instance == engine.instance);
    let cluster = engine.owner.cluster().map(str::to_string);
    Ok(Json(EngineInfo {
        version: env!("CARGO_PKG_VERSION"),
        environment: engine.environment.clone(),
        host: crate::doctor::hostname(),
        started_at: engine.started_at,
        uptime_seconds: (Utc::now() - engine.started_at).num_seconds(),
        interfaces: interfaces.len(),
        stopped: interfaces.iter().filter(|i| i.health.stopped().is_some()).count(),
        drain: drain_report(&engine, &snapshot),
        resources: engine
            .calls
            .all()
            .map(|(kind, name, s)| ResourceCalls {
                kind: kind.into(),
                name: name.into(),
                calls: Timing::of(&s.calls),
                errors: stats::get(&s.errors),
                kept: stats::get(&s.kept),
                stale: stats::get(&s.stale),
            })
            .collect(),
        lookups: LookupsHeld::of(engine.lookups.held(), engine.lookups.limit()),
        isolates: engine.isolates.read().into_iter().map(IsolateInfo::of).collect(),
        holds_interfaces: engine.ownership.is_held(),
        lanes: cluster.as_ref().map(|_| me.first().map_or(0, |m| m.lanes)),
        cluster,
        pools: Some(engine.owner.pools().to_vec()).filter(|p| !p.is_empty()),
        role: engine.owner.role().as_db().map(str::to_string),
        others: others.into_iter().map(OtherEngine::of).collect(),
        handover: engine.handed_over.get().map(|h| Handover {
            from_version: h.from.version.clone(),
            from_pid: h.from.pid,
            at: h.at,
            sending_paused_ms: h.sending_paused.as_millis() as u64,
            in_process: h.in_process,
        }),
        deployment: engine.deployment().as_deref().map(DeploymentInfo::of),
        releases: engine.releases.as_ref().map(ReleaseMode::of),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceStatus {
    name: String,
    /// `running`, or `stopped` (its code ran away: its messages wait until it's fixed and the
    /// engine restarted).
    state: &'static str,
    stopped_reason: Option<String>,
    /// False while draining.
    accepting: bool,
    /// A `source: link` interface whose sending engines were asked to hold their messages
    /// (`POST /interfaces/{name}/link/pause`); none when it takes them.
    link_paused: Option<LinkPauseInfo>,
    /// Its own `console` level for a while (`POST /interfaces/{name}/console`); none: the
    /// environment's.
    console: Option<ConsoleInfo>,
    /// Where messages come from: `mllp 0.0.0.0:6661`, `http POST /orders on 0.0.0.0:8080 (queue)`.
    source: String,
    /// Its source's kind, as interface.yaml names it: `mllp`, `http`, `file`, `sftp`,
    /// `schedule`, `internal` or `link`.
    source_kind: &'static str,
    /// `shared`, `dedicated` or `process` (its code in a process of its own, 1.1.8).
    isolation: &'static str,
    /// Parallel workers (dedicated) or 1 (shared, process).
    workers: u32,
    /// Days its messages are kept, as configured (none in respond mode: it stores nothing).
    /// `GET /retention` has changes in progress.
    retention_days: Option<i16>,
    description: Option<String>,
    owner: Option<String>,
    /// What it should have received (`monitor:` in interface.yaml), checked now.
    health: InterfaceHealth,
    /// Its worst state, its destinations' included (what the list sorts by): `ok`, `paused`,
    /// `keyless`, `behind`, `silent`, `error`, `missed`, `stalled`, `stopped` (best to worst;
    /// `keyless` to `silent` rank the same).
    worst: &'static str,
    /// Set while a JavaScript isolate its code runs in keeps more memory each hour of steady
    /// traffic (`isolates[].rising`), in words: what rose, on which thread, and what to look for
    /// ("this code may keep something per message"). On a pool thread it says the cause may be
    /// another interface's code there.
    memory: Option<String>,
    /// Counts since the engine started (they start at zero with it).
    since_start: InterfaceCounts,
    destinations: Vec<DestinationStatus>,
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceHealth {
    /// `ok`, `keyless` (its ordering or dedupe keys read empty in most of its latest messages:
    /// `empty_keys`), `silent` (nothing within `active_within`), `missed` (nothing by
    /// `active_by`) or `stopped` (best to worst).
    state: &'static str,
    /// In operations' words: "silent: nothing received for 47 min".
    summary: String,
    /// When something last arrived (kept across restarts).
    last_received_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct DestinationHealth {
    /// `ok`, `behind` (past its `behind` limit), `error` (has quarantined messages), `stalled`
    /// (messages wait, nothing finished for a minute) or `paused` (best to worst).
    state: &'static str,
    /// In operations' words: "behind 1,240 (oldest 12 min), catching up ~6 min; burst: 400/min
    /// received (normal 80)".
    summary: String,
    /// Which `behind` limit is past: `messages` or `age`.
    behind: Option<&'static str>,
    /// Seconds the oldest waiting message has waited.
    oldest_waiting_seconds: Option<u64>,
    /// Seconds to catch up at the last few minutes' rates (only while catching up).
    catch_up_seconds: Option<u64>,
    /// Why a backlog grows: `burst` (more arriving than normal for this hour of the week),
    /// `slow_receiver` (each send slower than normal).
    causes: Vec<&'static str>,
    /// When it last delivered (kept across restarts).
    last_sent_at: Option<DateTime<Utc>>,
    /// The last failure (a retry or a quarantine; kept across restarts).
    last_error: Option<LastError>,
    /// The last few minutes (none in the engine's first half minute).
    recent: Option<Rates>,
    /// Normal for this hour of the week, learned from the hours watched (none until then).
    normal: Rates,
}

#[derive(Serialize, ToSchema)]
pub struct LastError {
    at: DateTime<Utc>,
    /// In words that can't quote a message (`HTTP 400 Bad Request`, `transform failed: TypeError
    /// at interfaces/adt/route.ts:6:11`); the message has the full text (`GET /messages/{id}`).
    error: String,
}

#[derive(Serialize, ToSchema)]
pub struct Rates {
    /// Messages arriving per minute.
    received_per_min: Option<f64>,
    /// Messages finished per minute (sent, filtered or quarantined).
    #[serde(skip_serializing_if = "Option::is_none")]
    done_per_min: Option<f64>,
    /// A successful send's mean time.
    send_ms: Option<f64>,
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn destination_health(engine: &Engine, i: &Running, n: usize, snapshot: &Snapshot) -> DestinationHealth {
    use ductus_core::monitor::{Cause, Trend, Tripped};
    let now = Utc::now();
    let d = engine.diagnose(i, n, snapshot, now);
    let (id, stats) = (i.destinations[n].id, &i.destinations[n].stats);
    let (recent, normal_inflow, normal_send_ms) = engine.activity.trend(id, now);
    DestinationHealth {
        state: d.state.label(),
        summary: d.summary,
        behind: d.tripped.map(|t| match t {
            Tripped::Messages(_) => "messages",
            Tripped::Age(_) => "age",
        }),
        oldest_waiting_seconds: snapshot.oldest_age(id).map(|a| a.as_secs()),
        catch_up_seconds: match d.trend {
            Some(Trend::CatchingUp { eta }) => Some(eta.as_secs()),
            _ => None,
        },
        causes: d
            .causes
            .iter()
            .map(|c| match c {
                Cause::Burst { .. } => "burst",
                Cause::SlowReceiver { .. } => "slow_receiver",
            })
            .collect(),
        last_sent_at: stats.last_sent.get(),
        last_error: stats.last_error().map(|(at, error)| LastError { at, error }),
        recent: recent.map(|r| Rates {
            received_per_min: Some(round1(r.received as f64 / r.minutes)),
            done_per_min: Some(round1(r.done as f64 / r.minutes)),
            send_ms: r.send_ms.map(round1),
        }),
        normal: Rates {
            received_per_min: normal_inflow.map(round1),
            done_per_min: None,
            send_ms: normal_send_ms.map(round1),
        },
    }
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceCounts {
    /// Stored and queued.
    received: u64,
    /// Stored as duplicates, not queued.
    duplicates: u64,
    /// Couldn't be stored (the sender was told to retry).
    store_failures: u64,
    /// Respond mode: requests answered, how long they took in the engine, and how many failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    requests: Option<Timing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_errors: Option<u64>,
    /// Each message's receipt: from read to stored and acknowledged (keys and dedupe included).
    /// Not in respond mode (`requests` is).
    #[serde(skip_serializing_if = "Option::is_none")]
    receive: Option<Timing>,
}

/// How long something took, over every time since the engine started (estimated from histogram
/// buckets, like Prometheus does: good to a bucket's width).
#[derive(Serialize, ToSchema)]
pub struct Timing {
    count: u64,
    mean_ms: Option<f64>,
    p50_ms: Option<f64>,
    p95_ms: Option<f64>,
    p99_ms: Option<f64>,
}

impl Timing {
    fn of(h: &Histogram) -> Self {
        let ms = |d: Option<std::time::Duration>| d.map(|d| (d.as_secs_f64() * 1e4).round() / 10.0);
        Self {
            count: h.count(),
            mean_ms: ms(h.mean()),
            p50_ms: ms(h.quantile(0.5)),
            p95_ms: ms(h.quantile(0.95)),
            p99_ms: ms(h.quantile(0.99)),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct DestinationCounts {
    sent: u64,
    filtered: u64,
    quarantined: u64,
    /// Temporary failures (each retry counts).
    retries: u64,
    /// From receipt to sent, waiting in the queue included.
    latency: Timing,
    /// From stored to its worker's first pick-up (the backlog, a pause, its key's order): first
    /// tries only.
    wait: Timing,
    /// Each successful send (the receiver's time).
    send: Timing,
    /// The destination's function.
    transform: Timing,
}

fn interface_counts(s: &InterfaceStats, responds: bool) -> InterfaceCounts {
    InterfaceCounts {
        received: stats::get(&s.received),
        duplicates: stats::get(&s.duplicates),
        store_failures: stats::get(&s.store_failures),
        requests: responds.then(|| Timing::of(&s.requests)),
        request_errors: responds.then(|| stats::get(&s.request_errors)),
        receive: (!responds).then(|| Timing::of(&s.receive)),
    }
}

fn destination_counts(s: &DestinationStats) -> DestinationCounts {
    DestinationCounts {
        sent: stats::get(&s.sent),
        filtered: stats::get(&s.filtered),
        quarantined: stats::get(&s.quarantined),
        retries: stats::get(&s.retries),
        latency: Timing::of(&s.latency),
        wait: Timing::of(&s.wait),
        send: Timing::of(&s.send),
        transform: Timing::of(&s.transform),
    }
}

#[derive(Serialize, ToSchema)]
pub struct DestinationStatus {
    name: String,
    /// Where it sends: `mllp lab.local:5000`, `http api billing /charges`, `file out`.
    connector: String,
    /// Its `fallback:` (1.2.8), when it has one: where its messages go once its receiver has
    /// failed for `after`.
    fallback: Option<FallbackInfo>,
    /// A `ductus:` destination's connection (1.2.9): which receiving engine it sends to, when it
    /// has connected since the engine started.
    link: Option<LinkInfo>,
    /// Set when it isn't the interface's owner.
    owner: Option<String>,
    /// Waiting to be delivered.
    pending: i64,
    /// Needing a person.
    quarantined: i64,
    /// Set while it's paused on purpose (nothing sent or retried until resumed).
    paused: Option<PauseInfo>,
    /// How many of its ordering keys are paused (`GET .../keys` lists them): their messages are
    /// held, not counted in `pending`.
    paused_keys: usize,
    /// Its state and why: behind, stalled, errors, and how it compares with normal.
    health: DestinationHealth,
    /// Counts and timings since the engine started.
    since_start: DestinationCounts,
}

/// A destination's `fallback:` (1.2.8).
#[derive(Serialize, ToSchema)]
pub struct FallbackInfo {
    /// Where it sends, said as `connector` is: `mllp lab-dr.local:5000`, `file /data/held`.
    connector: String,
    /// How long the receiver's sends must have failed first, in seconds.
    after_seconds: u64,
    /// Messages sent there since the engine started.
    sent: u64,
}

/// A `ductus:` destination's connection, as its engine knows it.
#[derive(Serialize, ToSchema)]
pub struct LinkInfo {
    /// The receiving engine it sends to (`host:port`): the one connected to now, or last.
    receiver: String,
    /// Connected now.
    connected: bool,
    /// The receiver is one of its `standby` receivers, not its `host`.
    standby: bool,
    /// Since when it has sent to a standby.
    standby_since: Option<DateTime<Utc>>,
    /// How many times it moved to another receiver since the engine started.
    switches: u64,
}

#[derive(Serialize, ToSchema)]
pub struct PauseInfo {
    at: DateTime<Utc>,
    /// The token that paused it.
    by: String,
    /// Why, once someone says (it can be added after the pause).
    reason: Option<String>,
    reason_by: Option<String>,
    reason_at: Option<DateTime<Utc>>,
}

impl From<Paused> for PauseInfo {
    fn from(p: Paused) -> Self {
        Self { at: p.at, by: p.by, reason: p.reason, reason_by: p.reason_by, reason_at: p.reason_at }
    }
}

/// A link-sourced interface's pause: its sending engines hold their messages.
#[derive(Serialize, ToSchema)]
pub struct LinkPauseInfo {
    at: DateTime<Utc>,
    /// The token that paused it.
    by: String,
    /// Why (what the sending engines show on their destination's page).
    reason: Option<String>,
    /// When it ends by itself; none: when someone resumes it.
    until: Option<DateTime<Utc>>,
}

impl From<crate::link::LinkPause> for LinkPauseInfo {
    fn from(p: crate::link::LinkPause) -> Self {
        Self { at: p.at, by: p.by, reason: p.reason, until: p.until }
    }
}

/// An interface's own `console` level for a while.
#[derive(Serialize, ToSchema)]
pub struct ConsoleInfo {
    /// `debug`, `info`, `warn` or `off`.
    level: &'static str,
    at: DateTime<Utc>,
    /// When the environment's level applies again, by itself.
    until: DateTime<Utc>,
    /// Who asked for it.
    by: String,
    reason: Option<String>,
}

impl From<ductus_core::console::Momentary> for ConsoleInfo {
    fn from(m: ductus_core::console::Momentary) -> Self {
        Self { level: m.level.as_str(), at: m.since, until: m.until, by: m.by, reason: m.reason }
    }
}

#[derive(Serialize, ToSchema)]
pub struct SystemInfo {
    application: Option<String>,
    vendor: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceDetail {
    #[serde(flatten)]
    status: InterfaceStatus,
    /// The sending system and where its connections come from.
    from: SystemInfo,
    from_hosts: Vec<String>,
    /// The receiving system (destinations may name their own).
    to: SystemInfo,
    /// Longest the code may run without pausing.
    timeout_ms: u64,
    format: String,
    folder: String,
    /// The source's TLS, when it listens with it.
    source_tls: Option<SourceTls>,
    /// Who may connect to the source, when it has an `allow:` list (none: anyone).
    source_allow: Option<SourceAllow>,
    /// What it runs (its code version) and since which deployment; none while the start records
    /// it, or when it couldn't.
    code: Option<CodeInfo>,
    /// Its lanes, and whether a change of `ordering` is still under way.
    lanes: LanesInfo,
    /// The JavaScript isolates its code runs in, by thread: a dedicated interface's own (one per
    /// worker), a shared one's pool thread (with `shared_with` other interfaces). Empty while its
    /// code loads.
    isolates: Vec<InterfaceIsolate>,
}

/// An interface's lanes (`ordering`): how many, and while a change is under way, the earlier
/// lanes still holding messages (sent first) and how many new lanes wait behind them.
#[derive(Serialize, ToSchema)]
pub struct LanesInfo {
    /// The lanes configured: `ordering.partitions`, 1 without `ordering.key`.
    lanes: i32,
    /// Earlier `ordering`s whose lanes still hold messages, oldest first: empty unless `ordering`
    /// changed and what waited then isn't all sent yet.
    old: Vec<OldLanes>,
    /// New lanes held behind old ones sharing their keys, counted per destination.
    held: usize,
    /// In words, while changing: "changing from 64 to 32 lanes: messages in the old lanes are
    /// sent first; 3 lanes wait behind them".
    changing: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OldLanes {
    lanes: i32,
    /// `ordering.key` then (`""` without one); none: not recorded.
    key: Option<String>,
}

impl LanesInfo {
    fn of(lanes: &crate::lanes::Lanes, destinations: usize) -> Self {
        let layout = &lanes.layout;
        let old: Vec<OldLanes> = layout.generations[..layout.generations.len() - 1]
            .iter()
            .map(|g| OldLanes { lanes: g.lanes, key: if g.mixed { None } else { g.key.clone() } })
            .collect();
        let held = (0..destinations).map(|d| lanes.holding(d).len()).sum();
        let now = layout.newest().lanes;
        let changing = old.last().map(|before| {
            let wait = match held {
                0 => String::new(),
                1 => "; 1 lane waits behind them".to_string(),
                n => format!("; {n} lanes wait behind them"),
            };
            format!("changing from {} to {now} lanes: messages in the old lanes are sent first{wait}", before.lanes)
        });
        Self { lanes: now, old, held, changing }
    }
}

/// A listener's `allow:` list and how it's doing.
#[derive(Serialize, ToSchema)]
pub struct SourceAllow {
    /// The list as written: addresses, subnets and host names.
    entries: Vec<String>,
    /// Each host name in it with what it resolves to now.
    names: Vec<AllowedName>,
    /// Connections refused since the engine started (0 when this engine doesn't hold the listener).
    refused: u64,
    /// The last refused connection's address and time.
    last_refused_address: Option<String>,
    last_refused_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct AllowedName {
    name: String,
    /// The addresses let in for it: the last lookup that found some (kept when a later one fails).
    addresses: Vec<String>,
    /// When it was last looked up.
    checked_at: Option<DateTime<Utc>>,
    /// Why the last lookup failed, if it did.
    error: Option<String>,
}

impl SourceAllow {
    /// A listener's list, with what the running listener on its port knows (names and refusals).
    pub fn of(allow: &ductus_core::allow::Allow, source: &Source) -> Self {
        let port = match source {
            Source::Mllp { port, .. } | Source::Http { port, .. } => Some(*port),
            _ => None,
        };
        Self::on_port(allow, port)
    }

    pub fn on_port(allow: &ductus_core::allow::Allow, port: Option<u16>) -> Self {
        let running = port.and_then(crate::allow::on_port);
        let names = match &running {
            Some(a) => a
                .names()
                .into_iter()
                .map(|(name, r)| AllowedName {
                    name,
                    addresses: r.addresses.iter().map(|a| a.to_string()).collect(),
                    checked_at: r.checked_at,
                    error: r.error,
                })
                .collect(),
            None => Vec::new(),
        };
        let (refused, last) = running.map(|a| a.refused()).unwrap_or_default();
        Self {
            entries: allow.0.iter().map(|e| e.trim().to_string()).collect(),
            names,
            refused,
            last_refused_address: last.map(|(ip, _)| ip.to_string()),
            last_refused_at: last.map(|(_, at)| at),
        }
    }
}

/// TLS on an interface's listener.
#[derive(Serialize, ToSchema)]
pub struct SourceTls {
    /// `MLLP over TLS` or `HTTPS`.
    protocol: &'static str,
    /// Where: `0.0.0.0:6661`, `POST /orders on 0.0.0.0:8443 (queue)`.
    address: String,
    /// The `certificates:` pair it presents.
    certificate: String,
    /// Senders need a certificate this CA (a `certificates:` entry) issued; none: any sender.
    clients_ca: Option<String>,
    /// And one of these subjects (none: any the CA issued).
    subjects: Vec<String>,
}

fn source_tls(source: &Source) -> Option<SourceTls> {
    let (protocol, address, tls) = match source {
        Source::Mllp { host, port, tls: Some(t), .. } => ("MLLP over TLS", format!("{host}:{port}"), t),
        Source::Http { host, port, path, method, mode, tls: Some(t), .. } => {
            let mode = if *mode == HttpMode::Respond { "respond" } else { "queue" };
            ("HTTPS", format!("{} {path} on {host}:{port} ({mode})", method.to_ascii_uppercase()), t)
        }
        _ => return None,
    };
    Some(SourceTls {
        protocol,
        address,
        certificate: tls.certificate.clone(),
        clients_ca: tls.clients.as_ref().map(|c| c.ca.clone()),
        subjects: tls.clients.as_ref().map(|c| c.subjects.clone()).unwrap_or_default(),
    })
}

/// ` over TLS`, and who may send: ` over TLS, clients need a certificate from hospital-ca`.
fn tls_label(tls: &Option<ductus_core::tls::ListenTls>) -> String {
    match tls {
        None => String::new(),
        Some(t) => match &t.clients {
            None => " over TLS".into(),
            Some(c) => format!(" over TLS, clients need a certificate from {}", c.ca),
        },
    }
}

fn source_label(source: &Source) -> String {
    match source {
        Source::Mllp { host, port, tls, .. } => format!("mllp {host}:{port}{}", tls_label(tls)),
        Source::Http { host, port, path, method, mode, tls, .. } => {
            let mode = if *mode == HttpMode::Respond { "respond" } else { "queue" };
            let scheme = if tls.is_some() { "https" } else { "http" };
            format!("{scheme} {} {path} on {host}:{port} ({mode}){}", method.to_ascii_uppercase(), tls_label(tls))
        }
        Source::File(f) => format!("file {}/{}{}", f.dir.trim_end_matches('/'), f.pattern, opened(&f.pgp)),
        Source::Sftp(f) => format!(
            "sftp {}:{}/{}{}",
            f.server.as_deref().unwrap_or("?"),
            f.dir.trim_end_matches('/'),
            f.pattern,
            opened(&f.pgp)
        ),
        Source::Schedule(s) => match (&s.every, &s.cron) {
            (Some(every), _) => format!("schedule every {}", humanize(*every)),
            (_, Some(cron)) => format!("schedule cron {cron}"),
            _ => "schedule".into(),
        },
        Source::Internal => "internal (routed from other interfaces)".into(),
        Source::Link(l) => format!("Ductus link from {}", l.from.join(", ")),
    }
}

/// ` (OpenPGP: decrypted with `ours`, signed by `payer`)`, for a source with `pgp:`.
fn opened(pgp: &Option<ductus_core::pgp::Receive>) -> String {
    let Some(p) = pgp else { return String::new() };
    let parts: Vec<String> = [
        p.decrypt.as_ref().map(|k| format!("decrypted with `{k}`")),
        p.verify.as_ref().map(|k| format!("signed by `{k}`")),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(" (OpenPGP: {})", parts.join(", "))
}

/// ` (OpenPGP: encrypted to `payer`, signed with `ours`)`, for a destination with `pgp:`.
fn sealed(pgp: &Option<ductus_core::pgp::Send>) -> String {
    let Some(p) = pgp else { return String::new() };
    let parts: Vec<String> = [
        p.encrypt.as_ref().map(|k| format!("encrypted to `{k}`")),
        p.sign.as_ref().map(|k| format!("signed with `{k}`")),
        p.armor.then(|| "armored".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(" (OpenPGP: {})", parts.join(", "))
}

fn humanize(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        0 => format!("{}ms", d.as_millis()),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn connector_label(d: &Destination) -> String {
    match d {
        Destination::Mllp { host, port, tls, .. } => match tls {
            Some(tls) => format!("mllp {host}:{port} over TLS{}", tls.describe()),
            None => format!("mllp {host}:{port}"),
        },
        Destination::File { dir, pgp, .. } => format!("file {}{}", dir.display(), sealed(pgp)),
        Destination::Sftp { server, dir, pgp, .. } => format!("sftp {server}:{dir}{}", sealed(pgp)),
        Destination::Http { url: Some(url), method, .. } => {
            format!("http {} {}", method.to_ascii_uppercase(), strip_query(url))
        }
        Destination::Http { api, path, method, .. } => format!(
            "http {} api {}{}",
            method.to_ascii_uppercase(),
            api.as_deref().unwrap_or("?"),
            path.as_deref().map(|p| format!(" {p}")).unwrap_or_default()
        ),
        Destination::Interface(target) => format!("interface {target}"),
        Destination::Ductus(link) => {
            let standby: String = link.receivers().iter().skip(1).map(|(h, p)| format!(", standby {h}:{p}")).collect();
            format!(
                "Ductus link {}:{}{standby} interface {}{}",
                link.host,
                link.port,
                link.interface,
                link.tls.describe()
            )
        }
    }
}

/// URLs may carry credentials in the query or user info: never show them.
fn strip_query(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            u.set_query(None);
            let _ = u.set_password(None);
            u.to_string()
        }
        Err(_) => url.split('?').next().unwrap_or(url).to_string(),
    }
}

/// `isolates`: one reading of the registry (`Isolates::read`) for every interface asked about.
fn interface_status(
    engine: &Engine,
    i: &Running,
    snapshot: &Snapshot,
    isolates: &[stats::IsolateHeap],
) -> InterfaceStatus {
    let c = &i.config;
    let owner = given(&c.about.owner);
    let stopped = i.health.stopped();
    let health = {
        let (state, summary) = engine.interface_state(i, Utc::now());
        InterfaceHealth { state: state.label(), summary, last_received_at: i.stats.last_received.get() }
    };
    let destinations: Vec<DestinationStatus> = c
        .destinations()
        .zip(&i.destinations)
        .enumerate()
        .map(|(n, ((name, d), running))| {
            let (id, stats) = (&running.id, &running.stats);
            let queue = snapshot.queue(*id);
            DestinationStatus {
                name: name.into(),
                connector: connector_label(&d.connector),
                fallback: d.fallback.as_ref().map(|f| FallbackInfo {
                    connector: connector_label(&f.destination.connector),
                    after_seconds: f.after.as_secs(),
                    sent: stats::get(&stats.to_fallback),
                }),
                link: stats.link_said().and_then(|s| {
                    Some(LinkInfo {
                        receiver: s.receiver?,
                        connected: s.connected,
                        standby: s.standby,
                        standby_since: s.standby_since,
                        switches: s.switches,
                    })
                }),
                owner: given(&d.owner)
                    .filter(|o| owner.is_none_or(|i| !ductus_core::owners::same(o, i)))
                    .map(Into::into),
                pending: queue.pending,
                quarantined: queue.quarantined,
                paused: engine.paused(*id).map(Into::into),
                paused_keys: engine.key_pauses(*id).len(),
                health: destination_health(engine, i, n, snapshot),
                since_start: destination_counts(stats),
            }
        })
        .collect();
    let worst = if stopped.is_some() {
        "stopped"
    } else {
        // The interface's own state wins a tie, as the web UI lists its problems.
        std::iter::once(health.state)
            .chain(destinations.iter().map(|d| d.health.state))
            .fold("ok", |w, s| if rank(s) > rank(w) { s } else { w })
    };
    InterfaceStatus {
        name: c.name.clone(),
        state: if stopped.is_some() { "stopped" } else { "running" },
        stopped_reason: stopped.map(str::to_string),
        accepting: i.gate.is_open(),
        link_paused: engine.link_paused(&c.name).map(Into::into),
        console: engine.consoles.momentary(&c.name).map(Into::into),
        source: source_label(&c.source),
        source_kind: c.source.kind(),
        isolation: match c.isolation {
            Isolation::Shared => "shared",
            Isolation::Dedicated => "dedicated",
            Isolation::Process => "process",
        },
        workers: c.slots(),
        retention_days: engine.retention.get(&c.name).map(|m| m.configured),
        description: given(&c.about.description).map(Into::into),
        owner: owner.map(Into::into),
        health,
        worst,
        memory: memory(isolates, &c.name),
        since_start: interface_counts(&i.stats, c.responds()),
        destinations,
    }
}

/// A health state's place from best (0) to worst, as the web UI ranks them (`lib/health.ts`).
fn rank(state: &str) -> u8 {
    match state {
        "ok" => 0,
        "paused" => 1,
        "error" => 3,
        "missed" => 4,
        "stalled" => 5,
        "stopped" => 6,
        // keyless, behind, silent, and any state added later: a warning.
        _ => 2,
    }
}

/// Needing attention: a warning or worse (a pause was someone's choice).
fn needs_attention(i: &InterfaceStatus) -> bool {
    rank(i.worst) >= 2
}

/// Which interfaces, in what order, how many.
#[derive(Deserialize, utoipa::IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct InterfacesQuery {
    /// Only those with every word of this (ignoring case) in their name, description, owner,
    /// source or a destination's connector: `adt 6661`.
    q: Option<String>,
    /// Only those the caller owns, or owns a destination of (`GET /owners`' `you`; a token owns
    /// none).
    mine: Option<bool>,
    /// Only those needing attention: their worst state is `keyless`, `behind`, `silent` or worse.
    attention: Option<bool>,
    /// Only those with quarantined messages.
    quarantined: Option<bool>,
    /// With `value`: only those whose documentation field of this key (`docs-schema.yaml`, one that
    /// applies to interfaces) has `value`.
    field: Option<String>,
    /// The value `field` must have, exactly; `__no_value__` for none.
    value: Option<String>,
    /// `worst` (the default: worst state first, then by name) or `name`. Paging a list sorted
    /// worst first can show an interface twice or skip it once if its health changes meanwhile;
    /// `name` can't.
    sort: Option<String>,
    /// The previous page's `next_before`.
    #[param(value_type = Option<String>)]
    before: Option<super::page::Before>,
    /// Page size, at most 1,000 (default 100); 0 for only `matched` and `totals`.
    limit: Option<usize>,
}

/// One page of interfaces.
#[derive(Serialize, ToSchema)]
pub struct InterfacePage {
    /// In the order asked for (`sort`).
    interfaces: Vec<InterfaceStatus>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match the filters, on every page.
    matched: usize,
    /// Over all of this engine's interfaces, whatever the filters.
    totals: InterfaceTotals,
}

/// Counts over every interface (what the overview's tiles show).
#[derive(Serialize, ToSchema)]
pub struct InterfaceTotals {
    interfaces: usize,
    stopped: usize,
    /// Needing attention (as `attention=true` lists them).
    attention: usize,
    /// Messages waiting for a destination.
    waiting: i64,
    /// Seconds the oldest of them has waited (0 when none waits).
    oldest_waiting_seconds: u64,
    quarantined: i64,
    /// How many the caller owns (as `mine=true` lists them); none for a token.
    mine: Option<usize>,
}

/// The engine's interfaces with their state and each destination's queue, a page at a time:
/// worst first (or by name), searched and filtered here, with counts over all of them.
#[utoipa::path(
    get, path = "/interfaces", operation_id = "list_interfaces", tag = "engine", params(InterfacesQuery),
    responses((status = 200, body = InterfacePage), (status = 400, body = super::ErrorBody))
)]
async fn interfaces(
    engine: Eng,
    caller: Caller,
    axum::extract::Query(q): axum::extract::Query<InterfacesQuery>,
) -> ApiResult<InterfacePage> {
    let by_name = match q.sort.as_deref().unwrap_or("worst") {
        "worst" => false,
        "name" => true,
        other => return Err(ApiError::bad_request(format!("`sort` is `worst` or `name` (got `{other}`)"))),
    };
    let blank = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let docs = match (blank(q.field), blank(q.value)) {
        (None, None) => None,
        (Some(field), Some(value)) => {
            let applies = engine
                .docs
                .fields
                .iter()
                .any(|d| d.key == field && d.field.applies_to.contains(&ductus_core::docs::Level::Interface));
            if !applies {
                return Err(ApiError::bad_request(format!(
                    "no documentation field `{field}` applies to interfaces (docs-schema.yaml)"
                )));
            }
            Some((field, value))
        }
        _ => return Err(ApiError::bad_request("`field` and `value` go together")),
    };
    let mine = super::reports::owned_by_caller(&engine, &caller).await?;
    let snapshot = engine.snapshot().await?;
    let isolates = engine.isolates.read();
    let running = engine.interfaces();
    let all: Vec<(InterfaceStatus, &ductus_core::InterfaceConfig)> =
        running.iter().map(|i| (interface_status(&engine, i, &snapshot, &isolates), &*i.config)).collect();

    let destinations = || all.iter().flat_map(|(i, _)| &i.destinations);
    let totals = InterfaceTotals {
        interfaces: all.len(),
        stopped: all.iter().filter(|(i, _)| i.state == "stopped").count(),
        attention: all.iter().filter(|(i, _)| needs_attention(i)).count(),
        waiting: destinations().map(|d| d.pending).sum(),
        oldest_waiting_seconds: destinations().filter_map(|d| d.health.oldest_waiting_seconds).max().unwrap_or(0),
        quarantined: destinations().map(|d| d.quarantined).sum(),
        mine: mine.as_ref().map(|m| all.iter().filter(|(i, _)| m.contains(&i.name)).count()),
    };

    let words = q.q.unwrap_or_default();
    let mut matched: Vec<InterfaceStatus> = all
        .into_iter()
        .filter(|(i, _)| !q.mine.unwrap_or(false) || mine.as_ref().is_some_and(|m| m.contains(&i.name)))
        .filter(|(i, _)| !q.attention.unwrap_or(false) || needs_attention(i))
        .filter(|(i, _)| !q.quarantined.unwrap_or(false) || i.destinations.iter().any(|d| d.quarantined > 0))
        .filter(|(_, c)| docs.as_ref().is_none_or(|(f, v)| ductus_core::docs::says(&c.custom, f, v)))
        .filter(|(i, _)| {
            let mut fields = vec![i.name.as_str(), &i.source];
            fields.extend(i.description.as_deref());
            fields.extend(i.owner.as_deref());
            fields.extend(i.destinations.iter().map(|d| d.connector.as_str()));
            super::page::matches(&words, &fields)
        })
        .map(|(i, _)| i)
        .collect();
    let key = move |i: &InterfaceStatus| {
        if by_name { i.name.clone() } else { format!("{}.{}", 6 - rank(i.worst), i.name) }
    };
    matched.sort_by_cached_key(&key);
    let count = matched.len();
    let (interfaces, next_before) = super::page::of(matched, key, q.before.as_ref(), super::page::limit(q.limit));
    Ok(Json(InterfacePage { interfaces, next_before, matched: count, totals }))
}

/// The OpenAPI 3.1 document of an interface with an HTTP source, as it runs here (`ductus api
/// doc` for one): its path, method and parameters, its body's media type and `schema:`, how
/// callers authenticate, and the answers the engine gives. For the partners who call it.
#[utoipa::path(
    get, path = "/interfaces/{name}/openapi", operation_id = "interface_openapi", tag = "engine",
    params(("name" = String, Path, description = "Interface name")),
    responses(
        (status = 200, body = Object, description = "An OpenAPI 3.1 document"),
        (status = 404, body = super::ErrorBody),
        (status = 409, body = super::ErrorBody, description = "The interface has no HTTP source")
    )
)]
async fn interface_openapi(engine: Eng, _caller: Caller, Path(name): Path<String>) -> ApiResult<serde_json::Value> {
    let i = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    if !matches!(i.config.source, Source::Http { .. }) {
        let why = format!("`{name}` has no HTTP source: there's no API to describe");
        return Err(ApiError::new(axum::http::StatusCode::CONFLICT, why));
    }
    let document = crate::api_doc::document(&name, &engine.environment, &[&i.config])
        .map_err(|e| ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    Ok(Json(document))
}

/// One interface: its state, queues and what it connects.
#[utoipa::path(
    get, path = "/interfaces/{name}", operation_id = "get_interface", tag = "engine",
    params(("name" = String, Path, description = "Interface name")),
    responses((status = 200, body = InterfaceDetail), (status = 404, body = super::ErrorBody))
)]
async fn interface(engine: Eng, _caller: Caller, Path(name): Path<String>) -> ApiResult<InterfaceDetail> {
    let i = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    let snapshot = engine.snapshot().await?;
    let about = &i.config.about;
    let system = |application: &Option<String>, vendor: &Option<String>| SystemInfo {
        application: given(application).map(Into::into),
        vendor: given(vendor).map(Into::into),
    };
    let mut isolates = engine.isolates.read();
    isolates.retain(|t| t.runs(&name));
    Ok(Json(InterfaceDetail {
        status: interface_status(&engine, &i, &snapshot, &isolates),
        from: system(&about.from.application, &about.from.vendor),
        from_hosts: about.from.hosts.clone(),
        to: system(&about.to.application, &about.to.vendor),
        timeout_ms: i.config.timeout.as_millis() as u64,
        format: i.config.format.name().to_string(),
        folder: i.config.dir.display().to_string(),
        source_tls: source_tls(&i.config.source),
        source_allow: i.config.source.allow().map(|a| SourceAllow::of(a, &i.config.source)),
        code: engine.deployment().and_then(|d| d.interfaces.get(&name).map(CodeInfo::of)),
        lanes: LanesInfo::of(&i.lanes, i.destinations.len()),
        isolates: isolates.into_iter().map(InterfaceIsolate::of).collect(),
    }))
}

/// Drain mode: accepting, draining or drained, and what's still pending.
#[utoipa::path(get, path = "/drain", operation_id = "get_drain", tag = "drain", responses((status = 200, body = DrainStatus)))]
async fn drain_status(engine: Eng, _caller: Caller) -> ApiResult<DrainStatus> {
    let snapshot = engine.snapshot().await?;
    Ok(Json(drain_report(&engine, &snapshot)))
}

#[derive(Deserialize, ToSchema, Default)]
pub struct DrainRequest {
    /// Exit the engine once drained (for an upgrade or a server move).
    #[serde(default)]
    stop: bool,
}

/// Start draining: stop taking new messages (MLLP listeners close, queued HTTP answers 503,
/// file pickup and schedules pause) and keep delivering what's stored. Operator.
#[utoipa::path(
    post, path = "/drain", operation_id = "start_drain", tag = "drain", request_body(content = DrainRequest, content_type = "application/json"),
    responses((status = 200, body = DrainStatus), (status = 403, body = super::ErrorBody))
)]
async fn drain(engine: Eng, caller: Caller, body: Option<Json<DrainRequest>>) -> ApiResult<DrainStatus> {
    caller.require(Role::Operator)?;
    let request = body.map(|Json(b)| b).unwrap_or_default();
    super::record_first(&engine, caller.audit("engine.drain").detail(serde_json::json!({ "stop": request.stop })))
        .await?;
    tracing::warn!(token = caller.name(), stop = request.stop, "drain requested through the API");
    engine.drain(request.stop);
    let snapshot = engine.snapshot().await?;
    Ok(Json(drain_report(&engine, &snapshot)))
}

/// Stop draining: take messages again. Operator.
#[utoipa::path(
    delete, path = "/drain", operation_id = "end_drain", tag = "drain",
    responses((status = 200, body = DrainStatus), (status = 403, body = super::ErrorBody))
)]
async fn resume(engine: Eng, caller: Caller) -> ApiResult<DrainStatus> {
    caller.require(Role::Operator)?;
    super::record_first(&engine, caller.audit("engine.resume")).await?;
    tracing::info!(token = caller.name(), "resume requested through the API");
    engine.resume();
    let snapshot = engine.snapshot().await?;
    Ok(Json(drain_report(&engine, &snapshot)))
}

/// Forget every answer the shared lookup cache keeps, so each is asked for again: after someone
/// corrected a row that can't wait for its time. This engine's only: each engine of a cluster has
/// its own. Answers what it held. Operator.
#[utoipa::path(
    post, path = "/lookups/clear", operation_id = "clear_lookups", tag = "status",
    responses((status = 200, body = LookupsHeld), (status = 403, body = super::ErrorBody))
)]
async fn clear_lookups(engine: Eng, caller: Caller) -> ApiResult<LookupsHeld> {
    caller.require(Role::Operator)?;
    let held = engine.lookups.held();
    super::record_first(&engine, caller.audit("lookups.clear").detail(serde_json::json!({ "answers": held.answers })))
        .await?;
    let held = engine.lookups.clear();
    tracing::info!(token = caller.name(), answers = held.answers, "the lookup cache was emptied through the API");
    Ok(Json(LookupsHeld::of(held, engine.lookups.limit())))
}

#[derive(Deserialize, ToSchema, Default)]
pub struct PauseRequest {
    /// Why (optional: pause first, explain after; pausing again with a reason adds it).
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PauseStatus {
    interface: String,
    destination: String,
    /// The pause (on `DELETE`: the pause that was ended; none if it wasn't paused).
    paused: Option<PauseInfo>,
    /// Messages waiting for it.
    pending: i64,
}

/// Pause a destination at once: nothing is sent or retried until it's resumed (a send under way
/// finishes). Messages keep queueing. No reason needed; send one now or later (pausing again
/// with a reason adds it). Survives restarts. Operator.
#[utoipa::path(
    post, path = "/interfaces/{name}/destinations/{destination}/pause", operation_id = "pause_destination", tag = "engine",
    params(("name" = String, Path, description = "Interface name"), ("destination" = String, Path, description = "Destination name (its name under `destinations:`)")),
    request_body(content = PauseRequest, content_type = "application/json"),
    responses((status = 200, body = PauseStatus), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn pause(
    engine: Eng,
    caller: Caller,
    Path((name, destination)): Path<(String, String)>,
    body: Option<Json<PauseRequest>>,
) -> ApiResult<PauseStatus> {
    caller.require(Role::Operator)?;
    let (_, id) = engine.destination(&name, &destination).map_err(ApiError::not_found)?;
    let reason = body.and_then(|Json(b)| b.reason).filter(|r| !r.trim().is_empty());
    let subject = format!("{name}/{destination}");
    super::record_first(
        &engine,
        caller
            .audit("destination.pause")
            .subject(&subject)
            .interface(&name)
            .detail(serde_json::json!({ "reason": reason })),
    )
    .await?;
    let paused = engine.pause(id, caller.name(), reason.as_deref()).await?;
    tracing::warn!(interface = %name, %destination, by = caller.name(), reason = reason.as_deref().unwrap_or("none yet"), "destination paused");
    let pending = engine.snapshot().await?.queue(id).pending;
    Ok(Json(PauseStatus { interface: name, destination, paused: Some(paused.into()), pending }))
}

/// Resume a paused destination: it sends its backlog in order. Operator.
#[utoipa::path(
    delete, path = "/interfaces/{name}/destinations/{destination}/pause", operation_id = "resume_destination", tag = "engine",
    params(("name" = String, Path, description = "Interface name"), ("destination" = String, Path, description = "Destination name")),
    responses((status = 200, body = PauseStatus), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn unpause(
    engine: Eng,
    caller: Caller,
    Path((name, destination)): Path<(String, String)>,
) -> ApiResult<PauseStatus> {
    caller.require(Role::Operator)?;
    let (_, id) = engine.destination(&name, &destination).map_err(ApiError::not_found)?;
    // Counted before the pause ends: a receiver that is up takes the backlog at once, and counting
    // afterwards could report "0 waiting" for a backlog of thousands.
    let pending = engine.snapshot().await?.queue(id).pending;
    let subject = format!("{name}/{destination}");
    super::record_first(&engine, caller.audit("destination.resume").subject(&subject).interface(&name)).await?;
    let ended = engine.unpause(id).await?;
    if ended.is_some() {
        tracing::warn!(interface = %name, %destination, by = caller.name(), "destination resumed");
    }
    Ok(Json(PauseStatus { interface: name, destination, paused: ended.map(Into::into), pending }))
}

#[derive(Deserialize, ToSchema)]
pub struct KeyPauseRequest {
    /// The ordering key's value, as the engine stored it on each message (`ordering.key`'s value:
    /// a patient's MRN, an order number). An interface without `ordering.key` has no key to pause.
    key: String,
    /// Why (optional). Pausing the key again with a reason replaces it.
    #[serde(default)]
    reason: Option<String>,
    /// When the pause ends by itself (RFC 3339, e.g. `2026-12-03T02:30:00Z`; within 30 s of it).
    /// None: until someone resumes it. Pausing again changes it.
    #[serde(default)]
    until: Option<DateTime<Utc>>,
    /// Quarantine the key's messages for a person to look at, instead of holding them (default
    /// false: held, and sent in order when the key is resumed).
    #[serde(default)]
    quarantine: bool,
}

/// One key paused for a destination.
#[derive(Serialize, ToSchema)]
pub struct KeyPauseInfo {
    key: String,
    /// Its messages are quarantined instead of held.
    quarantine: bool,
    reason: Option<String>,
    /// Who paused it.
    by: String,
    at: DateTime<Utc>,
    /// When it ends by itself; none: when someone resumes it.
    until: Option<DateTime<Utc>>,
}

impl From<ductus_store::KeyPause> for KeyPauseInfo {
    fn from(p: ductus_store::KeyPause) -> Self {
        Self {
            key: p.key,
            quarantine: p.quarantine,
            reason: p.reason,
            by: p.paused_by,
            at: p.paused_at,
            until: p.until,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct KeyPauseStatus {
    interface: String,
    destination: String,
    /// The pause (on `DELETE`: the pause that was ended; none if the key wasn't paused).
    paused: Option<KeyPauseInfo>,
    /// On `DELETE`: how many held messages went back to be sent.
    resumed: u64,
}

/// Which key to resume.
#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct KeyQuery {
    /// The ordering key's value.
    key: String,
}

/// Pause one ordering key for a destination: its messages are held (or quarantined, with
/// `quarantine`) while every other key's go on. Held messages wait in order and are sent first
/// when the key is resumed. Survives restarts. Operator, with the `payloads` permission (a key is
/// usually a patient identifier).
#[utoipa::path(
    post, path = "/interfaces/{name}/destinations/{destination}/keys/pause", operation_id = "pause_key", tag = "engine",
    params(("name" = String, Path, description = "Interface name"), ("destination" = String, Path, description = "Destination name (its name under `destinations:`)")),
    request_body(content = KeyPauseRequest, content_type = "application/json"),
    responses((status = 200, body = KeyPauseStatus), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn pause_key(
    engine: Eng,
    caller: Caller,
    Path((name, destination)): Path<(String, String)>,
    Json(body): Json<KeyPauseRequest>,
) -> ApiResult<KeyPauseStatus> {
    caller.require(Role::Operator)?;
    caller.require_permission("payloads")?;
    let (running, id) = engine.destination(&name, &destination).map_err(ApiError::not_found)?;
    if running.config.ordering.key.is_none() {
        return Err(ApiError::bad_request(format!(
            "`{name}` has no `ordering.key`, so its messages have no key to pause; pause the whole destination instead (ductus pause {name} {destination})"
        )));
    }
    if body.key.is_empty() {
        return Err(ApiError::bad_request("say which key: `key` is empty"));
    }
    if body.until.is_some_and(|u| u <= Utc::now()) {
        return Err(ApiError::bad_request("`until` has passed already"));
    }
    let reason = body.reason.filter(|r| !r.trim().is_empty());
    let subject = format!("{name}/{destination}");
    super::record_first(
        &engine,
        caller.audit("destination.pause_key").subject(&subject).interface(&name).detail(serde_json::json!({
            "key": body.key, "reason": reason, "until": body.until, "quarantine": body.quarantine
        })),
    )
    .await?;
    let paused = engine.pause_key(id, &body.key, body.quarantine, reason.as_deref(), caller.name(), body.until).await?;
    // Not the key: it's usually an MRN (the audit log has it).
    tracing::warn!(interface = %name, %destination, by = caller.name(), quarantine = body.quarantine, "a key paused");
    Ok(Json(KeyPauseStatus { interface: name, destination, paused: Some(paused.into()), resumed: 0 }))
}

/// Resume a paused key: the messages it held are sent first, in order, then the key's new ones.
/// Operator, with the `payloads` permission.
#[utoipa::path(
    delete, path = "/interfaces/{name}/destinations/{destination}/keys/pause", operation_id = "resume_key", tag = "engine",
    params(("name" = String, Path, description = "Interface name"), ("destination" = String, Path, description = "Destination name"), KeyQuery),
    responses((status = 200, body = KeyPauseStatus), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn resume_key(
    engine: Eng,
    caller: Caller,
    Path((name, destination)): Path<(String, String)>,
    axum::extract::Query(q): axum::extract::Query<KeyQuery>,
) -> ApiResult<KeyPauseStatus> {
    caller.require(Role::Operator)?;
    caller.require_permission("payloads")?;
    let (_, id) = engine.destination(&name, &destination).map_err(ApiError::not_found)?;
    let subject = format!("{name}/{destination}");
    super::record_first(
        &engine,
        caller
            .audit("destination.resume_key")
            .subject(&subject)
            .interface(&name)
            .detail(serde_json::json!({ "key": q.key })),
    )
    .await?;
    let resumed = engine.resume_key(id, &q.key).await?;
    if resumed.pause.is_some() || resumed.deliveries > 0 {
        tracing::warn!(interface = %name, %destination, by = caller.name(), held = resumed.deliveries, "a key resumed");
    }
    Ok(Json(KeyPauseStatus {
        interface: name,
        destination,
        paused: resumed.pause.map(Into::into),
        resumed: resumed.deliveries,
    }))
}

/// One paused key and what it holds.
#[derive(Serialize, ToSchema)]
pub struct HeldKey {
    /// The key; absent for callers without the `payloads` permission (`keys_hidden`).
    key: Option<String>,
    /// Its messages are quarantined instead of held.
    quarantine: bool,
    /// Why: `hidden (needs the payloads permission)` for callers without it, since a reason
    /// often names the patient.
    reason: Option<String>,
    /// Who paused it.
    by: String,
    at: DateTime<Utc>,
    /// When it ends by itself; none: when someone resumes it.
    until: Option<DateTime<Utc>>,
    /// Messages it holds now.
    held: i64,
}

#[derive(Serialize, ToSchema)]
pub struct KeyPauses {
    interface: String,
    destination: String,
    /// By key.
    keys: Vec<HeldKey>,
    /// The caller may not read payloads, so each `key` is left out (keys are usually patient
    /// identifiers) and each `reason` hidden.
    keys_hidden: bool,
}

/// A destination's paused keys, with how many messages each holds. The keys and reasons are for
/// callers with the `payloads` permission.
#[utoipa::path(
    get, path = "/interfaces/{name}/destinations/{destination}/keys", operation_id = "get_key_pauses", tag = "engine",
    params(("name" = String, Path, description = "Interface name"), ("destination" = String, Path, description = "Destination name")),
    responses((status = 200, body = KeyPauses), (status = 404, body = super::ErrorBody))
)]
async fn key_pauses(
    engine: Eng,
    caller: Caller,
    Path((name, destination)): Path<(String, String)>,
) -> ApiResult<KeyPauses> {
    let (_, id) = engine.destination(&name, &destination).map_err(ApiError::not_found)?;
    let pauses = engine.key_pauses(id);
    let counts: std::collections::HashMap<String, i64> = if pauses.is_empty() {
        Default::default()
    } else {
        engine.store.paused_counts(&[id]).await?.into_iter().map(|(_, k, n)| (k, n)).collect()
    };
    let keys = pauses
        .into_iter()
        .map(|p| HeldKey {
            held: counts.get(&p.key).copied().unwrap_or(0),
            key: caller.key(Some(p.key)),
            quarantine: p.quarantine,
            reason: caller.error(p.reason),
            by: p.paused_by,
            at: p.paused_at,
            until: p.until,
        })
        .collect();
    Ok(Json(KeyPauses { interface: name, destination, keys, keys_hidden: caller.keys_hidden() }))
}

#[derive(Deserialize, ToSchema, Default)]
pub struct LinkPauseRequest {
    /// Why: the sending engines show it on their destination's page ("paused by `site-b` until
    /// 02:30: planned maintenance"). Optional; pausing again with a reason adds it.
    #[serde(default)]
    reason: Option<String>,
    /// When the pause ends by itself (RFC 3339, e.g. `2026-12-03T02:30:00Z`); the senders' stall
    /// alerts wait until then plus a minute. None: until someone resumes it. Pausing again
    /// with one changes it.
    #[serde(default)]
    until: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
pub struct LinkPauseStatus {
    interface: String,
    /// The pause (on `DELETE`: the pause that was ended; none if it wasn't paused).
    paused: Option<LinkPauseInfo>,
}

/// Pause a `source: link` interface's links: its sending engines hold their messages (each
/// says so on its destination's page, without alerting) until `until`, or until it's resumed.
/// Messages already on their way are stored. Its destinations, and every other interface, go
/// on. Survives restarts. Operator.
#[utoipa::path(
    post, path = "/interfaces/{name}/link/pause", tag = "engine", operation_id = "pause_link",
    params(("name" = String, Path, description = "Interface name (a `source: link` interface)")),
    request_body(content = LinkPauseRequest, content_type = "application/json"),
    responses((status = 200, body = LinkPauseStatus), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn pause_link(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    body: Option<Json<LinkPauseRequest>>,
) -> ApiResult<LinkPauseStatus> {
    caller.require(Role::Operator)?;
    if engine.interface(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    let request = body.map(|Json(b)| b).unwrap_or_default();
    let reason = request.reason.filter(|r| !r.trim().is_empty());
    let detail = serde_json::json!({ "reason": reason, "until": request.until });
    super::record_first(&engine, caller.audit("interface.link_pause").subject(&name).interface(&name).detail(detail))
        .await?;
    let paused = engine.pause_link(&name, caller.name(), reason.as_deref(), request.until).await?;
    let paused = paused.map_err(ApiError::bad_request)?;
    tracing::warn!(interface = %name, by = caller.name(), until = ?paused.until, reason = reason.as_deref().unwrap_or("none yet"), "links paused: sending engines hold their messages");
    Ok(Json(LinkPauseStatus { interface: name, paused: Some(paused.into()) }))
}

/// Resume a `source: link` interface's links: its sending engines send their backlog at once,
/// in order. Operator.
#[utoipa::path(
    delete, path = "/interfaces/{name}/link/pause", tag = "engine", operation_id = "resume_link",
    params(("name" = String, Path, description = "Interface name (a `source: link` interface)")),
    responses((status = 200, body = LinkPauseStatus), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn resume_link(engine: Eng, caller: Caller, Path(name): Path<String>) -> ApiResult<LinkPauseStatus> {
    caller.require(Role::Operator)?;
    if engine.interface(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    super::record_first(&engine, caller.audit("interface.link_resume").subject(&name).interface(&name)).await?;
    let ended = engine.unpause_link(&name).await?.map_err(ApiError::bad_request)?;
    if ended.is_some() {
        tracing::warn!(interface = %name, by = caller.name(), "links resumed: sending engines send again");
    }
    Ok(Json(LinkPauseStatus { interface: name, paused: ended.map(Into::into) }))
}

/// How long an interface's own `console` level lasts when nobody says, and at most.
const CONSOLE_MINUTES: u32 = 15;
const CONSOLE_MAX_MINUTES: u32 = 24 * 60;

#[derive(Deserialize, ToSchema)]
pub struct ConsoleRequest {
    /// `debug`, `info`, `warn` or `off`, as an environment's `console:`.
    level: String,
    /// How long, in minutes: 1 to 1440 (a day), 15 when left out.
    #[serde(default)]
    minutes: Option<u32>,
    /// Why (kept in the audit log).
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ConsoleStatus {
    interface: String,
    /// The environment's `console:`, which applies without a level of its own.
    environment: &'static str,
    /// Its own level (on `DELETE`: the one that was ended; none if it had none).
    console: Option<ConsoleInfo>,
}

/// Give one interface a `console` level of its own for a while: which of its code's `console` lines
/// reach the engine's log, whatever the environment's `console:` says. It ends by itself, and with
/// the engine's process (a restart, a handover). At `debug` its errors are logged in full too, so
/// the log can hold patient data: needs the `payloads` permission. Asking again replaces it.
/// Operator.
#[utoipa::path(
    post, path = "/interfaces/{name}/console", tag = "engine", operation_id = "set_console",
    params(("name" = String, Path, description = "Interface name")),
    request_body(content = ConsoleRequest, content_type = "application/json"),
    responses((status = 200, body = ConsoleStatus), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn console(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    Json(request): Json<ConsoleRequest>,
) -> ApiResult<ConsoleStatus> {
    use ductus_core::ConsoleLevel::{Debug, Info, Off, Warn};
    caller.require(Role::Operator)?;
    caller.require_permission("payloads")?;
    if engine.interface(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    let Some(level) = [Debug, Info, Warn, Off].into_iter().find(|l| l.as_str() == request.level) else {
        return Err(ApiError::bad_request(format!(
            "`{}` isn't a console level: debug, info, warn or off",
            request.level
        )));
    };
    let minutes = request.minutes.unwrap_or(CONSOLE_MINUTES);
    if !(1..=CONSOLE_MAX_MINUTES).contains(&minutes) {
        return Err(ApiError::bad_request(format!(
            "a console level lasts 1 minute to a day (got {minutes} minutes); to keep one, set `console:` in the environment file"
        )));
    }
    let lasting = std::time::Duration::from_secs(u64::from(minutes) * 60);
    let reason = request.reason.filter(|r| !r.trim().is_empty());
    let own = ductus_core::console::Momentary::new(level, lasting, caller.name(), reason);
    let detail = serde_json::json!({ "level": level.as_str(), "until": own.until, "reason": own.reason });
    super::record_first(&engine, caller.audit("interface.console").subject(&name).interface(&name).detail(detail))
        .await?;
    tracing::warn!(interface = %name, level = level.as_str(), until = %own.until, by = caller.name(), reason = own.reason.as_deref().unwrap_or("none given"), "console level changed for a while");
    engine.consoles.set(&name, own.clone());
    let environment = engine.consoles.environment().as_str();
    Ok(Json(ConsoleStatus { interface: name, environment, console: Some(own.into()) }))
}

/// End an interface's own `console` level now: the environment's applies again. Operator.
#[utoipa::path(
    delete, path = "/interfaces/{name}/console", tag = "engine", operation_id = "end_console",
    params(("name" = String, Path, description = "Interface name")),
    responses((status = 200, body = ConsoleStatus), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn end_console(engine: Eng, caller: Caller, Path(name): Path<String>) -> ApiResult<ConsoleStatus> {
    caller.require(Role::Operator)?;
    if engine.interface(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    let environment = engine.consoles.environment().as_str();
    if engine.consoles.momentary(&name).is_none() {
        return Ok(Json(ConsoleStatus { interface: name, environment, console: None }));
    }
    super::record_first(&engine, caller.audit("interface.console_end").subject(&name).interface(&name)).await?;
    let ended = engine.consoles.end(&name);
    tracing::warn!(interface = %name, by = caller.name(), environment, "its own console level ended");
    Ok(Json(ConsoleStatus { interface: name, environment, console: ended.map(Into::into) }))
}

#[derive(Serialize, ToSchema)]
pub struct LiveUpdate {
    at: DateTime<Utc>,
    drain: DrainStatus,
    /// `true` for the first update of a stream: `interfaces` holds every interface. `false` after
    /// it: `interfaces` holds only those that are new or changed since the previous update, and
    /// `removed` those that are gone (a deploy took them away). At a thousand interfaces a whole
    /// update is ~250 KB; a stream that resent it at every change sent each open page megabytes a
    /// minute while messages flowed (0.8.7.4).
    complete: bool,
    interfaces: Vec<LiveInterface>,
    /// Interfaces in the previous update that the engine no longer runs (empty when `complete`).
    removed: Vec<String>,
}

#[derive(Serialize, ToSchema, Clone, PartialEq)]
pub struct LiveInterface {
    name: String,
    state: &'static str,
    accepting: bool,
    /// What it receives, as in `GET /interfaces`.
    health: LiveHealth,
    destinations: Vec<LiveDestination>,
}

#[derive(Serialize, ToSchema, Clone, PartialEq)]
pub struct LiveDestination {
    name: String,
    pending: i64,
    quarantined: i64,
    paused: bool,
    /// As in `GET /interfaces` (an update is sent when a state changes, not as a summary's
    /// minutes tick on).
    health: LiveHealth,
}

#[derive(Serialize, ToSchema, Clone, PartialEq)]
pub struct LiveHealth {
    state: &'static str,
    summary: String,
}

/// What one stream sent last, by interface: the next update carries only what differs from it.
type LiveSent = std::collections::HashMap<String, LiveInterface>;

/// The next update of a stream: everything when nothing was sent yet, then only the changes.
fn live_update(engine: &Engine, snapshot: &Snapshot, sent: &mut Option<LiveSent>) -> LiveUpdate {
    let now = snapshot_interfaces(engine, snapshot);
    let drain = drain_report(engine, snapshot);
    let Some(previous) = sent.as_mut() else {
        *sent = Some(now.iter().map(|i| (i.name.clone(), i.clone())).collect());
        return LiveUpdate { at: snapshot.at, drain, complete: true, interfaces: now, removed: Vec::new() };
    };
    let names: std::collections::HashSet<&str> = now.iter().map(|i| i.name.as_str()).collect();
    let mut removed: Vec<String> = previous.keys().filter(|n| !names.contains(n.as_str())).cloned().collect();
    removed.sort();
    for name in &removed {
        previous.remove(name);
    }
    let changed: Vec<LiveInterface> = now.into_iter().filter(|i| previous.get(&i.name) != Some(i)).collect();
    for i in &changed {
        previous.insert(i.name.clone(), i.clone());
    }
    LiveUpdate { at: snapshot.at, drain, complete: false, interfaces: changed, removed }
}

/// Every interface's queues and health, as an update carries them.
fn snapshot_interfaces(engine: &Engine, snapshot: &Snapshot) -> Vec<LiveInterface> {
    let now = Utc::now();
    engine
        .interfaces()
        .iter()
        .map(|i| LiveInterface {
            name: i.config.name.clone(),
            state: if i.health.stopped().is_some() { "stopped" } else { "running" },
            accepting: i.gate.is_open(),
            health: {
                let (state, summary) = engine.interface_state(i, now);
                LiveHealth { state: state.label(), summary }
            },
            destinations: i
                .destinations
                .iter()
                .enumerate()
                .map(|(n, running)| {
                    let (name, id) = (&running.name, &running.id);
                    let q = snapshot.queue(*id);
                    let d = engine.diagnose(i, n, snapshot, now);
                    LiveDestination {
                        name: name.clone(),
                        pending: q.pending,
                        quarantined: q.quarantined,
                        paused: engine.paused(*id).is_some(),
                        health: LiveHealth { state: d.state.label(), summary: d.summary },
                    }
                })
                .collect(),
        })
        .collect()
}

/// Live updates (Server-Sent Events): an `update` event with every interface's queues, health and
/// the drain state, sent at once (`complete`), then whenever a count or a health state changes or
/// a delivery finishes (checked every 2 s) with only the interfaces that changed since the
/// previous update. A client that reconnects gets everything again in its first update. The
/// stream ends when the engine stops (a browser reconnects, to the engine that took over).
#[utoipa::path(
    get, path = "/events", operation_id = "stream_events", tag = "engine",
    responses((status = 200, description = "`text/event-stream` of `update` events", body = LiveUpdate, content_type = "text/event-stream"))
)]
async fn events(engine: Eng, _caller: Caller) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    use futures_util::StreamExt;
    let engine: Shared = engine.0;
    // Ends with the engine's shutdown, so the API's graceful stop isn't held by a stream that
    // would never end: the requests that are finite (a deploy's answer) get the time instead.
    let stopped = engine.shutdown.clone().cancelled_owned();
    let queues = engine.watch_queues();
    let drain = engine.watch_drain();
    let stream = futures_util::stream::unfold(
        (engine, queues, drain, None),
        |(engine, mut queues, mut drain, mut sent)| async move {
            let first = sent.is_none();
            if !first {
                tokio::select! {
                    changed = queues.changed() => changed.ok()?,
                    changed = drain.changed() => changed.ok()?,
                }
            }
            let mut snapshot = queues.borrow_and_update().clone();
            drain.borrow_and_update();
            if first {
                // The monitor may not have counted yet: start from fresh counts.
                if let Ok(fresh) = engine.snapshot().await {
                    snapshot = std::sync::Arc::new(fresh);
                }
            }
            let update = live_update(&engine, &snapshot, &mut sent);
            let event = Event::default().event("update").json_data(&update).unwrap_or_default();
            Some((Ok(event), (engine, queues, drain, sent)))
        },
    )
    .take_until(stopped);
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_once_started_and_holding_until_it_stops_or_drains() {
        let now = Utc::now();
        assert_eq!(ready_why(true, false, DrainState::Accepting, true), None);
        assert_eq!(ready_why(false, false, DrainState::Accepting, true), Some("starting"));
        assert_eq!(ready_why(true, false, DrainState::Accepting, false), Some("cut off from the database"));
        assert_eq!(ready_why(true, false, DrainState::Draining { since: now, stop: false }, true), Some("draining"));
        assert_eq!(ready_why(true, false, DrainState::Drained { since: now, stop: true }, true), Some("drained"));
        assert_eq!(ready_why(false, true, DrainState::Accepting, false), Some("stopping"), "stopping says so first");
    }
}
