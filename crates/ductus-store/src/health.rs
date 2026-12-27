//! Database health (1.3.2): what the catalog and Postgres's statistics say about the engine's own
//! tables and indexes (`survey`), the maintenance statements the engine runs on them, the
//! `database_maintenance` table of tasks found needed, and the lock that keeps two engines from
//! maintaining one database at once. Deciding what's needed is `ductus_runtime::maintenance`'s.
//!
//! Everything here reads catalogs and statistics views only (no table is scanned), and only the
//! engine's own schema (`current_schema()`, as retention's catalog queries: a bench's scratch
//! schema shares the catalog).

use super::Store;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;

/// The advisory lock a maintenance run holds: "ductusmt" in ASCII, apart from the engines' random
/// keys and the documentation lock's. Database-wide (as all advisory locks), so a bench's engine
/// and a live one beside it take turns too.
const MAINTENANCE_LOCK: i64 = 0x6475_6374_7573_6d74;

/// One table (or partition) with storage: its size and Postgres's counts of it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TableHealth {
    pub name: String,
    /// The partitioned table it belongs to (`messages`, `deliveries`, `archive_index`, …), or its
    /// own name.
    pub family: String,
    /// All of it: the table, its TOAST and its indexes.
    pub bytes: i64,
    /// The table alone (its heap).
    pub heap_bytes: i64,
    /// Postgres's estimate of its rows (`reltuples`); `None` before its first vacuum or analyze.
    pub rows: Option<f64>,
    pub dead_rows: i64,
    /// Rows inserted, updated or deleted since its last analyze.
    pub changed_since_analyze: i64,
    pub last_vacuum: Option<DateTime<Utc>>,
    pub last_analyze: Option<DateTime<Utc>>,
    /// Where autovacuum would vacuum it: `threshold + scale × rows` (its own settings, else the
    /// server's).
    pub vacuum_trigger: f64,
    pub analyze_trigger: f64,
    /// `autovacuum_enabled = off` on it.
    pub autovacuum_off: bool,
    /// A range partition's end (its period is over once that's past).
    pub ends: Option<DateTime<Utc>>,
    /// Estimated share of the heap that holds no live row (0–1), from the live rows counted now,
    /// the heap's size now and the columns' average widths (before its first analyze, the dead
    /// rows' share of all rows); `None` when Postgres has no count of it yet.
    pub free_share: Option<f64>,
    /// An archive segments month (`archive_segments_202611`): what its segments' bytes take now,
    /// as the archive counts them (`archive_months`: stored, minus what moved to the cold tier).
    /// They're in its TOAST, which `free_share` doesn't see: a segment moved to the cold tier
    /// (1.3.6) leaves its row, so only this says its bytes are free.
    pub kept_bytes: Option<i64>,
}

/// One index on the engine's tables (a partitioned index counts once: its partitions' sizes and
/// scans added up).
#[derive(Debug, Clone)]
pub struct IndexHealth {
    pub name: String,
    pub table: String,
    pub bytes: i64,
    /// Index scans since the statistics were last reset.
    pub scans: i64,
    /// Every partition of it is valid. An invalid index is still updated on every write but never
    /// read: what an interrupted `CREATE INDEX CONCURRENTLY` or `REINDEX CONCURRENTLY` leaves.
    pub valid: bool,
    /// Made by Ductus's migrations (or behind one of their constraints).
    pub ours: bool,
    pub unique: bool,
    /// The copy an interrupted `REINDEX CONCURRENTLY` left (`…_ccnew`, `…_ccold`).
    pub leftover: bool,
    /// The invalid partitions' index names (the ones a reindex would rebuild).
    pub invalid_parts: Vec<String>,
    /// The partitions of its table with no index of it yet (a partitioned index made `ON ONLY`, as
    /// 1.3.4's search indexes are, until each one's is built and attached): what a build makes.
    pub missing: Vec<MissingIndex>,
}

/// A partition without an index of ours its table has (`IndexHealth::missing`), and the two
/// statements that give it one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingIndex {
    pub partition: String,
    /// `CREATE INDEX CONCURRENTLY "messages_t7_20261225_by_key" ON "messages_t7_20261225" USING btree (…)`.
    pub create: String,
    /// `ALTER INDEX "messages_t7_by_key" ATTACH PARTITION "messages_t7_20261225_by_key"`.
    pub attach: String,
}

