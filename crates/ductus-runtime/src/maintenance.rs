//! Database health as the engine runs it (1.3.2): at the end of each hourly retention run, read
//! Postgres's statistics of the engine's tables (`ductus_store::health`), decide what they call
//! for (`plan`), and with `database: { maintenance: auto }` run it: one statement at a time, busy
//! at most half the time, never while this engine's deliveries are behind, and what holds a table
//! only in `database.window`. With `report` nothing runs. Either way the findings, a score and
//! what's waiting are kept for `GET /database`, the Database page, the `database` alert and
//! `ductus doctor`.
//!
//! What it never does: change the server's settings, touch a table or index Ductus didn't make,
//! or drop an index of its own (an interrupted reindex's copy isn't one).

use chrono::{DateTime, TimeDelta, Utc};
use ductus_core::settings::{DatabaseSettings, Maintenance as Mode};
use ductus_core::zone::Zone;
use ductus_store::{IndexHealth, MaintenanceTask, Needed, Store, Survey, TableHealth};
use futures_util::future::BoxFuture;
use serde::Serialize;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A table needs a vacuum when its dead rows are past this many times autovacuum's own trigger
/// for it: autovacuum would have run long before, so it's behind (busy elsewhere, or blocked).
const BEHIND: f64 = 2.0;
/// Fewer dead (or changed) rows than this are never worth a statement, whatever the ratio.
const AT_LEAST_ROWS: i64 = 10_000;
/// Nor a table vacuumed (or analyzed) this recently: autovacuum is at it.
const RECENTLY: TimeDelta = TimeDelta::hours(1);
/// A partition is compacted when about this share of it is free…
const COMPACT_SHARE: f64 = 0.5;
/// …and that's at least this much.
const COMPACT_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
/// Not a partition that expires within this: dropping it frees the space anyway.
const EXPIRES_SOON: TimeDelta = TimeDelta::days(2);
/// Rounds of one run (see `Maintenance::run`).
const ROUNDS: usize = 3;
/// Needed this long and not done: the `database` alert, and a finding.
pub const WAITED: TimeDelta = TimeDelta::days(1);

/// One of the codes database health reports (doctor's `DOC` numbering continues).
pub use crate::pg_settings::Code;

const fn code(code: &'static str, severity: &'static str, title: &'static str, about: &'static str) -> Code {
    Code { code, severity, title, about }
}

