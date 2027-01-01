//! `ductus export` / `ductus import` (1.1.8): the database without its messages, table by table.
//!
//! Every table is either **moved** (`MOVED`, in the order an import writes them: a table comes
//! after the ones its foreign keys name) or **not moved** (`NOT_MOVED`, with why). A test fails
//! when a migration adds a table that's in neither, so each new table is decided once.
//!
//! Rows travel as `row_to_json`, with the columns the exporting database has (read from it, so a
//! database an older engine made exports with this binary), and are written back with
//! `json_populate_recordset` naming only those columns: a column added since takes its default.
//! An export reads everything in one `REPEATABLE READ` transaction, so its tables agree with each
//! other; an import writes everything in one transaction, so a database is imported whole or not
//! at all.

use crate::{Store, migrations};
use anyhow::{Context, Result, bail};

/// The tables an export carries, in the order an import writes them.
pub const MOVED: &[&str] = &[
    "users",
    "user_names",
    "user_settings",
    "api_tokens",
    "audit_log",
    "destinations",
    "destination_activity",
    "interface_activity",
    "key_pauses",
    "source_state",
    "dedupe_keys",
    "alert_state",
    "alert_events",
    "alert_deliveries",
    "doctor_runs",
    "code_files",
    "code_versions",
    "interface_sets",
    "deployments",
    "deployment_changes",
    "deployment_variables",
    "interface_versions",
    "docs_snapshot",
    "docs_history",
    "releases",
    "release_folders",
    "release_blobs",
    "release_checks",
    "release_places",
    "scheduled_deployments",
];

/// The tables an export leaves behind, and why (`ductus export --help` and the guide say the same).
pub const NOT_MOVED: &[(&str, &str)] = &[
    ("messages", "the messages stay in the old database (a dump and restore moves them)"),
    ("deliveries", "they go with their messages"),
    ("paused_deliveries", "deliveries a key pause holds go with their messages"),
    ("message_actions", "what people did to messages that stay behind (the audit log moves and says it too)"),
    ("link_streams", "a sending engine's stream starts again at its first connection"),
    ("link_received", "the link ids of messages that stay behind"),
    ("link_certificates", "what messages that stay behind were signed with"),
    ("api_sessions", "signed-in browsers: everyone signs in again"),
    ("engines", "the runs of engines on the old database"),
    ("interface_owners", "which running engine has which interface"),
    ("interface_applied", "the lanes of messages that stay behind"),
    ("lane_generations", "the lanes of messages that stay behind"),
    ("retention", "set from the configuration at the first start"),
    ("certificate_status", "probed again at the first start"),
];

/// The latest migration this binary carries: what an import brings a database to.
pub fn latest_schema() -> i64 {
    migrations::migrator().iter().map(|m| m.version).max().unwrap_or(0)
}

/// What waits for one destination: what a move would leave unsent.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Waiting {
    pub interface: String,
    pub destination: String,
    /// Pending or retrying.
    pub waiting: i64,
    /// Held by a pause of their key.
    pub held: i64,
    pub quarantined: i64,
}

/// A database's tables as an export reads them: in one snapshot, a page at a time.
pub struct Snapshot {
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
}

/// An import in progress: one transaction, committed by `finish`.
pub struct Import {
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    written: Vec<String>,
}

/// `"name"`, for a table or column name read from the database or the list above.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