impl MissingIndex {
    /// `root`'s index for `partition`: named `<partition>_<root without its table's name>`
    /// (`messages_t7_20261225_by_key`), defined as `parent_definition`, the index on the
    /// partition's parent table it's attached to.
    pub fn new(root: &str, table: &str, partition: &str, parent: &str, parent_definition: &str) -> Option<Self> {
        let using = &parent_definition[parent_definition.find(" USING ")?..];
        let suffix = root.strip_prefix(&format!("{table}_")).unwrap_or(root);
        let name = format!("{partition}_{suffix}");
        Some(Self {
            partition: partition.to_string(),
            create: format!("CREATE INDEX CONCURRENTLY {} ON {}{using}", ident(&name), ident(partition)),
            attach: format!("ALTER INDEX {} ATTACH PARTITION {}", ident(parent), ident(&name)),
        })
    }

    /// The index's name, as `create` makes it.
    pub fn name(&self) -> &str {
        let after = &self.create["CREATE INDEX CONCURRENTLY \"".len()..];
        &after[..after.find('"').unwrap_or(after.len())]
    }
}

/// One statement from `pg_stat_statements`.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StatementHealth {
    pub query: String,
    pub calls: i64,
    pub mean_ms: f64,
    pub total_ms: f64,
}

/// What the catalog says, at one moment.
#[derive(Debug, Clone)]
pub struct Survey {
    pub at: DateTime<Utc>,
    pub tables: Vec<TableHealth>,
    pub indexes: Vec<IndexHealth>,
    /// The slowest statements by average time (called 10 times or more), when `pg_stat_statements`
    /// is installed in this database; `None` when it isn't.
    pub statements: Option<Vec<StatementHealth>>,
    /// Since when index scans are counted (the statistics' last reset, else the server's start).
    pub counted_since: Option<DateTime<Utc>>,
    /// The server's major version (18).
    pub server_major: i32,
    /// The whole database's size.
    pub database_bytes: i64,
    /// An index is being built or rebuilt in this database now (`pg_stat_progress_create_index`):
    /// ours, or a DBA's. Its half-built copy looks like a leftover, so none is dropped meanwhile.
    pub index_build_running: bool,
}

/// A row of `database_maintenance`: a task found needed and not done yet.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MaintenanceTask {
    /// `"<action> <target>"`.
    pub task: String,
    /// `vacuum`, `analyze`, `compact`, `reindex` or `drop-leftover`.
    pub action: String,
    /// The table or index.
    pub target: String,
    /// Why it's needed, in words.
    pub why: String,
    pub first_needed: DateTime<Utc>,
    pub tries: i32,
    pub last_tried: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
}

/// A task as found needed now (`Store::maintenance_needed`).
#[derive(Debug, Clone)]
pub struct Needed {
    pub action: &'static str,
    pub target: String,
    pub why: String,
}

impl Needed {
    pub fn task(&self) -> String {
        format!("{} {}", self.action, self.target)
    }
}

/// A table name for a statement: quoted as an identifier (names come from the catalog, but a
/// foreign table someone made can be called anything).
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// What Ductus's migrations make, by name: the tables (their partitions belong to them) and the
/// indexes (`CREATE [UNIQUE] INDEX [CONCURRENTLY] [IF NOT EXISTS] name`), read from the migrations
/// themselves. The survey covers only these tables (a demo's or a DBA's tables in the same schema
/// aren't the engine's to judge), and an index behind a constraint counts as ours too.
#[derive(Debug, Clone, Default)]
pub struct Ours {
    pub tables: BTreeSet<String>,
    pub indexes: BTreeSet<String>,
}

impl Ours {
    pub fn from_migrations() -> Self {
        let mut ours = Self::default();
        for m in crate::migrations::migrator().iter() {
            ours.tables.extend(created(m.sql.as_str(), "TABLE"));
            ours.indexes.extend(created(m.sql.as_str(), "INDEX"));
        }
        ours
    }
}

