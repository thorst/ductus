//! Retention: how long each interface keeps its messages, changes in progress, shorter values
//! waiting for a confirmation, expired partitions that had to stay, and the held area.

use super::{ApiError, ApiResult, Caller, Eng};
use crate::retention::Retention;
use axum::Json;
use axum::extract::{Path, Query};
use chrono::{DateTime, Utc};
use ductus_store::{RetentionState, Role};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(retention)).routes(routes!(confirm))
}

#[derive(Serialize, ToSchema)]
pub struct RetentionReport {
    /// A page of the interfaces, by name.
    interfaces: Vec<InterfaceRetention>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match the filters, on every page.
    matched: usize,
    /// Every interface that stores messages here.
    total: usize,
    /// Over all of them: shorter values (or archive windows) waiting for a confirmation, and
    /// changes in progress.
    needs_confirmation: usize,
    changing: usize,
    /// When expired partitions were last dropped (hourly).
    last_drop_at: Option<DateTime<Utc>>,
    /// Expired partitions kept at the last drop, and why.
    kept: Vec<KeptPartition>,
    /// The held area as of the last drop: messages past their retention that someone still
    /// needs (pending for a destination, or quarantined and kept until resolved).
    held: Held,
    /// Objects of purged cold segments (1.3.6) not deleted from their store yet: the cold tier's
    /// task deletes them within ten minutes, and tries a failed one again hourly.
    cold_deletes: ColdDeletes,
}

/// What waits to be deleted from the cold tier.
#[derive(Serialize, ToSchema)]
pub struct ColdDeletes {
    objects: i64,
    /// When the oldest was queued.
    oldest: Option<DateTime<Utc>>,
    /// Why the latest try failed: a store that can't be reached, or a store this engine's
    /// ductus.yaml doesn't name. Absent when none failed.
    last_error: Option<String>,
}

