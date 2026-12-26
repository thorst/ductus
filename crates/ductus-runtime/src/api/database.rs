//! Database health (1.3.2): what the engine's last hourly look at its own tables found (findings, a
//! score, what's waiting and what it ran), with the tables, indexes and slowest statements behind
//! it. Read-only: maintenance runs in the engine (`maintenance`), never from a request.

use super::{ApiResult, Caller, Eng};
use crate::maintenance::{Finding, Ran, Report};
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(database))
}

/// How many tables and indexes are listed: the largest (and every one a finding names).
const LISTED: usize = 100;

#[derive(Serialize, ToSchema)]
pub struct DatabaseHealth {
    /// When it was read: the last hourly run's (or, before the first, just now).
    at: DateTime<Utc>,
    /// `database.maintenance`: `auto` (the engine runs what's needed) or `report` (it says what's
    /// needed).
    maintenance: &'static str,
    /// `database.window`, on the engine's `timezone` clock, and whether it's open now.
    window: String,
    window_open: bool,
    /// 100, less 15 for each warning (notes don't count), at least 0.
    score: u8,
    findings: Vec<Finding>,
    /// Maintenance found needed and not done yet, oldest first.
    waiting: Vec<Waiting>,
    /// What the last run did.
    ran: Vec<Ran>,
    /// Why the last run did less than it could (another engine maintains the database now, or
    /// this engine's deliveries were behind).
    held_back: Option<String>,
    /// The database's whole size, and the server's major version.
    database_bytes: i64,
    server_major: i32,
    /// Since when index scans are counted (the statistics' last reset, else the server's start).
    counted_since: Option<DateTime<Utc>>,
    /// The largest tables and partitions, and every one a finding names.
    tables: Vec<Table>,
    tables_total: usize,
    /// The largest indexes (a partitioned index once), and every one a finding names.
    indexes: Vec<Index>,
    indexes_total: usize,
    /// The 10 slowest statements on average, from `pg_stat_statements`; absent when it isn't
    /// installed in the engine's database (docs/operate/database.md says how).
    statements: Option<Vec<Statement>>,
}

#[derive(Serialize, ToSchema)]
pub struct Waiting {
    task: String,
    /// `vacuum`, `analyze`, `compact`, `reindex` or `drop-leftover`.
    action: String,
    target: String,
    why: String,
    first_needed: DateTime<Utc>,
    tries: i32,
    last_tried: Option<DateTime<Utc>>,
    last_error: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Table {
    name: String,
    /// The partitioned table it belongs to (`messages`), or its own name.
    family: String,
    /// All of it: the table, its TOAST and its indexes.
    bytes: i64,
    rows: Option<f64>,
    dead_rows: i64,
    changed_since_analyze: i64,
    last_vacuum: Option<DateTime<Utc>>,
    last_analyze: Option<DateTime<Utc>>,
    /// Estimated share of its heap holding no live row (0–1).
    free_share: Option<f64>,
}

#[derive(Serialize, ToSchema)]
pub struct Index {
    name: String,
    table: String,
    bytes: i64,
    scans: i64,
    valid: bool,
    /// Made by Ductus's migrations.
    ours: bool,
    unique: bool,
    /// The copy an interrupted `REINDEX CONCURRENTLY` left.
    leftover: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Statement {
    query: String,
    calls: i64,
    mean_ms: f64,
    total_ms: f64,
}

impl From<&Report> for DatabaseHealth {
    fn from(r: &Report) -> Self {
        let named = |name: &str| r.findings.iter().any(|f| f.target == name);
        let s = &r.survey;
        let tables = s
            .tables
            .iter()
            .enumerate()
            .filter(|(n, t)| *n < LISTED || named(&t.name))
            .map(|(_, t)| Table {
                name: t.name.clone(),
                family: t.family.clone(),
                bytes: t.bytes,
                rows: t.rows,
                dead_rows: t.dead_rows,
                changed_since_analyze: t.changed_since_analyze,
                last_vacuum: t.last_vacuum,
                last_analyze: t.last_analyze,
                free_share: t.free_share,
            })
            .collect();
        let indexes = s
            .indexes
            .iter()
            .enumerate()
            .filter(|(n, i)| *n < LISTED || named(&i.name) || !i.valid || !i.ours)
            .map(|(_, i)| Index {
                name: i.name.clone(),
                table: i.table.clone(),
                bytes: i.bytes,
                scans: i.scans,
                valid: i.valid,
                ours: i.ours,
                unique: i.unique,
                leftover: i.leftover,
            })
            .collect();
        Self {
            at: r.at,
            maintenance: r.maintenance,
            window: r.window.clone(),
            window_open: r.window_open,
            score: r.score,
            findings: r.findings.clone(),
            waiting: r
                .waiting
                .iter()
                .map(|t| Waiting {
                    task: t.task.clone(),
                    action: t.action.clone(),
                    target: t.target.clone(),
                    why: t.why.clone(),
                    first_needed: t.first_needed,
                    tries: t.tries,
                    last_tried: t.last_tried,
                    last_error: t.last_error.clone(),
                })
                .collect(),
            ran: r.ran.clone(),
            held_back: r.held_back.clone(),
            database_bytes: s.database_bytes,
            server_major: s.server_major,
            counted_since: s.counted_since,
            tables,
            tables_total: s.tables.len(),
            indexes,
            indexes_total: s.indexes.len(),
            statements: s.statements.as_ref().map(|all| {
                all.iter()
                    .map(|q| Statement {
                        query: q.query.clone(),
                        calls: q.calls,
                        mean_ms: q.mean_ms,
                        total_ms: q.total_ms,
                    })
                    .collect()
            }),
        }
    }
}

/// The engine's database health: what its last hourly look at its own tables found.
///
/// Findings carry their `DOC` code (docs/reference/doctor.md), the table or index, what was
/// measured and the statement that fixes it; with `maintenance: auto` the engine runs those
/// itself (`automatic`), what holds a table only in `database.window`. Before the engine's first
/// run (a few seconds after it starts) it's read now, running nothing.
#[utoipa::path(
    get, path = "/database", operation_id = "get_database", tag = "reports",
    responses((status = 200, body = DatabaseHealth))
)]
async fn database(engine: Eng, _caller: Caller) -> ApiResult<DatabaseHealth> {
    let m = &engine.retention.maintenance;
    let report = match m.last() {
        Some(r) => r,
        None => m.look().await?,
    };
    Ok(axum::Json(DatabaseHealth::from(&*report)))
}