/// The names after `CREATE [UNIQUE] <what>` (and its `CONCURRENTLY`, `IF NOT EXISTS`), plain
/// identifiers only (`format('CREATE TABLE %I …')` inside a function names none).
fn created(sql: &str, what: &str) -> Vec<String> {
    let words: Vec<String> = sql
        .split(|c: char| c.is_whitespace() || c == '(' || c == ';')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if !w.eq_ignore_ascii_case(what) || i == 0 {
            continue;
        }
        let before = words[i - 1].to_ascii_uppercase();
        let created =
            before == "CREATE" || (before == "UNIQUE" && i >= 2 && words[i - 2].eq_ignore_ascii_case("CREATE"));
        if !created {
            continue;
        }
        let mut rest = words[i + 1..].iter().map(|w| w.trim_matches('"'));
        let mut next = rest.next();
        while let Some(n) = next {
            let upper = n.to_ascii_uppercase();
            if ["CONCURRENTLY", "IF", "NOT", "EXISTS", "ONLY"].contains(&upper.as_str()) {
                next = rest.next();
                continue;
            }
            // `CREATE INDEX ON t (…)`: unnamed, Postgres names it (none of ours).
            if upper != "ON" && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                out.push(n.to_string());
            }
            break;
        }
    }
    out
}

/// A row of the index query, before partitions are added up.
#[derive(sqlx::FromRow)]
struct IndexRow {
    name: String,
    root: String,
    table_name: String,
    bytes: i64,
    scans: i64,
    valid: bool,
    is_unique: bool,
    constraint_backed: bool,
}

const TABLES: &str = "
WITH s AS (
    SELECT current_setting('autovacuum_vacuum_threshold')::float8 AS vt,
           current_setting('autovacuum_vacuum_scale_factor')::float8 AS vs,
           current_setting('autovacuum_analyze_threshold')::float8 AS at,
           current_setting('autovacuum_analyze_scale_factor')::float8 AS as_
), t AS (
    SELECT c.oid, c.relname::text AS name,
           coalesce(pg_partition_root(c.oid), c.oid)::regclass::text AS family,
           pg_total_relation_size(c.oid) AS bytes, pg_relation_size(c.oid) AS heap_bytes,
           c.reltuples::float8 AS reltuples, c.relpages::float8 AS relpages,
           coalesce(st.n_dead_tup, 0) AS dead_rows, coalesce(st.n_mod_since_analyze, 0) AS changed_since_analyze,
           st.n_live_tup::float8 AS live_now,
           -- The activity counters are current (a delete counts at once; reltuples, relpages and
           -- pg_stats wait for a vacuum or analyze), but a crash or a stats reset zeroes them: they're
           -- believed once a vacuum or analyze has counted the table since, or once they've seen at
           -- least as many inserts as it was last known to hold (all of its life, then). The one
           -- miss, a reset between a never-analyzed table's inserts, costs a compaction in the window.
           coalesce(st.last_vacuum IS NOT NULL OR st.last_autovacuum IS NOT NULL
                    OR st.last_analyze IS NOT NULL OR st.last_autoanalyze IS NOT NULL
                    OR (st.n_tup_ins > 0 AND st.n_tup_ins >= c.reltuples), false) AS counted,
           greatest(st.last_vacuum, st.last_autovacuum) AS last_vacuum,
           greatest(st.last_analyze, st.last_autoanalyze) AS last_analyze,
           (SELECT split_part(o, '=', 2) FROM unnest(c.reloptions) o WHERE o LIKE 'autovacuum_vacuum_threshold=%') AS o_vt,
           (SELECT split_part(o, '=', 2) FROM unnest(c.reloptions) o WHERE o LIKE 'autovacuum_vacuum_scale_factor=%') AS o_vs,
           (SELECT split_part(o, '=', 2) FROM unnest(c.reloptions) o WHERE o LIKE 'autovacuum_analyze_threshold=%') AS o_at,
           (SELECT split_part(o, '=', 2) FROM unnest(c.reloptions) o WHERE o LIKE 'autovacuum_analyze_scale_factor=%') AS o_as,
           coalesce('autovacuum_enabled=false' = ANY(c.reloptions) OR 'autovacuum_enabled=off' = ANY(c.reloptions), false) AS autovacuum_off,
           CASE WHEN c.relispartition THEN
               substring(pg_get_expr(c.relpartbound, c.oid) FROM 'TO \\(''([0-9][^'']*)''\\)')::timestamptz END AS ends,
           (SELECT sum(ps.avg_width)::float8 FROM pg_stats ps
             WHERE ps.schemaname = n.nspname AND ps.tablename = c.relname AND NOT ps.inherited) AS width,
           CASE WHEN c.relname ~ '^archive_segments_[0-9]{6}$' THEN
               (SELECT coalesce(sum(m.stored_bytes - m.cold_bytes), 0)::bigint FROM archive_months m
                 WHERE to_char(m.month, 'YYYYMM') = substring(c.relname FROM 18)) END AS kept_bytes
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_stat_user_tables st ON st.relid = c.oid
    WHERE n.nspname = current_schema() AND c.relkind = 'r'
)
SELECT t.name, t.family, coalesce(t.bytes, 0) AS bytes, coalesce(t.heap_bytes, 0) AS heap_bytes,
       CASE WHEN t.reltuples >= 0 THEN t.reltuples END AS rows,
       t.dead_rows, t.changed_since_analyze, t.last_vacuum, t.last_analyze,
       coalesce(t.o_vt::float8, s.vt) + coalesce(t.o_vs::float8, s.vs) * greatest(t.reltuples, 0) AS vacuum_trigger,
       coalesce(t.o_at::float8, s.at) + coalesce(t.o_as::float8, s.as_) * greatest(t.reltuples, 0) AS analyze_trigger,
       t.autovacuum_off, t.ends, t.kept_bytes,
       -- A row takes its columns' widths, a 24-byte header and a 4-byte pointer; a page holds
       -- 8,168 bytes of them. What the pages hold beyond that is free (dead rows, emptied space).
       -- Never analyzed (no widths), the dead rows' share of all rows stands in.
       CASE WHEN t.pages > 0 AND t.live IS NOT NULL THEN
           CASE WHEN t.live = 0 THEN 1::float8
                WHEN t.width IS NOT NULL THEN greatest(0, 1 - ceil(t.live * (t.width + 28) / 8168) / t.pages)
                WHEN t.counted AND t.live_now + t.dead_rows > 0 THEN t.dead_rows / (t.live_now + t.dead_rows)
           END END AS free_share