/// Every code database health reports, for doctor's reference page. A code keeps its meaning once
/// released.
pub const CODES: &[Code] = &[
    code(
        "DOC015",
        "warning",
        "Autovacuum is behind on a table",
        "A table of the engine's has more than twice the dead rows (old row versions) at which autovacuum would clean it, and no vacuum within the hour: autovacuum is busy elsewhere or something blocks it (a long-open transaction holds back what it may clean). The table grows and its queries read past the dead rows. With `maintenance: auto` the engine runs `VACUUM (ANALYZE)` on it (it blocks no read or write); with `report`, run that statement. If it keeps coming back, look for long-open transactions (`pg_stat_activity`, `xact_start`) and raise `autovacuum_max_workers`.",
    ),
    code(
        "DOC016",
        "warning",
        "A table's statistics are stale",
        "More than twice the rows at which autovacuum would analyze a table of the engine's have changed since its last analyze, and none ran within the hour. The planner's row counts are off, and plans picked on them can be far slower (the engine's statements depend on it seeing a backlog as a backlog). With `maintenance: auto` the engine runs `ANALYZE` on it; with `report`, run that statement.",
    ),
    code(
        "DOC017",
        "note",
        "A partition is mostly empty space",
        "A partition whose period is over holds half or more empty space, at least 64 MB (estimated from its row count and its columns' widths; for an archive segments month, from what the archive counts its segments take): usually a shorter retention deleted most of its rows, or (1.3.6) the archive's segments moved to the cold tier. Postgres reuses that space only for new rows, and none come to a partition whose period is over, so the disk stays used until it expires. With `maintenance: auto` the engine compacts it (`VACUUM FULL`) in `database.window`: it holds the partition for as long as the rewrite takes, so only there, and gives up if it can't get the partition within 2 s. With `report`, run that statement in a quiet hour. A partition expiring within two days is left to expire. An archive month (`archive_index_YYYYMM`, `archive_segments_YYYYMM`) has no expiry: its rows go by the archive's windows, so one they mostly emptied is compacted once its month is over.",
    ),
    code(
        "DOC018",
        "warning",
        "An index of ours is invalid",
        "An index the engine's migrations made is marked invalid: an index build or rebuild was interrupted. Postgres still updates it on every write and never reads it, so the statements that need it scan instead. With `maintenance: auto` the engine rebuilds it (`REINDEX INDEX CONCURRENTLY`, which blocks no read or write) in `database.window`; with `report`, run that statement. A partitioned index needs Postgres 14 or later to rebuild this way; on 13, rebuild each invalid partition's index.",
    ),
    code(
        "DOC019",
        "warning",
        "An interrupted rebuild left a copy of an index",
        "An index whose name ends in `_ccnew` or `_ccold` is the copy `REINDEX CONCURRENTLY` makes, left behind when the rebuild was interrupted. It's updated on every write and never read. With `maintenance: auto` the engine drops it (`DROP INDEX CONCURRENTLY`) once no index is being built in the database; with `report`, run that statement. It's never one of the engine's own indexes, which Ductus never drops.",
    ),
    code(
        "DOC020",
        "warning",
        "An index Ductus didn't make",
        "An index on the engine's tables that its migrations didn't make. Adding indexes to these tables is strongly advised against: their indexes and statements are tuned together, every index slows each insert into the busiest tables, and one we didn't plan for can conflict with a later migration; once the tables are changed, we can't vouch for the engine's speed. If you need a search the API doesn't offer, open an issue. The engine never drops it: whoever made it decides (`DROP INDEX CONCURRENTLY`). Unused since the statistics were reset (its scans are 0): it only costs.",
    ),
    code(
        "DOC021",
        "warning",
        "Maintenance has waited a day",
        "Maintenance found needed a day ago hasn't been done. With `maintenance: auto`: the engine couldn't (it kept failing, its deliveries were behind each time, or the work needs `database.window` and the window never came while the engine ran); the finding says why. With `report`: nobody ran the statement. Opens the `database` alert.",
    ),
    code(
        "DOC022",
        "note",
        "Autovacuum is off for a table",
        "A table of the engine's has `autovacuum_enabled = off`, set by someone on purpose (Ductus never sets it). Its dead rows are never cleaned unless someone vacuums it, and the engine doesn't vacuum it either: whoever turned it off owns it. Turn it back on with `ALTER TABLE … RESET (autovacuum_enabled)`.",
    ),
    code(
        "DOC023",
        "note",
        "An index of ours isn't on every partition yet",
        "An index made after its table's partitions (1.3.4's search indexes, `messages_by_key` and `messages_by_control_id`, are made without holding up writes and so start on no partition) is missing from a partition that was there before it. The partition is read without it (a search there scans it, bounded by its dates) until it has it. With `maintenance: auto` the engine builds it on each such partition in `database.window` (`CREATE INDEX CONCURRENTLY`, which blocks no read or write, then attached); with `report`, run those statements. A partition that expires before then never needs it.",
    ),
];

/// What one finding says.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Finding {
    /// Its `DOC` code (`CODES`).
    pub code: &'static str,
    /// `warning` (it costs speed or space now) or `note`.
    pub severity: &'static str,
    /// The table or index it's about.
    pub target: String,
    /// What was measured, in words.
    pub text: String,
    /// The statement that fixes it (what the engine runs, with `auto`).
    pub statement: Option<String>,
    /// The engine will run it (`auto`, and it's ours to run); with `window`, in the window.
    pub automatic: bool,
    pub window: bool,
}

/// A maintenance statement the engine ran.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Ran {
    pub at: DateTime<Utc>,
    pub action: &'static str,
    pub target: String,
    pub took_ms: u64,
    pub bytes_before: i64,
    pub bytes_after: i64,
    pub error: Option<String>,
}

/// What the last run found (`GET /database` answers it, in `api::database`'s words).
#[derive(Debug, Clone)]
pub struct Report {
    pub at: DateTime<Utc>,
    /// `auto` or `report`.
    pub maintenance: &'static str,
    /// `database.window`, and whether it's open now.
    pub window: String,
    pub window_open: bool,
    /// 100, less 15 per warning, at least 0 (notes don't count).
    pub score: u8,
    pub findings: Vec<Finding>,
    /// Tasks found needed and not done, oldest first.
    pub waiting: Vec<MaintenanceTask>,
    /// What this run did.
    pub ran: Vec<Ran>,
    /// Why this run did less than it could: another engine maintains the database now, or this
    /// engine's deliveries were behind.
    pub held_back: Option<String>,
    pub survey: Survey,
}

/// What `plan` decided for one table or index.
#[derive(Debug, Clone)]
pub struct Planned {
    pub needed: Needed,
    pub code: &'static str,
    /// Only in `database.window`.
    pub window: bool,
    pub statement: String,
}

/// Is the engine's own work behind (a destination past its `monitor.behind`)? Set once the engine
/// exists (`Maintenance::set_busy`); without it, never.
type Busy = Box<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>;

