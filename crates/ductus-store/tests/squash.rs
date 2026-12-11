//! 1.0 squashed migrations 0001-0040 into 0041_baseline (1.0.1). A database made by it and one
//! 0.9 brought to 0040, then started by 1.0, must be the same database: every table, column,
//! constraint, index, partition, function and trigger. 0001-0040 are kept in `tests/before-1.0`
//! for this. Skipped unless DUCTUS_TEST_DATABASE_URL is set.

use ductus_store::{Store, testing::TestSchema};
use sqlx::PgPool;

/// What a schema holds, one line per thing, with the schema's name taken out of definitions. The
/// day partitions are left out: each start makes them for the days around today, so they depend
/// on when a database was made, not how.
async fn shape(pool: &PgPool, schema: &str) -> Vec<String> {
    const QUERIES: [&str; 8] = [
        // Columns in their order (a dropped column leaves a gap in attnum: the order is what counts).
        "SELECT 'column ' || table_name || ' ' ||
                row_number() OVER (PARTITION BY table_name ORDER BY ordinal_position) || ' ' || column_name || ' ' ||
                data_type || ' ' || is_nullable || ' ' || coalesce(column_default, '-') || ' ' || is_identity
         FROM information_schema.columns WHERE table_schema = $1",
        "SELECT 'constraint ' || c.relname || ' ' || k.conname || ' ' || pg_get_constraintdef(k.oid)
         FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1",
        "SELECT 'index ' || indexname || ' ' || indexdef FROM pg_indexes WHERE schemaname = $1",
        "SELECT 'function ' || p.proname || '(' || pg_get_function_identity_arguments(p.oid) || ') ' ||
                pg_get_functiondef(p.oid)
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1",
        "SELECT 'trigger ' || c.relname || ' ' || pg_get_triggerdef(t.oid)
         FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1 AND NOT t.tgisinternal",
        "SELECT 'relation ' || c.relname || ' ' || c.relkind::text || ' ' || coalesce(pg_get_partkeydef(c.oid), '-') || ' ' ||
                coalesce(pg_get_expr(c.relpartbound, c.oid), '-')
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind <> 'i'",
        "SELECT 'sequence ' || sequencename || ' ' || data_type || ' ' || start_value || ' ' || increment_by
         FROM pg_sequences WHERE schemaname = $1",
        "SELECT 'view ' || viewname || ' ' || definition FROM pg_views WHERE schemaname = $1",
    ];
    let mut lines = Vec::new();
    for q in QUERIES {
        let rows: Vec<String> = sqlx::query_scalar(q).bind(schema).fetch_all(pool).await.unwrap();
        lines.extend(
            rows.into_iter().map(|l| l.replace(&format!("{schema}."), "")).filter(|l| !names_a_day_partition(l)),
        );
    }
    lines.sort();
    lines
}

/// Whether a line names a day partition (`messages_t7_20261210`, `deliveries_held_202612`) or
/// one of their indexes: `_t<digits>_<8 digits>` or `_held_<6 digits>` (no regex crate for one
/// pattern).
fn names_a_day_partition(line: &str) -> bool {
    let b = line.as_bytes();
    let digits = |from: usize, n: usize| b.len() >= from + n && b[from..from + n].iter().all(u8::is_ascii_digit);
    (0..b.len()).any(|i| {
        if b[i..].starts_with(b"_held_") {
            return digits(i + 6, 6);
        }
        if b[i..].starts_with(b"_t") {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            return j > i + 2 && j < b.len() && b[j] == b'_' && digits(j + 1, 8);
        }
        false
    })
}

/// 0.9's migrations, 0001 to `up_to`, as 0.9 ran them.
async fn as_0_9(url: &str, up_to: i64) {
    let mut old = sqlx::migrate!("tests/before-1.0");
    old.migrations = old.migrations.iter().filter(|m| m.version <= up_to).cloned().collect::<Vec<_>>().into();
    old.set_locking(false);
    let pool = PgPool::connect(url).await.unwrap();
    old.run(&pool).await.unwrap();
    pool.close().await;
}

#[tokio::test]
async fn a_database_made_by_the_baseline_and_one_from_0_9_are_the_same() {
    let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let fresh = TestSchema::new(&url, "squash_fresh").await.unwrap();
    let upgraded = TestSchema::new(&url, "squash_upgraded").await.unwrap();

    // 0.9 brought this one to 0040, and a resend was audited under 0.9's name for it.
    as_0_9(&upgraded.url_alone(), 40).await;
    upgraded
        .run("INSERT INTO audit_log (actor_kind, actor_name, action) VALUES ('system', 'test', 'message.release')")
        .await
        .unwrap();

    let new_store = Store::connect(&fresh.url_alone(), 2).await.unwrap();
    let old_store = Store::connect(&upgraded.url_alone(), 2).await.unwrap();
    drop((new_store, old_store));

    let pool = PgPool::connect(&url).await.unwrap();
    let (a, b) = (shape(&pool, fresh.name()).await, shape(&pool, upgraded.name()).await);
    let only_new: Vec<&String> = a.iter().filter(|l| !b.contains(l)).collect();
    let only_upgraded: Vec<&String> = b.iter().filter(|l| !a.contains(l)).collect();
    assert!(
        only_new.is_empty() && only_upgraded.is_empty(),
        "made by the baseline only:\n{only_new:#?}\nfrom 0.9 only:\n{only_upgraded:#?}"
    );
    assert!(a.len() > 300, "the comparison saw the schema: {} lines", a.len());

    // The baseline was recorded on the upgraded one, not run; 0042 ran on both (and every later
    // one, which the shapes above compare).
    let versions = |schema: &str| {
        format!(
            "SELECT array_agg(version ORDER BY version) FROM {schema}._sqlx_migrations WHERE version BETWEEN 40 AND 42"
        )
    };
    let fresh_versions: Vec<i64> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(versions(fresh.name()))).fetch_one(&pool).await.unwrap();
    let upgraded_versions: Vec<i64> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(versions(upgraded.name()))).fetch_one(&pool).await.unwrap();
    assert_eq!(fresh_versions, [41, 42]);
    assert_eq!(upgraded_versions, [40, 41, 42]);
    let recorded: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT execution_time FROM {}._sqlx_migrations WHERE version = 41",
        upgraded.name()
    )))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded, 0, "recorded, not run");

    // 0042 renamed 0.9's audit action.
    let actions: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT action FROM {}.audit_log WHERE actor_name = 'test'",
        upgraded.name()
    )))
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(actions, ["message.resend"]);

    pool.close().await;
    fresh.forget().await.unwrap();
    upgraded.forget().await.unwrap();
}

/// A database older than 0.9's last migration is refused before anything changes, with what to do.
#[tokio::test]
async fn a_database_from_before_0_9_is_refused_and_left_as_it_was() {
    let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let old = TestSchema::new(&url, "squash_old").await.unwrap();
    as_0_9(&old.url_alone(), 33).await;

    let e = format!("{:#}", Store::connect(&old.url_alone(), 2).await.err().expect("refused"));
    assert!(e.contains("its last migration is 0033") && e.contains("Install 0.9 and start it once"), "{e}");

    let pool = PgPool::connect(&url).await.unwrap();
    let last: i64 =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT max(version) FROM {}._sqlx_migrations", old.name())))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(last, 33, "nothing changed");
    pool.close().await;
    old.forget().await.unwrap();
}