FROM (SELECT t.*, t.heap_bytes::float8 / 8192 AS pages,
             CASE WHEN t.counted THEN t.live_now WHEN t.reltuples >= 0 THEN t.reltuples END AS live
      FROM t) t CROSS JOIN s
-- A size is NULL for a table dropped since the catalog was read (another engine's hourly drop,
-- an archive month): it's gone, so it isn't listed.
WHERE t.bytes IS NOT NULL AND t.heap_bytes IS NOT NULL
ORDER BY t.bytes DESC";

// The constraints' indexes are read once, as a set: an EXISTS per index scanned `pg_constraint`
// each time (325 indexes, 0.95 s on the dev database; 15 ms this way).
const INDEXES: &str = "
WITH k AS MATERIALIZED (SELECT conindid FROM pg_constraint WHERE conindid <> 0)
SELECT ic.relname::text AS name,
       coalesce(pg_partition_root(i.indexrelid), i.indexrelid)::regclass::text AS root,
       coalesce(pg_partition_root(t.oid), t.oid)::regclass::text AS table_name,
       coalesce(pg_relation_size(i.indexrelid), 0) AS bytes, coalesce(s.idx_scan, 0) AS scans,
       i.indisvalid AS valid, i.indisunique AS is_unique,
       (i.indexrelid IN (SELECT conindid FROM k)
        OR coalesce(pg_partition_root(i.indexrelid), i.indexrelid) IN (SELECT conindid FROM k)) AS constraint_backed
FROM pg_index i
JOIN pg_class ic ON ic.oid = i.indexrelid
JOIN pg_class t ON t.oid = i.indrelid
JOIN pg_namespace n ON n.oid = t.relnamespace
LEFT JOIN pg_stat_user_indexes s ON s.indexrelid = i.indexrelid
WHERE n.nspname = current_schema()
  AND pg_relation_size(i.indexrelid) IS NOT NULL -- not dropped since the catalog was read";

// Each invalid partitioned index's table's partitions that have no index of it.
// (with the index on its parent table it attaches to, and that one's definition).
const MISSING: &str = "
SELECT r.relname::text AS root, t.relname::text AS table_name, lc.relname::text AS leaf,
       pc.relname::text AS parent, pg_get_indexdef(pc.oid) AS definition