pub struct Maintenance {
    store: Store,
    settings: DatabaseSettings,
    zone: Zone,
    /// Read from the migrations at the first run, not at the start (nothing in the start needs it).
    ours: OnceLock<ductus_store::Ours>,
    busy: OnceLock<Busy>,
    last: Mutex<Option<Arc<Report>>>,
}

impl Maintenance {
    pub fn new(store: Store, settings: DatabaseSettings, zone: Zone) -> Arc<Self> {
        Arc::new(Self { store, settings, zone, ours: OnceLock::new(), busy: OnceLock::new(), last: Mutex::new(None) })
    }

    fn ours(&self) -> &ductus_store::Ours {
        self.ours.get_or_init(ductus_store::Ours::from_migrations)
    }

    pub fn set_busy(&self, busy: Busy) {
        let _ = self.busy.set(busy);
    }

    /// The last run's report (`None` until the first run, a few seconds after the start).
    pub fn last(&self) -> Option<Arc<Report>> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    async fn behind(&self) -> bool {
        match self.busy.get() {
            Some(busy) => busy().await,
            None => false,
        }
    }

    /// One run: read, decide, do (with `auto`, holding the lock), read again if anything ran, and
    /// keep the report. Called by the hourly retention run, after it drops what expired.
    pub async fn run(&self) -> anyhow::Result<Arc<Report>> {
        let lock = self.store.maintenance_lock().await?;
        let mut held_back = lock.is_none().then(|| "another engine is maintaining the database now".to_string());
        let mut survey = self.store.health_survey(self.ours()).await?;
        let mut planned = plan(&survey, Utc::now());
        let mut ran: Vec<Ran> = Vec::new();
        if lock.is_some() {
            let mut waiting = self.store.maintenance_needed(&needs(&planned)).await?;
            // In rounds: a vacuum's fresh statistics can show a partition worth compacting, so
            // what's planned after a round runs in the next. Never a task twice in one run (one
            // that failed waits for the next hour), and at most `ROUNDS`.
            let mut tried = BTreeSet::new();
            for _ in 0..ROUNDS {
                if self.settings.maintenance != Mode::Auto {
                    break;
                }
                let open = self.window_open(Utc::now());
                let todo: Vec<&Planned> =
                    planned.iter().filter(|p| (!p.window || open) && !tried.contains(&p.needed.task())).collect();
                if todo.is_empty() {
                    break;
                }
                for p in todo {
                    if self.behind().await {
                        held_back = Some("this engine's deliveries are behind: maintenance waits for them".into());
                        break;
                    }
                    tried.insert(p.needed.task());
                    let tries = waiting.iter().find(|t| t.task == p.needed.task()).map_or(0, |t| t.tries);
                    ran.push(self.perform(p, tries).await);
                }
                survey = self.store.health_survey(self.ours()).await?;
                planned = plan(&survey, Utc::now());
                waiting = self.store.maintenance_needed(&needs(&planned)).await?;
                if held_back.is_some() {
                    break;
                }
            }
        }
        let waiting = self.store.maintenance_tasks().await?;
        if let Some(lock) = lock {
            lock.release().await;
        }
        let now = Utc::now();
        let findings = findings(&survey, &planned, &waiting, self.settings.maintenance, now);
        let report = Arc::new(Report {
            at: now,
            maintenance: self.settings.maintenance.label(),
            window: self.settings.window.to_string(),
            window_open: self.window_open(now),
            score: score(&findings),
            findings,
            waiting,
            ran,
            held_back,
            survey,
        });
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        Ok(report)
    }

    /// Read and judge, running nothing and changing nothing (no lock, no `database_maintenance`
    /// row): for `GET /database` before the first run.
    pub async fn look(&self) -> anyhow::Result<Arc<Report>> {
        let survey = self.store.health_survey(self.ours()).await?;
        let now = Utc::now();
        let planned = plan(&survey, now);
        let waiting = self.store.maintenance_tasks().await?;
        let findings = findings(&survey, &planned, &waiting, self.settings.maintenance, now);
        Ok(Arc::new(Report {
            at: now,
            maintenance: self.settings.maintenance.label(),
            window: self.settings.window.to_string(),
            window_open: self.window_open(now),
            score: score(&findings),
            findings,
            waiting,
            ran: Vec::new(),
            held_back: None,
            survey,
        }))
    }

    fn window_open(&self, now: DateTime<Utc>) -> bool {
        self.settings.window.includes(now, self.zone)
    }

