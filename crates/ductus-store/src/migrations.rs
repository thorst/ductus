//! The migrations this binary carries and what each does to a database, for `ductus upgrade
//! --check`: which ones a start would apply, which tables they work through and how big those are
//! now, and what the database says it has already (newer ones, edited ones, one that failed).
//!
//! **Every migration file starts with its header**:
//!
//! ```sql
//! -- Upgrade: adds `x` to every delivery (one line: what changes for the people running it).
//! -- Heavy: none
//! ```
//!
//! `Heavy:` names each existing table the migration works through row by row (an index built, a
//! column filled, rows copied) with what that does while it runs, one per line (`-- Heavy:
//! deliveries: builds an index; storing waits until it's built`), or says `none`. A test fails a
//! file without one.
//!
//! **1.0 squashed 0001-0040 into `0041_baseline`** (1.0.1). A new database is made by it; on a
//! database 0.9 brought to 0040 it's recorded, not run (`record_baseline`), since that database has
//! it all already; an older one is refused before anything changes: 1.0 upgrades from 0.9 only.
//! The files 0001-0040 are kept in `tests/before-1.0`, for the test that builds a database both
//! ways and compares them.

use super::Store;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;

/// The last migration of 0.9: a database there has everything `BASELINE` makes.
pub const SQUASHED: i64 = 40;
/// 0.9's whole schema in one migration (`0041_baseline.sql`).
pub const BASELINE: i64 = 41;

/// The migrator the engine runs at start.
pub(crate) fn migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("./migrations")
}

/// Apply `migrator`'s migrations (`Store::connect`): one that waited too long for a lock says what
/// to do (`refusal`); other failures as sqlx words them.
pub(crate) async fn run(pool: &sqlx::PgPool, migrator: &sqlx::migrate::Migrator) -> Result<()> {
    record_baseline(pool, migrator).await?;
    match migrator.run(pool).await {
        Ok(()) => Ok(()),
        Err(e) => match refusal(&e) {
            Some(why) => bail!("{why}"),
            None => Err(e).context("running migrations"),
        },
    }
}

/// Before the migrations run: on a database at 0040 (0.9's last), record `BASELINE` as applied
/// without running it (the database has all it makes); refuse one older than that, before
/// anything changes. A new database, and one past the baseline already, are left to the migrator.
/// Two engines starting at once both try to record it: one row is kept.
async fn record_baseline(pool: &sqlx::PgPool, migrator: &sqlx::migrate::Migrator) -> Result<()> {
    let Some(baseline) = migrator.iter().find(|m| m.version == BASELINE) else { return Ok(()) };
    let has_table: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await
        .context("reading the migrations applied")?;
    if !has_table {
        return Ok(());
    }
    let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
        .fetch_all(pool)
        .await
        .context("reading the migrations applied")?;
    match squashed_state(&applied) {
        Squashed::New | Squashed::Past => Ok(()),
        Squashed::AtLast => {
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES ($1, $2, true, $3, 0) ON CONFLICT (version) DO NOTHING",
            )
            .bind(baseline.version)
            .bind(baseline.description.as_ref())
            .bind(baseline.checksum.as_ref())
            .execute(pool)
            .await
            .context("recording the baseline (0041) on a database 0.9 made")?;
            tracing::info!(
                "migration 0041 (the baseline) recorded: this database has its schema from 0.9's migrations"
            );
            Ok(())
        }
        Squashed::Before(last) => bail!("{}", too_old(last)),
    }
}

/// Where a database stands against the squash, from the versions it has applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Squashed {
    /// Nothing applied: the baseline makes it.
    New,
    /// At 0040, without the baseline: it's recorded, not run.
    AtLast,
    /// The baseline is applied (made by it, or recorded).
    Past,
    /// Older than 0.9's last migration (the one it's at): refused.
    Before(i64),
}