FROM pg_class r
JOIN pg_index ri ON ri.indexrelid = r.oid
JOIN pg_class t ON t.oid = ri.indrelid
CROSS JOIN LATERAL pg_partition_tree(ri.indrelid) l
JOIN pg_class lc ON lc.oid = l.relid
JOIN pg_inherits h ON h.inhrelid = l.relid
JOIN pg_partition_tree(r.oid) px ON true
JOIN pg_index pi ON pi.indexrelid = px.relid AND pi.indrelid = h.inhparent
JOIN pg_class pc ON pc.oid = px.relid
WHERE r.relkind = 'I' AND NOT r.relispartition AND NOT ri.indisvalid AND l.isleaf
  AND r.relnamespace = current_schema()::regnamespace
  AND NOT EXISTS (SELECT 1 FROM pg_partition_tree(r.oid) x JOIN pg_index xi ON xi.indexrelid = x.relid
                  WHERE x.isleaf AND xi.indrelid = l.relid)
ORDER BY 1, 3";

/// Read the catalog and the statistics views for the engine's tables and indexes (`ours`:
/// `Ours::from_migrations()`), on `conn` (the engine's pool, or doctor's own connection). Well under a
/// second on a database with years of partitions; nothing is scanned.
pub async fn survey(conn: &mut sqlx::PgConnection, ours: &Ours) -> Result<Survey> {
    let mut tables: Vec<TableHealth> =
        sqlx::query_as(TABLES).fetch_all(&mut *conn).await.context("reading the tables' statistics")?;
    tables.retain(|t| ours.tables.contains(t.family.trim_matches('"')));
    let mut rows: Vec<IndexRow> =
        sqlx::query_as(INDEXES).fetch_all(&mut *conn).await.context("reading the indexes' statistics")?;
    rows.retain(|r| ours.tables.contains(r.table_name.trim_matches('"')));
    let mut indexes: Vec<IndexHealth> = Vec::new();
    for r in rows {
        let name = r.root.trim_matches('"').to_string();
        let leftover = is_leftover(&name) || is_leftover(&r.name);
        match indexes.iter_mut().find(|i| i.name == name) {
            Some(i) => {
                i.bytes += r.bytes;
                i.scans += r.scans;
                i.valid &= r.valid;
                i.ours |= r.constraint_backed && !i.leftover;
                if !r.valid {
                    i.invalid_parts.push(r.name);
                }
            }
            None => indexes.push(IndexHealth {
                ours: !leftover && (r.constraint_backed || ours.indexes.contains(&name)),
                table: r.table_name.trim_matches('"').to_string(),
                bytes: r.bytes,
                scans: r.scans,
                valid: r.valid,
                unique: r.is_unique,
                leftover,
                invalid_parts: if r.valid { Vec::new() } else { vec![r.name] },
                missing: Vec::new(),
                name,
            }),
        }
    }
    // An invalid partitioned index of ours: which partitions don't have it yet (none, usually: the
    // query reads only invalid roots).
    let missing: Vec<(String, String, String, String, String)> =
        sqlx::query_as(MISSING).fetch_all(&mut *conn).await.context("reading which partitions lack an index")?;
    for (root, table, leaf, parent, definition) in missing {
        let (Some(i), Some(m)) = (
            indexes.iter_mut().find(|i| i.name == root),
            MissingIndex::new(&root, &table, &leaf, &parent, &definition),
        ) else {
            continue;
        };
        i.missing.push(m);
    }
    indexes.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    let (counted_since, server_major, database_bytes, reindex_running): (Option<DateTime<Utc>>, i32, i64, bool) =
        sqlx::query_as(
            "SELECT coalesce((SELECT stats_reset FROM pg_stat_database WHERE datname = current_database()),
                             pg_postmaster_start_time()),
                    current_setting('server_version_num')::int / 10000,
                    pg_database_size(current_database()),
                    EXISTS (SELECT 1 FROM pg_stat_progress_create_index WHERE datid =
                            (SELECT oid FROM pg_database WHERE datname = current_database()))",
        )
        .fetch_one(&mut *conn)
        .await
        .context("reading the database's size and version")?;
    Ok(Survey {
        at: Utc::now(),
        tables,
        indexes,
        statements: slowest_statements(conn).await?,
        counted_since,
        server_major,
        database_bytes,
        index_build_running: reindex_running,
    })
}