    /// Run one planned statement: logged, recorded in the audit log and in `database_maintenance`,
    /// then a pause as long as it took (busy at most half the time, as retention's batches).
    async fn perform(&self, p: &Planned, tries: i32) -> Ran {
        let (action, target) = (p.needed.action, p.needed.target.clone());
        let before = self.store.table_bytes(&target).await.ok().flatten().unwrap_or(0);
        let started = Instant::now();
        let outcome = match action {
            "vacuum" => self.store.vacuum(&target, false).await,
            "compact" => self.store.vacuum(&target, true).await,
            "analyze" => self.store.analyze(&target).await,
            "reindex" => self.store.reindex(&target).await,
            "drop-leftover" => self.store.drop_leftover_index(&target).await,
            "build-index" => match target.split_once(" on ") {
                Some((root, partition)) => match self.store.missing_index(root, partition).await {
                    Ok(Some(m)) => self.store.build_partition_index(&m).await,
                    Ok(None) => Ok(()), // built meanwhile, or its partition dropped
                    Err(e) => Err(e),
                },
                None => Err(anyhow::anyhow!("not an index and a partition: {target}")),
            },
            other => Err(anyhow::anyhow!("no such maintenance action: {other}")),
        };
        let took = started.elapsed();
        let after = self.store.table_bytes(&target).await.ok().flatten().unwrap_or(0);
        let error = outcome.err().map(|e| format!("{e:#}"));
        let took_ms = took.as_millis() as u64;
        match &error {
            None => {
                tracing::info!(action, %target, took_ms, bytes_before = before, bytes_after = after, why = %p.needed.why, "database maintenance: {}", p.statement)
            }
            Some(e) => {
                tracing::warn!(action, %target, took_ms, tries = tries + 1, error = %e, "database maintenance failed; trying again next hour")
            }
        }
        if let Err(e) = self.store.maintenance_tried(&p.needed.task(), error.as_deref()).await {
            tracing::warn!(error = %format!("{e:#}"), "database maintenance: recording the outcome failed");
        }
        let mut detail = serde_json::json!({
            "action": action, "target": target, "why": p.needed.why, "statement": p.statement,
            "took_ms": took_ms, "bytes_before": before, "bytes_after": after,
        });
        let mut audit = ductus_store::Audit::new(ductus_store::By::engine(), "database.maintenance").subject(&target);
        if let Some(e) = &error {
            detail["error"] = e.clone().into();
            audit = audit.failed();
        }
        if let Err(e) = self.store.record(&audit.detail(detail)).await {
            tracing::error!(error = %format!("{e:#}"), "could not write the audit log (database maintenance)");
        }
        tokio::time::sleep(took.max(Duration::from_millis(20))).await;
        Ran { at: Utc::now(), action, target, took_ms, bytes_before: before, bytes_after: after, error }
    }
}

/// Tell the engine's maintenance when its deliveries are behind (any destination past its
/// `monitor.behind`): it waits for them. Read when a maintenance statement is about to run (one
/// count of the queues, as the API's health does).
pub fn watch_behind(engine: &Arc<crate::control::Engine>) {
    let weak = Arc::downgrade(engine);
    engine.retention.maintenance.set_busy(Box::new(move || {
        let weak = weak.clone();
        Box::pin(async move {
            let Some(engine) = weak.upgrade() else { return false };
            match engine.snapshot().await {
                Ok(snapshot) => engine.states(&snapshot).contains(&ductus_core::monitor::State::Behind.label()),
                Err(_) => false,
            }
        })
    }));
}

fn needs(planned: &[Planned]) -> Vec<Needed> {
    planned.iter().map(|p| p.needed.clone()).collect()
}

/// The tier of a `messages`/`deliveries` partition (`messages_t21_20261005`), in days.
fn tier_days(name: &str) -> Option<i64> {
    let rest = name.strip_prefix("messages_t").or_else(|| name.strip_prefix("deliveries_t"))?;
    let (tier, day) = rest.split_once('_')?;
    (day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit())).then_some(())?;
    tier.parse().ok()
}

fn quiet_since(at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    at.is_none_or(|at| now - at >= RECENTLY)
}

fn mb(bytes: f64) -> String {
    format!("{:.0} MB", bytes / 1_048_576.0)
}