impl Store {
    /// The latest migration this database has applied (0.9's last, 0040, counts as the 1.0
    /// baseline it equals); None for a database no engine has started on.
    pub async fn schema_version(&self) -> Result<Option<i64>> {
        let has: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
            .fetch_one(&self.pool)
            .await
            .context("reading the migrations applied")?;
        if !has {
            return Ok(None);
        }
        let last: Option<i64> = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&self.pool)
            .await
            .context("reading the migrations applied")?;
        Ok(last.map(|v| if v == migrations::SQUASHED { migrations::BASELINE } else { v }))
    }

    /// The tables of this database's schema (partitions left out: their parent stands for them).
    pub async fn table_names(&self) -> Result<Vec<String>> {
        sqlx::query_scalar(
            "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') AND NOT c.relispartition
               AND c.relname <> '_sqlx_migrations'
             ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await
        .context("listing the database's tables")
    }

    /// What waits, is held or sits quarantined, by destination. Each count reads its own partial
    /// index (`deliveries_queue`, `deliveries_quarantined`), and held ones come from
    /// `paused_deliveries`, so no partition is read whole.
    pub async fn waiting_deliveries(&self) -> Result<Vec<Waiting>> {
        sqlx::query_as(
            "WITH waiting AS (SELECT destination_id, count(*) AS n FROM deliveries WHERE status = 0 GROUP BY 1),
                  quarantined AS (SELECT destination_id, count(*) AS n FROM deliveries WHERE status = 3 GROUP BY 1),
                  held AS (SELECT destination_id, count(*) AS n FROM paused_deliveries GROUP BY 1)
             SELECT d.interface, d.name AS destination,
                    coalesce(w.n, 0) AS waiting, coalesce(h.n, 0) AS held, coalesce(q.n, 0) AS quarantined
             FROM destinations d
             LEFT JOIN waiting w ON w.destination_id = d.id
             LEFT JOIN quarantined q ON q.destination_id = d.id
             LEFT JOIN held h ON h.destination_id = d.id
             WHERE w.n IS NOT NULL OR q.n IS NOT NULL OR h.n IS NOT NULL
             ORDER BY 1, 2",
        )
        .fetch_all(&self.pool)
        .await
        .context("counting the deliveries not finished")
    }

    /// Start reading the database for an export: one read-only snapshot.
    pub async fn snapshot(&self) -> Result<Snapshot> {
        let mut tx = self.pool.begin().await.context("starting the export's transaction")?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .context("starting the export's snapshot")?;
        Ok(Snapshot { tx })
    }

    /// A new database's check before an import of an export at migration `upto`: None when it
    /// has none of Ductus's tables, or only empty ones no later than `upto` (what an import that
    /// failed leaves); else what it has.
    pub async fn not_new(&self, upto: i64) -> Result<Option<String>> {
        let tables = self.table_names().await?;
        if let Some(version) = self.schema_version().await? {
            if version > upto {
                return Ok(Some(format!("Ductus's tables at migration {version:04}, past the export's {upto:04}")));
            }
            let mut filled = Vec::new();
            for table in MOVED.iter().copied().chain(["messages"]).filter(|t| tables.iter().any(|h| h == t)) {
                let any: bool =
                    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {})", quoted(table))))
                        .fetch_one(&self.pool)
                        .await
                        .with_context(|| format!("reading {table}"))?;
                if any {
                    filled.push(table);
                }
            }
            return Ok(
                (!filled.is_empty()).then(|| format!("Ductus's tables with rows in them ({})", filled.join(", ")))
            );
        }
        let ours: Vec<&String> =
            tables.iter().filter(|t| MOVED.contains(&t.as_str()) || NOT_MOVED.iter().any(|(n, _)| n == t)).collect();
        Ok((!ours.is_empty()).then(|| {
            format!("tables named as Ductus's ({})", ours.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", "))
        }))
    }

    /// Apply this binary's migrations up to `version` (all of them with None), as a start would.
    pub async fn migrate_to(&self, version: Option<i64>) -> Result<()> {
        let mut migrator = migrations::migrator();
        if let Some(version) = version {
            migrator.migrations = migrator.migrations.iter().filter(|m| m.version <= version).cloned().collect();
        }
        migrations::run(&self.pool, &migrator).await
    }

    /// Start writing an import: one transaction, committed by `Import::finish`.
    pub async fn begin_import(&self) -> Result<Import> {
        let tx = self.pool.begin().await.context("starting the import's transaction")?;
        Ok(Import { tx, written: Vec::new() })
    }
}

impl Snapshot {
    /// A table's columns, in their order (generated ones left out: they can't be written).
    pub async fn columns(&mut self, table: &str) -> Result<Vec<String>> {
        columns(&mut self.tx, table).await
    }