pub fn squashed_state(applied: &[i64]) -> Squashed {
    match applied.iter().max() {
        None => Squashed::New,
        Some(_) if applied.contains(&BASELINE) => Squashed::Past,
        Some(_) if applied.contains(&SQUASHED) => Squashed::AtLast,
        Some(&last) => Squashed::Before(last),
    }
}

/// What a start says to a database older than 0.9's last migration.
pub fn too_old(last: i64) -> String {
    format!(
        "this database was last migrated by a version before 0.9 (its last migration is {last:04}; 0.9's is \
         {SQUASHED:04}), and 1.0 upgrades from 0.9 only. Nothing was changed. Install 0.9 and start it once (it \
         brings the database to {SQUASHED:04}), then install this version (docs/upgrade.md, \"Required stops\")"
    )
}

/// A migration that gave up waiting for a table's lock (`lock_timeout`, 0027 on), or that a
/// deadlock ended, in words: what holds it and what to do. None for any other failure.
pub(crate) fn refusal(e: &sqlx::migrate::MigrateError) -> Option<String> {
    let sqlx::migrate::MigrateError::ExecuteMigration(sqlx::Error::Database(db), version) = e else { return None };
    let what = match db.code().as_deref() {
        Some("55P03") => "waited 2 s for a table's lock and gave up",
        Some("40P01") => "was ended by a deadlock with a statement that held a table it needed",
        _ => return None,
    };
    Some(format!(
        "migration {version:04} {what}: something holds the table (a long query, a report, a psql session left in a \
         transaction). Nothing was changed, and senders waited at most those 2 s. See what holds it with \
         `SELECT pid, now() - xact_start AS open_for, state, query FROM pg_stat_activity WHERE datname = current_database() \
         AND xact_start < now() - interval '2 seconds'`, let it finish (or end it with `SELECT pg_cancel_backend(<pid>)`), \
         then start again"
    ))
}

/// A table a migration works through row by row, and what that does while it runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Heavy {
    pub table: String,
    pub how: String,
}

/// A migration this binary carries.
#[derive(Debug, Clone)]
pub struct Migration {
    pub version: i64,
    /// From the file name (`0023_engines.sql` → `engines`), as `_sqlx_migrations` records it.
    pub description: String,
    /// What it does, from its header.
    pub what: String,
    pub heavy: Vec<Heavy>,
    pub checksum: Vec<u8>,
}

/// A migration as `_sqlx_migrations` records it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Applied {
    pub version: i64,
    pub description: String,
    /// False: it failed part-way without a transaction to undo it; every start refuses until
    /// someone looks.
    pub success: bool,
    pub checksum: Vec<u8>,
}

/// This binary's migrations against a database's.
#[derive(Debug, Default)]
pub struct Plan {
    /// What a start of this binary would apply, in order.
    pub pending: Vec<Migration>,
    /// Applied by a newer version than this one (fine: they only add).
    pub newer: Vec<Applied>,
    /// Applied, but the file this binary carries has other text: a start refuses.
    pub edited: Vec<Applied>,
    /// Failed part-way: a start refuses.
    pub failed: Vec<Applied>,
    /// The database has no migrations table yet: a new database.
    pub new_database: bool,
    /// Where it stands against the squash: at 0040, the baseline is recorded rather than run
    /// (and isn't in `pending`); before it, a start refuses.
    pub squashed: Option<Squashed>,
}

/// Every migration this binary carries, oldest first, with what it does.
pub fn embedded() -> Result<Vec<Migration>> {
    migrator()
        .iter()
        .map(|m| {
            let (what, heavy) =
                header(m.sql.as_str()).with_context(|| format!("migration {:04}_{}", m.version, m.description))?;
            Ok(Migration {
                version: m.version,
                description: m.description.to_string(),
                what,
                heavy,
                checksum: m.checksum.to_vec(),
            })
        })
        .collect()
}