/// The 10 slowest statements on average (called 10 times or more) in this database, from
/// `pg_stat_statements` if it's installed here; `None` if it isn't (or can't be read).
async fn slowest_statements(conn: &mut sqlx::PgConnection) -> Result<Option<Vec<StatementHealth>>> {
    let installed: bool = sqlx::query_scalar("SELECT to_regclass('pg_stat_statements') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await
        .context("looking for pg_stat_statements")?;
    if !installed {
        return Ok(None);
    }
    // Installed but not loaded (`shared_preload_libraries`) fails to read: said as absent.
    let read = sqlx::query_as(
        "SELECT left(query, 2000) AS query, calls, mean_exec_time AS mean_ms, total_exec_time AS total_ms
         FROM pg_stat_statements
         WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) AND calls >= 10
         ORDER BY mean_exec_time DESC LIMIT 10",
    )
    .fetch_all(&mut *conn)
    .await;
    Ok(read.ok())
}

/// Every task in `database_maintenance`, oldest need first.
pub async fn tasks(conn: &mut sqlx::PgConnection) -> Result<Vec<MaintenanceTask>> {
    sqlx::query_as("SELECT * FROM database_maintenance ORDER BY first_needed, task")
        .fetch_all(conn)
        .await
        .context("reading the maintenance needed")
}

impl Store {
    /// `survey` on a connection of the engine's pool.
    pub async fn health_survey(&self, ours: &Ours) -> Result<Survey> {
        let mut conn = self.pool.acquire().await.context("connecting to read the database's health")?;
        survey(&mut conn, ours).await
    }

    /// Hold the maintenance lock for a run: `None` if another engine's run holds it. Released when
    /// the returned connection is (`MaintenanceLock::release`, or its drop closing it).
    pub async fn maintenance_lock(&self) -> Result<Option<MaintenanceLock>> {
        let mut conn = self.pool.acquire().await.context("connecting for the maintenance lock")?;
        let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(MAINTENANCE_LOCK)
            .fetch_one(&mut *conn)
            .await
            .context("taking the maintenance lock")?;
        Ok(taken.then_some(MaintenanceLock { conn: Some(conn) }))
    }

    /// `VACUUM (ANALYZE)` (or `VACUUM FULL` with `full`) of one table. Plain `VACUUM` blocks no read
    /// or write; `FULL` rewrites the table and holds it exclusively throughout, so it waits at most
    /// 2 s for its lock and then fails, rather than queueing every reader behind it.
    pub async fn vacuum(&self, table: &str, full: bool) -> Result<()> {
        let statement = if full {
            format!("VACUUM (FULL, ANALYZE) {}", ident(table))
        } else {
            format!("VACUUM (ANALYZE) {}", ident(table))
        };
        self.with_lock_timeout(&statement).await.with_context(|| format!("running {statement}"))
    }

    /// `ANALYZE` of one table.
    pub async fn analyze(&self, table: &str) -> Result<()> {
        let statement = format!("ANALYZE {}", ident(table));
        sqlx::query(sqlx::AssertSqlSafe(statement.clone()))
            .execute(&self.pool)
            .await
            .with_context(|| format!("running {statement}"))?;
        Ok(())
    }

    /// `REINDEX INDEX CONCURRENTLY` of one index (blocks no read or write; Postgres 14 and later
    /// for a partitioned index's partitions).
    pub async fn reindex(&self, index: &str) -> Result<()> {
        let statement = format!("REINDEX INDEX CONCURRENTLY {}", ident(index));
        self.with_lock_timeout(&statement).await.with_context(|| format!("running {statement}"))
    }