    /// Every row of `table` as JSON text (its `columns` only), `page` rows at a time, each page
    /// given to `each` in turn. Returns how many there were.
    pub async fn rows(
        &mut self,
        table: &str,
        columns: &[String],
        page: usize,
        mut each: impl FnMut(&[String]) -> Result<()>,
    ) -> Result<u64> {
        let list = columns.iter().map(|c| quoted(c)).collect::<Vec<_>>().join(", ");
        let declare = format!(
            "DECLARE export_rows NO SCROLL CURSOR FOR SELECT row_to_json(t)::text FROM (SELECT {list} FROM {}) t",
            quoted(table)
        );
        sqlx::query(sqlx::AssertSqlSafe(declare))
            .execute(&mut *self.tx)
            .await
            .with_context(|| format!("reading {table}"))?;
        let fetch = format!("FETCH {page} FROM export_rows");
        let mut total = 0u64;
        loop {
            let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(fetch.clone()))
                .fetch_all(&mut *self.tx)
                .await
                .with_context(|| format!("reading {table}"))?;
            if rows.is_empty() {
                break;
            }
            total += rows.len() as u64;
            each(&rows)?;
        }
        sqlx::query("CLOSE export_rows").execute(&mut *self.tx).await.with_context(|| format!("reading {table}"))?;
        Ok(total)
    }
}

impl Import {
    /// Write `rows` (JSON objects, as `Snapshot::rows` gave them) into `table`, naming only
    /// `columns`. Ids are kept as they were (`OVERRIDING SYSTEM VALUE`).
    pub async fn insert(&mut self, table: &str, columns: &[String], rows: &[String]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        if !MOVED.contains(&table) {
            bail!("the export has a table `{table}` this version doesn't import (is it from a newer engine?)");
        }
        let here = self::columns(&mut self.tx, table).await?;
        if let Some(unknown) = columns.iter().find(|c| !here.contains(c)) {
            bail!("the export's `{table}` has a column `{unknown}` this database doesn't (is it from a newer engine?)");
        }
        let list = columns.iter().map(|c| quoted(c)).collect::<Vec<_>>().join(", ");
        let insert = format!(
            "INSERT INTO {table} ({list}) OVERRIDING SYSTEM VALUE SELECT {list} FROM json_populate_recordset(NULL::{table}, $1::json)",
            table = quoted(table)
        );
        let array = format!("[{}]", rows.join(","));
        sqlx::query(sqlx::AssertSqlSafe(insert))
            .bind(array)
            .execute(&mut *self.tx)
            .await
            .with_context(|| format!("writing {table}"))?;
        if self.written.last().map(String::as_str) != Some(table) {
            self.written.push(table.to_string());
        }
        Ok(())
    }

    /// Move each identity and serial column written past its largest id, and commit.
    pub async fn finish(mut self) -> Result<()> {
        for table in &self.written {
            let counters: Vec<String> = sqlx::query_scalar(
                "SELECT column_name::text FROM information_schema.columns
                 WHERE table_schema = current_schema() AND table_name = $1
                   AND (is_identity = 'YES' OR column_default LIKE 'nextval(%')",
            )
            .bind(table)
            .fetch_all(&mut *self.tx)
            .await
            .with_context(|| format!("reading {table}'s counters"))?;
            for column in counters {
                let set = format!(
                    "SELECT setval(pg_get_serial_sequence($1, $2), coalesce(max({c}), 1), max({c}) IS NOT NULL) FROM {t}",
                    c = quoted(&column),
                    t = quoted(table)
                );
                sqlx::query(sqlx::AssertSqlSafe(set))
                    .bind(quoted(table))
                    .bind(&column)
                    .execute(&mut *self.tx)
                    .await
                    .with_context(|| format!("moving {table}.{column}'s counter past the rows imported"))?;
            }
        }
        self.tx.commit().await.context("committing the import")
    }
}

/// A table's writable columns in their order.
async fn columns(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, table: &str) -> Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_schema = current_schema() AND table_name = $1 AND is_generated = 'NEVER'
         ORDER BY ordinal_position",
    )
    .bind(table)
    .fetch_all(&mut **tx)
    .await
    .with_context(|| format!("reading {table}'s columns"))
}