/// A migration file's header: `-- Upgrade: ...` on the first line, then one or more `-- Heavy:`.
pub fn header(sql: &str) -> Result<(String, Vec<Heavy>)> {
    const HELP: &str = "start the file with `-- Upgrade: <what it does>` and then `-- Heavy: none` or one \
                        `-- Heavy: <table>: <what it does while it runs>` per table it works through";
    let mut lines = sql.lines().map(str::trim_end);
    let what = lines
        .next()
        .and_then(|l| l.strip_prefix("-- Upgrade:"))
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .with_context(|| format!("no `-- Upgrade:` line first: {HELP}"))?;
    let mut heavy = Vec::new();
    let mut none = false;
    for line in lines.map_while(|l| l.strip_prefix("-- Heavy:")).map(str::trim) {
        if line == "none" {
            none = true;
            continue;
        }
        let Some((table, how)) = line.split_once(':').map(|(t, h)| (t.trim(), h.trim())) else {
            bail!("`-- Heavy: {line}` names no table: write `-- Heavy: <table>: <what it does while it runs>`");
        };
        if table.is_empty() || how.is_empty() || table.contains(char::is_whitespace) {
            bail!("`-- Heavy: {line}`: write `-- Heavy: <table>: <what it does while it runs>`");
        }
        heavy.push(Heavy { table: table.to_string(), how: how.to_string() });
    }
    match (none, heavy.is_empty()) {
        (false, true) => bail!("no `-- Heavy:` line after `-- Upgrade:`: {HELP}"),
        (true, false) => bail!("`-- Heavy: none` and a table both: keep one"),
        _ => Ok((what.to_string(), heavy)),
    }
}

/// Compare what this binary carries with what a database has applied.
pub fn plan(embedded: Vec<Migration>, applied: Option<Vec<Applied>>) -> Plan {
    let Some(applied) = applied else {
        return Plan { pending: embedded, new_database: true, ..Plan::default() };
    };
    let ours: BTreeMap<i64, &Migration> = embedded.iter().map(|m| (m.version, m)).collect();
    let mut plan = Plan::default();
    let mut done: std::collections::BTreeSet<i64> = applied.iter().map(|a| a.version).collect();
    // 0001-0040 are the baseline's now: neither newer nor pending.
    let squash = ours.contains_key(&BASELINE);
    if squash {
        let succeeded: Vec<i64> = applied.iter().filter(|a| a.success).map(|a| a.version).collect();
        let state = squashed_state(&succeeded);
        if state == Squashed::AtLast {
            done.insert(BASELINE);
        }
        plan.squashed = Some(state);
    }
    for a in &applied {
        match ours.get(&a.version) {
            None if squash && a.version <= SQUASHED => {}
            None => plan.newer.push(a.clone()),
            Some(_) if !a.success => plan.failed.push(a.clone()),
            Some(m) if m.checksum != a.checksum => plan.edited.push(a.clone()),
            Some(_) => {}
        }
    }
    plan.pending = match plan.squashed {
        // A start refuses: nothing would be applied.
        Some(Squashed::Before(_)) => Vec::new(),
        _ => embedded.into_iter().filter(|m| !done.contains(&m.version)).collect(),
    };
    plan
}

impl Store {
    /// What `_sqlx_migrations` records, oldest first; None when the table doesn't exist (a new
    /// database).
    pub async fn applied_migrations(&self) -> Result<Option<Vec<Applied>>> {
        if !self.has_table("_sqlx_migrations").await? {
            return Ok(None);
        }
        let rows =
            sqlx::query_as("SELECT version, description, success, checksum FROM _sqlx_migrations ORDER BY version")
                .fetch_all(&self.pool)
                .await
                .context("reading the migrations applied")?;
        Ok(Some(rows))
    }

