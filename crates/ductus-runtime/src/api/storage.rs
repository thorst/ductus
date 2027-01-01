//! The lifecycle preview and storage analytics (1.3.5): what the hot store drops and the archive
//! purges in the coming days, and what each interface stores, by type, with where it's heading.
//! Both are read when asked, from the catalog and the counts the engine keeps as it stores
//! (`message_days`): no scan of the messages. Counts and sizes say nothing about a patient, so
//! any signed-in caller may read them.

use super::{ApiResult, Eng};
use axum::Json;
use axum::extract::Query;
use chrono::{NaiveDate, TimeDelta, Utc};
use ductus_store::MessageDay;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(upcoming)).routes(routes!(storage))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UpcomingQuery {
    /// How many days ahead, today included (default 7, at most 60).
    days: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct Upcoming {
    /// The days looked ahead, today included.
    days: i32,
    /// The hot store's partitions that drop in those days, soonest first.
    drops: Vec<DropInfo>,
    /// What each archive with windows purges in those days.
    archives: Vec<ArchiveNext>,
    /// The first day counts were kept (the upgrade to 1.3.5): days before it count nothing.
    counted_since: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct DropInfo {
    partition: String,
    /// Its tier: days its messages are kept.
    tier: i16,
    /// The days it holds, `from` up to (not including) `until`.
    from: NaiveDate,
    until: NaiveDate,
    /// The day the hourly run drops it, unless something keeps it (`archive_behind`, or messages
    /// still needed, which move to the held area).
    drops_on: NaiveDate,
    /// On disk: its messages and deliveries, with their indexes.
    bytes: i64,
    /// Rows Postgres last counted in it (an estimate); none until it has counted.
    rows_estimate: Option<i64>,
    /// Per interface of its tier, messages counted arriving those days.
    interfaces: Vec<Counted>,
    /// Archiving interfaces whose archive doesn't have all of its messages yet: it waits for them.
    archive_behind: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Counted {
    interface: String,
    messages: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ArchiveNext {
    interface: String,
    /// The windows applied, as ductus.yaml writes them (`payloads 1y, index 7y`).
    windows: String,
    /// Per day: payloads that go (messages and bytes as received) and index rows that go. From
    /// the counts of what arrived, so about: messages the archive skipped are counted too.
    days: Vec<ArchiveDayInfo>,
    /// Its windows have rules by status, which the counts can't tell apart: counted as `sent`.
    status_rules: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ArchiveDayInfo {
    day: NaiveDate,
    payloads: i64,
    payload_bytes: i64,
    index: i64,
}

/// What goes in the coming days: the hot store's partitions that drop (when, their size, the
/// messages counted in them per interface, and whether an archive still waits for them), and
/// each archive's purges (payloads and index rows, by day, from its windows). Read from the
/// catalog and the engine's own counts when asked: nothing is scanned.
#[utoipa::path(
    get, path = "/retention/upcoming", operation_id = "retention_upcoming", tag = "retention",
    params(UpcomingQuery),
    responses((status = 200, body = Upcoming))
)]
async fn upcoming(engine: Eng, Query(q): Query<UpcomingQuery>) -> ApiResult<Upcoming> {
    let days = q.days.unwrap_or(7).clamp(1, 60);
    let drops = engine.store.upcoming_drops(days).await?;
    let archives = engine.store.archive_previews(days).await?;
    let counted_since = engine.store.first_counted_day().await?;
    Ok(Json(Upcoming {
        days,
        drops: drops
            .into_iter()
            .map(|d| DropInfo {
                partition: d.partition,
                tier: d.tier,
                from: d.from,
                until: d.until,
                drops_on: d.drops_on,
                bytes: d.bytes,
                rows_estimate: d.rows_estimate,
                interfaces: d
                    .interfaces
                    .into_iter()
                    .map(|(interface, messages)| Counted { interface, messages })
                    .collect(),
                archive_behind: d.archive_behind,
            })
            .collect(),
        archives: archives
            .into_iter()
            .map(|a| ArchiveNext {
                interface: a.interface,
                windows: crate::retention::describe_windows(&a.windows),
                days: a
                    .days
                    .into_iter()
                    .map(|d| ArchiveDayInfo {
                        day: d.day,
                        payloads: d.payloads,
                        payload_bytes: d.payload_bytes,
                        index: d.index,
                    })
                    .collect(),
                status_rules: a.status_rules,
            })
            .collect(),
        counted_since,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct StorageReport {
    /// The first day counts were kept (the upgrade to 1.3.5); averages use the whole days since.
    counted_since: Option<NaiveDate>,
    /// Each interface that stored something in the last 28 days, by name.
    interfaces: Vec<InterfaceStorage>,
    hot_store: HotStore,
    /// Each archiving interface's archive.
    archives: Vec<ArchiveStorage>,
}

#[derive(Serialize, ToSchema, Default, Clone, Copy)]
pub struct PerDay {
    /// Messages a day, on average.
    pub(super) messages: f64,
    /// Their bytes as received, a day.
    bytes: f64,
}

#[derive(Serialize, ToSchema)]
pub struct InterfaceStorage {
    name: String,
    /// Its tier: how many days the hot store keeps its messages (none: not known here).
    retention_days: Option<i16>,
    /// So far today (UTC): its messages and their bytes, not an average.
    today: PerDay,
    /// The last 7 whole days' average (fewer when its counting began since: the upgrade, or its
    /// first message), and the last 28's.
    last_7_days: PerDay,
    last_28_days: PerDay,
    /// By MSH-9 type (`""`: not HL7 v2), the most bytes first.
    types: Vec<TypeStorage>,
    /// What its messages take in the hot store at the last 7 days' rate once its tier is full: a
    /// day's bytes × its days × the hot store's on-disk ratio (once known; as received before).
    hot_steady_bytes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct TypeStorage {
    message_type: String,
    today: PerDay,
    last_7_days: PerDay,
    last_28_days: PerDay,
}

#[derive(Serialize, ToSchema)]
pub struct HotStore {
    /// On disk now: every partition of messages and deliveries, indexes and TOAST included.
    bytes_on_disk: i64,
    /// What the counted messages it holds took as received (each interface's last `retention`
    /// days of counts).
    received_bytes_held: i64,
    /// `bytes_on_disk` / `received_bytes_held`: what a byte received takes on disk (deliveries,
    /// indexes, Postgres's own overhead and compression). None until every interface's whole
    /// retention has been counted: before, the hot store also holds messages stored before the
    /// counting began, and the ratio would be too high.
    ratio: Option<f64>,
    /// When `ratio` is known: counting's first day plus the longest retention counted.
    ratio_from: Option<NaiveDate>,
    /// The hot store once every tier holds its days at the last 7 days' rate (each interface's
    /// `hot_steady_bytes`): as received while `ratio` isn't known, so less than it will take.
    steady_bytes: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ArchiveStorage {
    interface: String,
    /// Its payloads as stored (compressed), and as received.
    stored_bytes: i64,
    raw_bytes: i64,
    /// What it adds a day at the last 7 days' rate, compressed as it compresses now.
    stored_per_day: f64,
    /// Its size in 30, 90 and 365 days at that rate; a payload window holds it at that many days'.
    in_30_days: i64,
    in_90_days: i64,
    in_365_days: i64,
    /// Its payload window in days (none: forever).
    payload_days: Option<i32>,
}

/// What each interface stores, by type: messages and bytes a day over the last 7 and 28 days, the
/// hot store on disk and where it settles at that rate, and each archive's size now and in 30,
/// 90 and 365 days. From the engine's own counts and the catalog: nothing is scanned.
#[utoipa::path(
    get, path = "/storage", operation_id = "storage_report", tag = "retention",
    responses((status = 200, body = StorageReport))
)]
async fn storage(engine: Eng) -> ApiResult<StorageReport> {
    let today = Utc::now().date_naive();
    let counted = engine.store.message_days(today - TimeDelta::days(400), None).await?;
    let counted_since = engine.store.first_counted_day().await?;
    let tiers: BTreeMap<String, i16> =
        engine.store.retention().await?.into_iter().map(|r| (r.interface, r.days)).collect();
    let bytes_on_disk = engine.store.hot_store_bytes().await?;
    let names: BTreeSet<&str> =
        counted.iter().filter(|d| d.day >= today - TimeDelta::days(28)).map(|d| d.interface.as_str()).collect();
    let held = |name: &str| -> i64 {
        let days = i64::from(tiers.get(name).copied().unwrap_or(0));
        counted.iter().filter(|d| d.interface == name && d.day >= today - TimeDelta::days(days)).map(|d| d.bytes).sum()
    };
    let received_bytes_held: i64 = names.iter().map(|&n| held(n)).sum();
    let longest = names.iter().filter_map(|&n| tiers.get(n).copied()).max().unwrap_or(0);
    let ratio_from = counted_since.map(|s| s + TimeDelta::days(i64::from(longest)));
    let ratio = (received_bytes_held > 0 && ratio_from.is_some_and(|f| f <= today))
        .then(|| bytes_on_disk as f64 / received_bytes_held as f64);
    let mut interfaces = Vec::new();
    for &name in &names {
        let mine: Vec<&MessageDay> = counted.iter().filter(|d| d.interface == name).collect();
        // Its own first day: an interface added since the upgrade averages from when it began.
        let counted_since = mine.first().map(|d| d.day);
        let last_7_days = average(&mine, today, counted_since, 7);
        let kinds: BTreeSet<&str> = mine.iter().map(|d| d.message_type.as_str()).collect();
        let mut types: Vec<TypeStorage> = kinds
            .into_iter()
            .map(|t| {
                let of: Vec<&MessageDay> = mine.iter().copied().filter(|d| d.message_type == t).collect();
                TypeStorage {
                    message_type: t.to_string(),
                    today: so_far(&of, today),
                    last_7_days: average(&of, today, counted_since, 7),
                    last_28_days: average(&of, today, counted_since, 28),
                }
            })
            .collect();
        types.sort_by(|a, b| b.last_28_days.bytes.total_cmp(&a.last_28_days.bytes));
        let retention_days = tiers.get(name).copied();
        let steady = last_7_days.bytes * f64::from(retention_days.unwrap_or(0)) * ratio.unwrap_or(1.0);
        interfaces.push(InterfaceStorage {
            name: name.to_string(),
            retention_days,
            today: so_far(&mine, today),
            last_7_days,
            last_28_days: average(&mine, today, counted_since, 28),
            types,
            hot_steady_bytes: steady as i64,
        });
    }
    let steady_bytes = interfaces.iter().map(|i| i.hot_steady_bytes).sum();
    let mut archives = Vec::new();
    for a in engine.store.archive_progress().await? {
        let theirs: Vec<&MessageDay> = counted.iter().filter(|d| d.interface == a.interface).collect();
        let raw_per_day = average(&theirs, today, theirs.first().map(|d| d.day), 7).bytes;
        let compress = if a.raw_bytes > 0 { a.stored_bytes as f64 / a.raw_bytes as f64 } else { 1.0 };
        let per_day = raw_per_day * compress;
        let payload_days = a.windows().payloads;
        let size_in = |days: i64| -> i64 {
            let grown = a.stored_bytes as f64 + per_day * days as f64;
            let held = payload_days.map(|w| (per_day * f64::from(w)).max(a.stored_bytes as f64));
            held.map_or(grown, |h| grown.min(h)) as i64
        };
        archives.push(ArchiveStorage {
            interface: a.interface.clone(),
            stored_bytes: a.stored_bytes,
            raw_bytes: a.raw_bytes,
            stored_per_day: per_day,
            in_30_days: size_in(30),
            in_90_days: size_in(90),
            in_365_days: size_in(365),
            payload_days,
        });
    }
    Ok(Json(StorageReport {
        counted_since,
        interfaces,
        hot_store: HotStore { bytes_on_disk, received_bytes_held, ratio, ratio_from, steady_bytes },
        archives,
    }))
}

/// The last `last` whole days' average (today is still arriving), none before counting began.
pub(super) fn average(rows: &[&MessageDay], today: NaiveDate, since: Option<NaiveDate>, last: i64) -> PerDay {
    let first = (today - TimeDelta::days(last)).max(since.unwrap_or(today));
    let days = (today - first).num_days().max(0) as f64;
    let (m, b) =
        rows.iter().filter(|d| d.day >= first && d.day < today).fold((0, 0), |(m, b), d| (m + d.messages, b + d.bytes));
    if days == 0.0 { PerDay::default() } else { PerDay { messages: m as f64 / days, bytes: b as f64 / days } }
}

/// Today's so far: a count, not an average.
fn so_far(rows: &[&MessageDay], today: NaiveDate) -> PerDay {
    let (m, b) = rows.iter().filter(|d| d.day == today).fold((0i64, 0i64), |(m, b), d| (m + d.messages, b + d.bytes));
    PerDay { messages: m as f64, bytes: b as f64 }
}