    /// `root`'s missing index on `partition`, if it's still missing (`None`: built meanwhile, or
    /// the partition dropped).
    pub async fn missing_index(&self, root: &str, partition: &str) -> Result<Option<MissingIndex>> {
        let rows: Vec<(String, String, String, String, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT * FROM ({MISSING}) m WHERE root = $1 AND leaf = $2")))
                .bind(root)
                .bind(partition)
                .fetch_all(&self.pool)
                .await
                .context("reading which partitions lack an index")?;
        Ok(rows
            .into_iter()
            .find_map(|(root, table, leaf, parent, def)| MissingIndex::new(&root, &table, &leaf, &parent, &def)))
    }

    /// Give a partition the index of ours it lacks (`MissingIndex`, from the survey: 1.3.4's
    /// search indexes on the partitions made before them). `CREATE INDEX CONCURRENTLY` holds up no
    /// read or write; one an earlier try left is attached if it's valid, dropped and built again if
    /// not.
    pub async fn build_partition_index(&self, m: &MissingIndex) -> Result<()> {
        let earlier: Option<bool> =
            sqlx::query_scalar("SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass($1)")
                .bind(ident(m.name()))
                .fetch_optional(&self.pool)
                .await
                .context("looking for an earlier try's index")?;
        if earlier == Some(false) {
            let statement = format!("DROP INDEX CONCURRENTLY IF EXISTS {}", ident(m.name()));
            self.with_lock_timeout(&statement).await.with_context(|| format!("running {statement}"))?;
        }
        if earlier != Some(true) {
            self.with_lock_timeout(&m.create).await.with_context(|| format!("running {}", m.create))?;
        }
        self.with_lock_timeout(&m.attach).await.with_context(|| format!("running {}", m.attach))
    }

    /// Drop the copy an interrupted `REINDEX CONCURRENTLY` left (never one of Ductus's indexes:
    /// the caller checks `IndexHealth::leftover`).
    pub async fn drop_leftover_index(&self, index: &str) -> Result<()> {
        let statement = format!("DROP INDEX CONCURRENTLY IF EXISTS {}", ident(index));
        self.with_lock_timeout(&statement).await.with_context(|| format!("running {statement}"))
    }

    /// Run one statement outside a transaction (`VACUUM`, `CONCURRENTLY`) on a connection with
    /// `lock_timeout` 2 s, set for the session and reset after, so the pool's next user doesn't get
    /// it (a reset that fails closes the connection instead).
    async fn with_lock_timeout(&self, statement: &str) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        sqlx::query("SET lock_timeout = '2s'").execute(&mut *conn).await?;
        let ran = sqlx::query(sqlx::AssertSqlSafe(statement.to_string())).execute(&mut *conn).await;
        if sqlx::query("RESET lock_timeout").execute(&mut *conn).await.is_err() {
            drop(conn.detach());
        }
        ran?;
        Ok(())
    }

    /// Bring `database_maintenance` in line with what's needed now: tasks new to it are added
    /// (first needed now), ones no longer needed are deleted, the rest keep their history (their
    /// `why` updated). Returns every row, oldest need first.
    pub async fn maintenance_needed(&self, needed: &[Needed]) -> Result<Vec<MaintenanceTask>> {
        let tasks: Vec<String> = needed.iter().map(Needed::task).collect();
        let actions: Vec<&str> = needed.iter().map(|n| n.action).collect();
        let targets: Vec<&str> = needed.iter().map(|n| n.target.as_str()).collect();
        let whys: Vec<&str> = needed.iter().map(|n| n.why.as_str()).collect();
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM database_maintenance WHERE task <> ALL($1)")
            .bind(&tasks)
            .execute(&mut *tx)
            .await
            .context("forgetting maintenance no longer needed")?;
        sqlx::query(
            "INSERT INTO database_maintenance (task, action, target, why)
             SELECT * FROM unnest($1::text[], $2::text[], $3::text[], $4::text[])
             ON CONFLICT (task) DO UPDATE SET why = excluded.why",
        )
        .bind(&tasks)
        .bind(&actions)
        .bind(&targets)
        .bind(&whys)
        .execute(&mut *tx)
        .await
        .context("recording the maintenance needed")?;
        tx.commit().await?;
        self.maintenance_tasks().await
    }

    /// Every task in `database_maintenance`, oldest need first.
    pub async fn maintenance_tasks(&self) -> Result<Vec<MaintenanceTask>> {
        let mut conn = self.pool.acquire().await?;
        tasks(&mut conn).await
    }