/// What the survey calls for, anytime work first (vacuums, analyzes, leftovers), then what waits
/// for the window (compactions, rebuilds). Pure: the measured triggers above, and nothing else.
pub fn plan(survey: &Survey, now: DateTime<Utc>) -> Vec<Planned> {
    let mut out = Vec::new();
    for t in &survey.tables {
        if t.autovacuum_off {
            continue; // someone's on purpose: theirs (a note says so)
        }
        if let Some(p) = vacuum_or_analyze(t, now) {
            out.push(p);
        }
    }
    if !survey.index_build_running {
        for i in survey.indexes.iter().filter(|i| i.leftover) {
            out.push(Planned {
                needed: Needed {
                    action: "drop-leftover",
                    target: i.name.clone(),
                    why: format!(
                        "the copy an interrupted REINDEX CONCURRENTLY left ({} on {})",
                        mb(i.bytes as f64),
                        i.table
                    ),
                },
                code: "DOC019",
                window: false,
                statement: format!("DROP INDEX CONCURRENTLY {}", ductus_store::ident(&i.name)),
            });
        }
    }
    for t in &survey.tables {
        if let Some(p) = compaction(t, now) {
            out.push(p);
        }
    }
    if !survey.index_build_running {
        for i in survey.indexes.iter().filter(|i| i.ours && !i.valid && !i.leftover) {
            // Invalid because partitions lack it (made `ON ONLY`): built on each, not reindexed (a
            // reindex rebuilds the partitions' indexes there are, and makes none).
            match i.missing.is_empty() {
                true => out.extend(rebuild(i, survey.server_major)),
                false => out.extend(build_missing(i)),
            }
        }
    }
    out
}

fn vacuum_or_analyze(t: &TableHealth, now: DateTime<Utc>) -> Option<Planned> {
    let dead = t.dead_rows as f64;
    if t.dead_rows >= AT_LEAST_ROWS && dead > BEHIND * t.vacuum_trigger && quiet_since(t.last_vacuum, now) {
        return Some(Planned {
            needed: Needed {
                action: "vacuum",
                target: t.name.clone(),
                why: format!(
                    "{} dead rows, autovacuum's trigger for it is {:.0}; last vacuum {}",
                    t.dead_rows,
                    t.vacuum_trigger,
                    t.last_vacuum.map_or_else(|| "never".into(), |at| at.format("%Y-%m-%d %H:%M UTC").to_string())
                ),
            },
            code: "DOC015",
            window: false,
            statement: format!("VACUUM (ANALYZE) {}", ductus_store::ident(&t.name)),
        });
    }
    let changed = t.changed_since_analyze as f64;
    if t.changed_since_analyze >= AT_LEAST_ROWS
        && changed > BEHIND * t.analyze_trigger
        && quiet_since(t.last_analyze, now)
    {
        return Some(Planned {
            needed: Needed {
                action: "analyze",
                target: t.name.clone(),
                why: format!(
                    "{} rows changed since its last analyze, autoanalyze's trigger for it is {:.0}",
                    t.changed_since_analyze, t.analyze_trigger
                ),
            },
            code: "DOC016",
            window: false,
            statement: format!("ANALYZE {}", ductus_store::ident(&t.name)),
        });
    }
    None
}

/// An archive month's table (`archive_index_202611`, `archive_segments_202611`): its rows go by the
/// archive's windows (1.3.3), not by the partition, so it has no expiry to wait for.
fn archive_month(name: &str) -> bool {
    let month = name.strip_prefix("archive_index_").or_else(|| name.strip_prefix("archive_segments_"));
    month.is_some_and(|m| m.len() == 6 && m.bytes().all(|b| b.is_ascii_digit()))
}

fn compaction(t: &TableHealth, now: DateTime<Utc>) -> Option<Planned> {
    let ends = t.ends?;
    // A tier partition expires `days` after its period; one expiring soon is left to expire.
    let expires = match tier_days(&t.name) {
        Some(days) => Some(ends + TimeDelta::days(days)),
        None if archive_month(&t.name) => None,
        None => return None,
    };
    // An archive segments month: what its segments take, counted, against its size (their bytes
    // are in its TOAST, which the heap's estimate doesn't see; a move to the cold tier leaves rows).
    let (share, free) = match t.kept_bytes {
        Some(kept) if t.bytes > 0 => {
            let free = (t.bytes - kept).max(0) as f64;
            (free / t.bytes as f64, free)
        }
        _ => {
            let share = t.free_share?;
            (share, share * t.bytes as f64)
        }
    };
    if ends > now || expires.is_some_and(|e| e - now < EXPIRES_SOON) || share < COMPACT_SHARE || free < COMPACT_BYTES {
        return None;
    }
    let until = match expires {
        Some(e) => format!("it expires {}", e.format("%Y-%m-%d")),
        None => "the archive's windows delete its rows".to_string(),
    };
    Some(Planned {
        needed: Needed {
            action: "compact",
            target: t.name.clone(),
            why: format!(
                "about {:.0}% of its {} is free ({}), its period is over, {until}",
                share * 100.0,
                mb(t.bytes as f64),
                mb(free),
            ),
        },
        code: "DOC017",
        window: true,
        statement: format!("VACUUM (FULL, ANALYZE) {}", ductus_store::ident(&t.name)),
    })
}