    /// A table's size on disk with its indexes, partitions included; None when it doesn't exist.
    pub async fn table_bytes(&self, table: &str) -> Result<Option<i64>> {
        sqlx::query_scalar(
            "SELECT CASE WHEN to_regclass($1) IS NOT NULL
                    THEN (SELECT coalesce(sum(pg_total_relation_size(relid)), 0)::bigint
                          FROM pg_partition_tree(to_regclass($1))) END",
        )
        .bind(table)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("reading the size of {table}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_migration_says_what_it_does() {
        // A new migration file without its header fails here, naming the file and what to write.
        let all = embedded().unwrap();
        for m in &all {
            assert!(!m.what.is_empty(), "{}", m.version);
        }
        // The baseline comes first: every database is made by it, or has its schema from 0.9's.
        assert_eq!(all.first().map(|m| m.version), Some(BASELINE));
    }

    #[test]
    fn where_a_database_stands_against_the_squash() {
        assert_eq!(squashed_state(&[]), Squashed::New);
        assert_eq!(squashed_state(&(1..=40).collect::<Vec<_>>()), Squashed::AtLast);
        assert_eq!(squashed_state(&[41]), Squashed::Past);
        assert_eq!(squashed_state(&[1, 2, 40, 41, 42]), Squashed::Past);
        assert_eq!(squashed_state(&(1..=33).collect::<Vec<_>>()), Squashed::Before(33));
        let says = too_old(33);
        assert!(says.contains("0033") && says.contains("Install 0.9 and start it once"), "{says}");

        // upgrade --check: 0001-0040 are the baseline's, recorded rather than run at 0040.
        let ours = || vec![migration(41, 41), migration(42, 42)];
        let at_40: Vec<Applied> = (1..=40).map(|v| applied(v, 0, true)).collect();
        let p = plan(ours(), Some(at_40));
        assert_eq!(p.squashed, Some(Squashed::AtLast));
        assert_eq!(p.pending.iter().map(|m| m.version).collect::<Vec<_>>(), [42]);
        assert!(p.newer.is_empty(), "{:?}", p.newer);
        let p = plan(ours(), Some((1..=30).map(|v| applied(v, 0, true)).collect()));
        assert_eq!(p.squashed, Some(Squashed::Before(30)));
        assert!(p.pending.is_empty());
        let p = plan(ours(), None);
        assert!(p.new_database && p.pending.len() == 2);
    }

    #[test]
    fn headers_are_read_and_wrong_ones_say_what_to_write() {
        let (what, heavy) = header("-- Upgrade: adds an index\n-- Heavy: none\n\nCREATE TABLE x ();").unwrap();
        assert_eq!((what.as_str(), heavy.len()), ("adds an index", 0));

        let sql = "-- Upgrade: queue order\n-- Heavy: deliveries: builds an index; storing waits\n\
                   -- Heavy: messages: fills a column\n-- More about it.\n";
        let (_, heavy) = header(sql).unwrap();
        assert_eq!(
            heavy,
            [
                Heavy { table: "deliveries".into(), how: "builds an index; storing waits".into() },
                Heavy { table: "messages".into(), how: "fills a column".into() },
            ]
        );

        for (sql, says) in [
            ("-- Indexes for the queue.\nCREATE INDEX ...", "no `-- Upgrade:` line first"),
            ("-- Upgrade: x\nCREATE INDEX ...", "no `-- Heavy:` line"),
            ("-- Upgrade: x\n-- Heavy: deliveries\n", "names no table"),
            ("-- Upgrade: x\n-- Heavy: the big table: slow\n", "write `-- Heavy: <table>"),
            ("-- Upgrade: x\n-- Heavy: none\n-- Heavy: messages: copies it\n", "keep one"),
        ] {
            let error = format!("{:#}", header(sql).unwrap_err());
            assert!(error.contains(says), "{sql:?}: {error}");
        }
    }

    /// A migration behind a query holding `deliveries` gives up after its 2 s (`SET LOCAL
    /// lock_timeout`, as 0027 did, inside sqlx's transaction), changes nothing and says what to do;
    /// once the query ends it applies. In a schema of its own, so the shared test database is left
    /// alone.
    #[tokio::test]
    async fn a_migration_behind_a_long_query_gives_up_after_2_s_and_says_why() {
        use sqlx::SqlSafeStr;
        let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let schema = format!("test_migrate_{}_{nanos}", std::process::id());
        let admin = sqlx::PgPool::connect(&url).await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&admin).await.unwrap();
        let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let options = options.options([("search_path", schema.as_str())]);
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(2).connect_with(options).await.unwrap();
        let adding = sqlx::migrate::Migration::new(
            43,
            "test_column".into(),
            sqlx::migrate::MigrationType::Simple,
            "SET LOCAL lock_timeout = '2s'; ALTER TABLE deliveries ADD COLUMN test_column text;".into_sql_str(),
            false,
        );
        // Without the advisory lock: it would hold up every other test's start for those seconds.
        let with = |more: bool| sqlx::migrate::Migrator {
            migrations: migrator()
                .migrations
                .iter()
                .filter(|m| m.version == BASELINE)
                .cloned()
                .chain(more.then(|| adding.clone()))
                .collect(),
            locking: false,
            ..migrator()
        };
        run(&pool, &with(false)).await.unwrap();

        let mut reader = pool.begin().await.unwrap();
        sqlx::query("SELECT count(*) FROM deliveries").execute(&mut *reader).await.unwrap();
        let started = std::time::Instant::now();
        let e = format!("{:#}", run(&pool, &with(true)).await.unwrap_err());
        let waited = started.elapsed();
        assert!(e.contains("migration 0043 waited 2 s for a table's lock and gave up"), "{e}");
        assert!(e.contains("pg_stat_activity") && e.contains("Nothing was changed"), "{e}");
        assert!(waited >= std::time::Duration::from_millis(1900), "{waited:?}");
        assert!(waited < std::time::Duration::from_secs(4), "{waited:?}");
        let column = "SELECT count(*) FROM information_schema.columns
                      WHERE table_schema = $1 AND table_name = 'deliveries' AND column_name = 'test_column'";
        let count: i64 = sqlx::query_scalar(column).bind(&schema).fetch_one(&admin).await.unwrap();
        assert_eq!(count, 0, "nothing changed");

        reader.rollback().await.unwrap();
        run(&pool, &with(true)).await.unwrap();
        let count: i64 = sqlx::query_scalar(column).bind(&schema).fetch_one(&admin).await.unwrap();
        assert_eq!(count, 1);
        pool.close().await;
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE"))).execute(&admin).await.unwrap();
    }