#[derive(Serialize, ToSchema, Default)]
pub struct Held {
    /// Messages in it, finished ones included (they go when their month drops).
    messages: i64,
    pending: i64,
    quarantined: i64,
    /// Disk it uses, indexes included.
    bytes: i64,
    /// By month: a month is dropped once nothing in it is unfinished.
    months: Vec<HeldMonth>,
    /// Interfaces with unfinished messages in it.
    interfaces: Vec<HeldInterface>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldMonth {
    /// The month, `2026-09`.
    month: String,
    partition: String,
    messages: i64,
    pending: i64,
    quarantined: i64,
    bytes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct HeldInterface {
    name: String,
    pending: i64,
    quarantined: i64,
}

impl From<ductus_store::HeldArea> for Held {
    fn from(area: ductus_store::HeldArea) -> Self {
        let sum = |f: fn(&ductus_store::HeldMonth) -> i64| area.months.iter().map(f).sum();
        Held {
            messages: sum(|m| m.messages),
            pending: sum(|m| m.pending),
            quarantined: sum(|m| m.quarantined),
            bytes: sum(|m| m.bytes),
            months: area
                .months
                .iter()
                .map(|m| {
                    // `messages_held_202609` (the store only lists names of that shape).
                    let (year, month) =
                        m.partition.rsplit('_').next().unwrap_or_default().split_at_checked(4).unwrap_or_default();
                    HeldMonth {
                        month: format!("{year}-{month}"),
                        partition: m.partition.clone(),
                        messages: m.messages,
                        pending: m.pending,
                        quarantined: m.quarantined,
                        bytes: m.bytes,
                    }
                })
                .collect(),
            interfaces: area
                .interfaces
                .into_iter()
                .map(|i| HeldInterface { name: i.interface, pending: i.pending, quarantined: i.quarantined })
                .collect(),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceRetention {
    name: String,
    /// What interface.yaml (or ductus.yaml) says, in days.
    configured: i16,
    /// The retention in force: its new messages are kept this many days.
    days: i16,
    /// A change in progress (its older messages are being moved, or deleted when past the new
    /// retention), if any.
    change: Option<Change>,
    /// A configured value not applied yet: a change is running, or it's shorter and needs a
    /// confirmation.
    waiting: Option<i16>,
    /// The waiting value deletes messages: confirm it (`POST /retention/{name}/confirm`).
    needs_confirmation: bool,
    /// How many messages the waiting value would delete now, when it needs a confirmation.
    would_delete: Option<i64>,
    /// Its archive (1.3.1), when it archives or did (`archive: true`).
    archive: Option<Archive>,
}

/// An interface's archive: its messages kept past their retention, compressed (1.3.1). Counted as
/// they're written, so reading this costs nothing.
#[derive(Serialize, ToSchema)]
pub struct Archive {
    /// `archive: true` now. Off: what it archived stays; its partitions no longer wait for it.
    enabled: bool,
    /// Every message received before this is archived, or waiting for a destination and
    /// archived once it's finished (`waiting`). Absent until its first pass.
    through: Option<DateTime<Utc>>,
    /// How far `through` is behind now, in seconds: about 5 minutes when it keeps up (a message
    /// is archived 5 minutes after it's received, and a quiet interface's segment waits up to an
    /// hour to fill). Hours mean it's catching up, or no engine runs its archive.
    behind_s: Option<i64>,
    /// Messages in the archive now (their index rows), what the payloads kept took as received,
    /// what they take in the archive (the compressed segments; the index rows add about 200 bytes
    /// each), and in how many segments. Counted as written and as purged.
    messages: i64,
    raw_bytes: i64,
    stored_bytes: i64,
    segments: i64,
    /// Of `segments`, in the cold tier (1.3.6), and what they take there (counted in
    /// `stored_bytes` too: what's in Postgres is the difference).
    cold_segments: i64,
    cold_bytes: i64,
    /// Its `archive.cold`, when this engine runs it with one, in a line: `after 90d to offsite`,
    /// or with a lock `after 90d to offsite, locked for 7y`.
    cold: Option<String>,
    /// Segments its store keeps locked now (WORM, 1.3.8): nothing deletes them before their dates.
    /// Absent when none is.
    locked: Option<Locked>,
    /// Passed while waiting for a destination: archived once they're finished.
    waiting: i64,
    /// Its windows as applied (1.3.3), in a line: `payloads 1y, index 7y; filtered: payloads 0`
    /// (`forever` for both: nothing is ever deleted).
    windows: String,
    /// Windows configured since that would delete sooner: they wait for a confirmation (`POST
    /// /retention/{name}/confirm`), and nothing is deleted from this archive meanwhile.
    windows_waiting: Option<String>,
    /// When what passed its windows was last deleted (daily). Absent before the first purge, and
    /// after the windows change (the next purge looks at all of it).
    purged_at: Option<DateTime<Utc>>,
}

/// An archive's locked segments.
#[derive(Serialize, ToSchema)]
pub struct Locked {
    segments: i64,
    /// When the first of them may be deleted (and is, if its windows passed).
    first_release: DateTime<Utc>,
    /// When the last may be.
    last_release: DateTime<Utc>,
}

impl From<ductus_store::cold::ArchiveLocks> for Locked {
    fn from(l: ductus_store::cold::ArchiveLocks) -> Self {
        Self { segments: l.segments, first_release: l.first_release, last_release: l.last_release }
    }
}

impl From<ductus_store::ArchiveProgress> for Archive {
    fn from(p: ductus_store::ArchiveProgress) -> Self {
        Archive {
            enabled: p.enabled,
            behind_s: p.through.map(|t| (Utc::now() - t).num_seconds().max(0)),
            through: p.through,
            messages: p.messages,
            raw_bytes: p.raw_bytes,
            stored_bytes: p.stored_bytes,
            segments: p.segments,
            cold_segments: p.cold_segments,
            cold_bytes: p.cold_bytes,
            cold: None,
            locked: None,
            waiting: p.skipped,
            windows: crate::retention::describe_windows(&p.windows()),
            windows_waiting: p.waiting().map(|w| crate::retention::describe_windows(&w)),
            purged_at: p.purged_at,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Change {
    from: i16,
    to: i16,
    started_at: DateTime<Utc>,
    /// Messages still to move or delete (an estimate).
    rows_left: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct KeptPartition {
    partition: String,
    /// Its retention tier, in days.
    tier: i16,
    pending: i64,
    quarantined: i64,
    /// Interfaces that now keep their messages longer, with messages still in it.
    kept_for: Vec<String>,
    /// Interfaces that archive, with messages in it not archived yet (1.3.1): it waits for them.
    archiving: Vec<String>,
}

async fn describe(
    retention: &Retention,
    state: RetentionState,
    archive: Option<ductus_store::ArchiveProgress>,
    locked: Option<ductus_store::cold::ArchiveLocks>,
) -> anyhow::Result<InterfaceRetention> {
    let would_delete = if state.needs_confirmation() { retention.would_delete(&state).await? } else { None };
    let configured = retention.get(&state.interface).map(|m| m.configured).unwrap_or(state.days);
    Ok(InterfaceRetention {
        configured,
        days: state.days,
        change: state.changing_from.map(|from| Change {
            from,
            to: state.days,
            started_at: state.changed_at,
            rows_left: state.rows_left,
        }),
        waiting: state.waiting,
        needs_confirmation: state.needs_confirmation(),
        would_delete,
        archive: archive.map(|a| Archive {
            cold: retention.mover.policy(&state.interface).map(|c| c.describe()),
            locked: locked.map(Locked::from),
            ..Archive::from(a)
        }),
        name: state.interface,
    })
}

/// Which interfaces `GET /retention` lists, besides `q` (which searches their names).
#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct RetentionParams {
    /// Only those with something going on: a change in progress, or a value waiting (for the
    /// running change, or for a confirmation).
    busy: Option<bool>,
}

/// Every interface's retention, by name, a page at a time; expired partitions that had to stay,
/// and the held area.
#[utoipa::path(
    get, path = "/retention", operation_id = "get_retention", tag = "retention", params(super::page::Search, RetentionParams),
    responses((status = 200, body = RetentionReport))
)]
async fn retention(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
    Query(filter): Query<RetentionParams>,
) -> ApiResult<RetentionReport> {
    let r = &engine.retention;
    let mut states = r.states().await?;
    let total = states.len();
    let mut archives: std::collections::HashMap<String, ductus_store::ArchiveProgress> =
        r.archive().await?.into_iter().map(|a| (a.interface.clone(), a)).collect();
    let needs_confirmation = states
        .iter()
        .filter(|s| s.needs_confirmation() || archives.get(&s.interface).is_some_and(|a| a.policy_waiting.is_some()))
        .count();
    let changing = states.iter().filter(|s| s.changing_from.is_some()).count();
    if filter.busy.unwrap_or(false) {
        states.retain(|s| {
            s.changing_from.is_some()
                || s.waiting.is_some()
                || archives.get(&s.interface).is_some_and(|a| a.policy_waiting.is_some())
        });
    }
    let key = |s: &RetentionState| s.interface.clone();
    states.sort_by_cached_key(key);
    // Described after paging: a value waiting for a confirmation counts what it would delete.
    let (page, next_before, matched) = search.page(states, key, |s| vec![s.interface.as_str()]);
    // Asked only where segments moved: an archive without a cold tier has none locked.
    let mut locks: std::collections::HashMap<String, ductus_store::cold::ArchiveLocks> =
        match archives.values().any(|a| a.cold_segments > 0) {
            true => engine.store.archive_locks().await?.into_iter().map(|l| (l.interface.clone(), l)).collect(),
            false => Default::default(),
        };
    let mut interfaces = Vec::new();
    for state in page {
        let archive = archives.remove(&state.interface);
        let locked = locks.remove(&state.interface);
        interfaces.push(describe(r, state, archive, locked).await?);
    }
    let last = r.last_drop();
    let deletes = engine.store.cold_deletes_waiting().await?;
    Ok(Json(RetentionReport {
        cold_deletes: ColdDeletes { objects: deletes.objects, oldest: deletes.oldest, last_error: deletes.last_error },
        interfaces,
        next_before,
        matched,
        total,
        needs_confirmation,
        changing,
        last_drop_at: last.as_ref().map(|l| l.at),
        kept: last
            .as_ref()
            .map(|l| l.kept.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|k| KeptPartition {
                partition: k.partition,
                tier: k.tier,
                pending: k.pending,
                quarantined: k.quarantined,
                kept_for: k.kept_for,
                archiving: k.archiving,
            })
            .collect(),
        held: last.map(|l| l.held.into()).unwrap_or_default(),
    }))
}

/// Confirm an interface's shorter retention, which deletes its messages past it. It's applied
/// at once (or when the running change finishes). Operator.
#[utoipa::path(
    post, path = "/retention/{name}/confirm", operation_id = "confirm_retention", tag = "retention",
    params(("name" = String, Path, description = "Interface name")),
    responses((status = 200, body = InterfaceRetention), (status = 404, body = super::ErrorBody), (status = 409, body = super::ErrorBody))
)]
async fn confirm(engine: Eng, caller: Caller, Path(name): Path<String>) -> ApiResult<InterfaceRetention> {
    caller.require(Role::Operator)?;
    let r = &engine.retention;
    if r.get(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}` stores messages here")));
    }
    // Confirming a shorter retention approves deleting messages: recorded before it is done.
    super::record_first(&engine, caller.audit("retention.confirm").interface(&name)).await?;
    match r.confirm(&name, caller.name()).await? {
        Some(state) => {
            let archive = r.archive().await?.into_iter().find(|a| a.interface == name);
            let locked = match archive.as_ref().is_some_and(|a| a.cold_segments > 0) {
                true => engine.store.archive_locks().await?.into_iter().find(|l| l.interface == name),
                false => None,
            };
            Ok(Json(describe(r, state, archive, locked).await?))
        }
        None => Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            format!("`{name}` has no shorter retention or archive windows waiting for a confirmation"),
        )),
    }
}