/// An index of ours on each partition that hasn't got it yet (1.3.4's search indexes on the
/// partitions made before them), one at a time in the window.
fn build_missing(i: &IndexHealth) -> Vec<Planned> {
    i.missing
        .iter()
        .map(|leaf| Planned {
            needed: Needed {
                action: "build-index",
                target: format!("{} on {}", i.name, leaf.partition),
                why: format!(
                    "{} was made before {} and hasn't got it; until it has, {} isn't used there",
                    leaf.partition, i.name, i.name
                ),
            },
            code: "DOC023",
            window: true,
            statement: format!("{}; {}", leaf.create, leaf.attach),
        })
        .collect()
}

fn rebuild(i: &IndexHealth, server_major: i32) -> Vec<Planned> {
    let partitioned = !i.invalid_parts.is_empty() && i.invalid_parts.iter().any(|p| *p != i.name);
    // Postgres 13 can't rebuild a partitioned index concurrently: each invalid partition's instead.
    let targets: Vec<String> =
        if partitioned && server_major < 14 { i.invalid_parts.clone() } else { vec![i.name.clone()] };
    targets
        .into_iter()
        .map(|target| Planned {
            statement: format!("REINDEX INDEX CONCURRENTLY {}", ductus_store::ident(&target)),
            needed: Needed {
                action: "reindex",
                why: format!("invalid ({} on {}; never read, still written)", mb(i.bytes as f64), i.table),
                target,
            },
            code: "DOC018",
            window: true,
        })
        .collect()
}

/// The findings: what's planned (worded for `mode`), what the engine leaves to others (indexes it
/// didn't make, autovacuum turned off), and what has waited a day.
pub fn findings(
    survey: &Survey,
    planned: &[Planned],
    waiting: &[MaintenanceTask],
    mode: Mode,
    now: DateTime<Utc>,
) -> Vec<Finding> {
    let severity = |code: &str| CODES.iter().find(|c| c.code == code).map_or("note", |c| c.severity);
    let mut out: Vec<Finding> = planned
        .iter()
        .map(|p| Finding {
            code: p.code,
            severity: severity(p.code),
            target: p.needed.target.clone(),
            text: p.needed.why.clone(),
            statement: Some(p.statement.clone()),
            automatic: mode == Mode::Auto,
            window: p.window,
        })
        .collect();
    for t in waiting.iter().filter(|t| now - t.first_needed >= WAITED) {
        let why = match (&t.last_error, mode) {
            (_, Mode::Report) => "maintenance: report, so the engine runs nothing".to_string(),
            (Some(e), Mode::Auto) => format!("{} tries failed, the last: {e}", t.tries),
            (None, Mode::Auto) => "its deliveries were behind each time, or the window never came while it ran".into(),
        };
        out.push(Finding {
            code: "DOC021",
            severity: "warning",
            target: t.target.clone(),
            text: format!("{} needed since {} ({}); {why}", t.task, t.first_needed.format("%Y-%m-%d %H:%M UTC"), t.why),
            statement: None,
            automatic: false,
            window: false,
        });
    }
    for i in survey.indexes.iter().filter(|i| !i.ours && !i.leftover) {
        let used = if i.scans == 0 {
            "never used since the statistics were reset".into()
        } else {
            format!("{} scans", i.scans)
        };
        out.push(Finding {
            code: "DOC020",
            severity: "warning",
            target: i.name.clone(),
            text: format!("on {}, {}, {used}", i.table, mb(i.bytes as f64)),
            statement: Some(format!("DROP INDEX CONCURRENTLY {}", ductus_store::ident(&i.name))),
            automatic: false,
            window: false,
        });
    }
    for t in survey.tables.iter().filter(|t| t.autovacuum_off) {
        out.push(Finding {
            code: "DOC022",
            severity: "note",
            target: t.name.clone(),
            text: format!("{} dead rows, {}", t.dead_rows, mb(t.bytes as f64)),
            statement: Some(format!("ALTER TABLE {} RESET (autovacuum_enabled)", ductus_store::ident(&t.name))),
            automatic: false,
            window: false,
        });
    }
    out
}