    fn migration(version: i64, checksum: u8) -> Migration {
        Migration {
            version,
            description: format!("m{version}"),
            what: String::new(),
            heavy: Vec::new(),
            checksum: vec![checksum],
        }
    }

    fn applied(version: i64, checksum: u8, success: bool) -> Applied {
        Applied { version, description: format!("m{version}"), success, checksum: vec![checksum] }
    }

    #[test]
    fn a_plan_compares_versions_and_checksums() {
        let ours = || vec![migration(1, 1), migration(2, 2), migration(3, 3)];

        let new = plan(ours(), None);
        assert!(new.new_database);
        assert_eq!(new.pending.len(), 3);

        let behind = plan(ours(), Some(vec![applied(1, 1, true)]));
        assert_eq!(behind.pending.iter().map(|m| m.version).collect::<Vec<_>>(), [2, 3]);
        assert!(behind.newer.is_empty() && behind.edited.is_empty() && behind.failed.is_empty());

        let odd = plan(
            ours(),
            Some(vec![applied(1, 9, true), applied(2, 2, false), applied(3, 3, true), applied(4, 4, true)]),
        );
        assert!(odd.pending.is_empty() && !odd.new_database);
        assert_eq!(odd.edited.iter().map(|a| a.version).collect::<Vec<_>>(), [1]);
        assert_eq!(odd.failed.iter().map(|a| a.version).collect::<Vec<_>>(), [2]);
        assert_eq!(odd.newer.iter().map(|a| a.version).collect::<Vec<_>>(), [4]);
    }
}