    /// A task was tried: done (its row deleted), or failed with `error` (counted).
    pub async fn maintenance_tried(&self, task: &str, error: Option<&str>) -> Result<()> {
        match error {
            None => sqlx::query("DELETE FROM database_maintenance WHERE task = $1").bind(task).execute(&self.pool).await,
            Some(e) => {
                sqlx::query(
                    "UPDATE database_maintenance SET tries = tries + 1, last_tried = now(), last_error = $2 WHERE task = $1",
                )
                .bind(task)
                .bind(e)
                .execute(&self.pool)
                .await
            }
        }
        .context("recording a maintenance task's outcome")?;
        Ok(())
    }
}

/// The copy an interrupted `REINDEX CONCURRENTLY` leaves: the index's name with `_ccnew` or
/// `_ccold` (and maybe a number) at the end.
fn is_leftover(name: &str) -> bool {
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    base.ends_with("_ccnew") || base.ends_with("_ccold")
}

/// The maintenance lock, held on its own connection for one run.
pub struct MaintenanceLock {
    conn: Option<sqlx::pool::PoolConnection<sqlx::Postgres>>,
}

impl MaintenanceLock {
    /// Let go of it (a connection that can't say so is closed, which lets go too).
    pub async fn release(mut self) {
        if let Some(mut conn) = self.conn.take()
            && sqlx::query("SELECT pg_advisory_unlock($1)").bind(MAINTENANCE_LOCK).execute(&mut *conn).await.is_err()
        {
            drop(conn.detach());
        }
    }
}

impl Drop for MaintenanceLock {
    fn drop(&mut self) {
        // Dropped without `release` (an error, the engine ending): the connection is closed rather
        // than returned to the pool still holding the lock.
        if let Some(conn) = self.conn.take() {
            drop(conn.detach());
        }
    }
}

#[cfg(test)]
mod missing_tests {
    use super::MissingIndex;

    #[test]
    fn a_missing_index_is_named_for_its_partition_and_defined_as_its_parent() {
        let m = MissingIndex::new(
            "messages_by_key",
            "messages",
            "messages_t7_20261225",
            "messages_t7_by_key",
            "CREATE INDEX messages_t7_by_key ON ONLY public.messages_t7 USING btree (ordering_key, received_at)",
        )
        .unwrap();
        assert_eq!(
            m.create,
            "CREATE INDEX CONCURRENTLY \"messages_t7_20261225_by_key\" ON \"messages_t7_20261225\" USING btree (ordering_key, received_at)"
        );
        assert_eq!(m.attach, "ALTER INDEX \"messages_t7_by_key\" ATTACH PARTITION \"messages_t7_20261225_by_key\"");
        assert_eq!(m.name(), "messages_t7_20261225_by_key");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_index_names_from_migrations() {
        let sql = "CREATE INDEX messages_pending ON messages (id) WHERE status = 0;
            CREATE UNIQUE INDEX IF NOT EXISTS \"users_name\" ON users(lower(name));
            create index concurrently deliveries_queue on deliveries (destination_id);
            CREATE INDEX ON t (x); -- unnamed
            DROP INDEX old_one; REINDEX INDEX foo;";
        assert_eq!(created(sql, "INDEX"), ["messages_pending", "users_name", "deliveries_queue"]);
    }

    #[test]
    fn every_migration_table_and_index_is_found() {
        let ours = Ours::from_migrations();
        for known in ["messages_pending", "deliveries_queue", "archive_index_by_key"] {
            assert!(ours.indexes.contains(known), "{known} not among {:?}", ours.indexes);
        }
        for known in ["messages", "deliveries", "audit_log", "archive_segments", "database_maintenance"] {
            assert!(ours.tables.contains(known), "{known} not among {:?}", ours.tables);
        }
        assert!(!ours.tables.iter().any(|t| t.contains('%')), "a function's format() isn't a table");
    }

    #[test]
    fn knows_a_reindex_leftover() {
        assert!(is_leftover("deliveries_queue_ccnew"));
        assert!(is_leftover("deliveries_queue_ccnew1"));
        assert!(is_leftover("messages_pending_ccold"));
        assert!(!is_leftover("deliveries_queue"));
    }

    #[test]
    fn quotes_identifiers() {
        assert_eq!(ident("messages_t7_20261225"), "\"messages_t7_20261225\"");
        assert_eq!(ident("we\"ird"), "\"we\"\"ird\"");
    }
}