/// 100, less 15 for each warning, at least 0. Notes don't count: they're tuning or scheduled.
pub fn score(findings: &[Finding]) -> u8 {
    let warnings = findings.iter().filter(|f| f.severity == "warning").count();
    100u8.saturating_sub(u8::try_from(warnings.saturating_mul(15)).unwrap_or(u8::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str) -> TableHealth {
        TableHealth {
            name: name.into(),
            family: "messages".into(),
            bytes: 0,
            heap_bytes: 0,
            rows: Some(1_000_000.0),
            dead_rows: 0,
            changed_since_analyze: 0,
            last_vacuum: None,
            last_analyze: None,
            vacuum_trigger: 50_050.0,
            analyze_trigger: 20_050.0,
            autovacuum_off: false,
            ends: None,
            free_share: None,
            kept_bytes: None,
        }
    }

    fn survey(tables: Vec<TableHealth>, indexes: Vec<IndexHealth>) -> Survey {
        Survey {
            at: Utc::now(),
            tables,
            indexes,
            statements: None,
            counted_since: None,
            server_major: 18,
            database_bytes: 0,
            index_build_running: false,
        }
    }

    fn index(name: &str) -> IndexHealth {
        IndexHealth {
            name: name.into(),
            table: "messages".into(),
            bytes: 8192,
            scans: 0,
            valid: true,
            ours: true,
            unique: false,
            leftover: false,
            invalid_parts: Vec::new(),
            missing: Vec::new(),
        }
    }

    fn actions(p: &[Planned]) -> Vec<String> {
        p.iter().map(|p| p.needed.task()).collect()
    }

    #[test]
    fn vacuums_only_where_autovacuum_is_well_behind() {
        let now = Utc::now();
        let mut t = table("messages_t7_20261225");
        t.dead_rows = 100_000; // just under twice the trigger
        assert!(plan(&survey(vec![t.clone()], vec![]), now).is_empty());
        t.dead_rows = 100_101;
        assert_eq!(actions(&plan(&survey(vec![t.clone()], vec![]), now)), ["vacuum messages_t7_20261225"]);
        t.last_vacuum = Some(now - TimeDelta::minutes(30)); // autovacuum is at it
        assert!(plan(&survey(vec![t.clone()], vec![]), now).is_empty());
        // A small table, however many times its trigger: not worth a statement.
        let mut small = table("lane_leases");
        small.vacuum_trigger = 50.0;
        small.dead_rows = 5_000;
        assert!(plan(&survey(vec![small], vec![]), now).is_empty());
    }

    #[test]
    fn analyzes_stale_statistics() {
        let mut t = table("deliveries_t7_20261225");
        t.changed_since_analyze = 50_000;
        let p = plan(&survey(vec![t], vec![]), Utc::now());
        assert_eq!(actions(&p), ["analyze deliveries_t7_20261225"]);
        assert!(!p[0].window);
    }

    #[test]
    fn leaves_tables_with_autovacuum_turned_off_to_whoever_did_it() {
        let mut t = table("messages_t7_20261225");
        t.dead_rows = 900_000;
        t.autovacuum_off = true;
        let s = survey(vec![t], vec![]);
        assert!(plan(&s, Utc::now()).is_empty());
        let f = findings(&s, &[], &[], Mode::Auto, Utc::now());
        assert_eq!(f.iter().map(|f| f.code).collect::<Vec<_>>(), ["DOC022"]);
    }

    #[test]
    fn compacts_a_mostly_empty_partition_whose_period_is_over_in_the_window() {
        let now: DateTime<Utc> = "2026-12-25T12:00:00Z".parse().unwrap();
        let mut t = table("messages_t49_20261214");
        t.ends = Some("2026-12-21T00:00:00Z".parse().unwrap());
        t.bytes = 1 << 30;
        t.free_share = Some(0.8);
        let p = plan(&survey(vec![t.clone()], vec![]), now);
        assert_eq!(actions(&p), ["compact messages_t49_20261214"]);
        assert!(p[0].window, "VACUUM FULL holds the partition: only in the window");
        assert_eq!(p[0].statement, "VACUUM (FULL, ANALYZE) \"messages_t49_20261214\"");
        // Its period isn't over: rows still come.
        let mut open = t.clone();
        open.ends = Some(now + TimeDelta::days(1));
        assert!(plan(&survey(vec![open], vec![]), now).is_empty());
        // It expires tomorrow anyway.
        let mut soon = t.clone();
        soon.name = "messages_t7_20261218".into();
        soon.ends = Some("2026-12-19T00:00:00Z".parse().unwrap()); // dropped from 2026-12-26
        assert!(plan(&survey(vec![soon], vec![]), now).is_empty());
        // Too little to win back.
        let mut little = t.clone();
        little.bytes = 50 << 20; // 80% of it is 40 MB
        assert!(plan(&survey(vec![little], vec![]), now).is_empty());
        // Not a tier partition: the held area drops by month once finished.
        let mut held = t.clone();
        held.name = "messages_held_202611".into();
        assert!(plan(&survey(vec![held], vec![]), now).is_empty());
        // An archive month its windows emptied: compacted, with no expiry to wait for.
        let mut archived = t;
        archived.name = "archive_segments_202611".into();
        archived.ends = Some("2026-12-01T00:00:00Z".parse().unwrap());
        let p = plan(&survey(vec![archived.clone()], vec![]), now);
        assert_eq!(actions(&p), ["compact archive_segments_202611"]);
        assert!(p[0].needed.why.ends_with("the archive's windows delete its rows"), "{}", p[0].needed.why);
        // Its segments moved to the cold tier (1.3.6): the rows stay and the heap looks full, but
        // the counted bytes say most of it (its TOAST) is free.
        let mut moved = archived.clone();
        moved.free_share = Some(0.1);
        moved.bytes = 200 << 20;
        moved.kept_bytes = Some(20 << 20);
        let p = plan(&survey(vec![moved.clone()], vec![]), now);
        assert_eq!(actions(&p), ["compact archive_segments_202611"], "moved: compacted");
        assert!(p[0].needed.why.starts_with("about 90% of its 200 MB is free"), "{}", p[0].needed.why);
        moved.kept_bytes = Some(150 << 20);
        assert!(plan(&survey(vec![moved], vec![]), now).is_empty(), "most of it still in Postgres");
        archived.ends = Some("2027-01-01T00:00:00Z".parse().unwrap()); // this month: rows still come
        assert!(plan(&survey(vec![archived], vec![]), now).is_empty());
    }

    #[test]
    fn rebuilds_invalid_indexes_of_ours_and_drops_leftover_copies_only() {
        let mut bad = index("deliveries_queue");
        bad.valid = false;
        bad.invalid_parts = vec!["deliveries_t7_20261225_destination_id_idx".into()];
        let mut copy = index("messages_pending_ccnew");
        copy.leftover = true;
        copy.ours = false;
        let mut theirs = index("my_report_idx");
        theirs.ours = false;
        theirs.valid = false;
        let s = survey(vec![], vec![bad.clone(), copy, theirs]);
        let p = plan(&s, Utc::now());
        assert_eq!(actions(&p), ["drop-leftover messages_pending_ccnew", "reindex deliveries_queue"]);
        assert!(p[1].window && !p[0].window);
        let f = findings(&s, &p, &[], Mode::Auto, Utc::now());
        let theirs = f.iter().find(|f| f.code == "DOC020").unwrap();
        assert_eq!((theirs.target.as_str(), theirs.automatic), ("my_report_idx", false), "never ours to drop");
        // Postgres 13: each invalid partition's index instead.
        let mut old = survey(vec![], vec![bad]);
        old.server_major = 13;
        assert_eq!(actions(&plan(&old, Utc::now())), ["reindex deliveries_t7_20261225_destination_id_idx"]);
        // An index being built now (its copy looks like a leftover): nothing is touched.
        let mut busy = s;
        busy.index_build_running = true;
        assert!(plan(&busy, Utc::now()).is_empty());
    }

    #[test]
    fn work_waiting_a_day_is_a_finding_that_says_why() {
        let now = Utc::now();
        let task = |first: DateTime<Utc>, error: Option<&str>| MaintenanceTask {
            task: "compact messages_t49_20261214".into(),
            action: "compact".into(),
            target: "messages_t49_20261214".into(),
            why: "about 80% free".into(),
            first_needed: first,
            tries: 3,
            last_tried: None,
            last_error: error.map(str::to_string),
        };
        let s = survey(vec![], vec![]);
        assert!(findings(&s, &[], &[task(now - TimeDelta::hours(23), None)], Mode::Auto, now).is_empty());
        let f = findings(
            &s,
            &[],
            &[task(now - TimeDelta::hours(25), Some("canceling statement due to lock timeout"))],
            Mode::Auto,
            now,
        );
        assert_eq!(f[0].code, "DOC021");
        assert!(
            f[0].text.contains("3 tries failed, the last: canceling statement due to lock timeout"),
            "{}",
            f[0].text
        );
        let f = findings(&s, &[], &[task(now - TimeDelta::hours(25), None)], Mode::Report, now);
        assert!(f[0].text.contains("maintenance: report"), "{}", f[0].text);
    }

    #[test]
    fn scores_warnings_only() {
        let f = |severity| Finding {
            code: "DOC015",
            severity,
            target: String::new(),
            text: String::new(),
            statement: None,
            automatic: true,
            window: false,
        };
        assert_eq!(score(&[]), 100);
        assert_eq!(score(&[f("note"), f("note")]), 100);
        assert_eq!(score(&[f("warning"), f("note")]), 85);
        assert_eq!(score(&vec![f("warning"); 9]), 0);
    }

    #[test]
    fn every_code_is_registered_once() {
        let mut seen = BTreeSet::new();
        for c in CODES {
            assert!(seen.insert(c.code), "{} twice", c.code);
            assert!(
                !crate::pg_settings::CODES.iter().any(|p| p.code == c.code),
                "{} is doctor's settings code",
                c.code
            );
        }
    }
}
