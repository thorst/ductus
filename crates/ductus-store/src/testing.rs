//! Test hygiene (the `testing` feature: tests only, never in the binary). Accounts are disabled,
//! never deleted, in the product; tests delete the ones they make, or a long-lived development
//! database fills with them (386 by 2026-10-20, and the Users page renders every one).
//!
//! The same statements, for scripts: `forget_test_users` in `scripts/dev/db.sh`.

use anyhow::{Context, Result, bail};
use sqlx::PgPool;

use crate::Store;

/// What refers to `users` (by foreign key), cleared in this order, then the accounts. Actions keep
/// their row and the actor's name, as history; audit rows stay (`audit_log.user_id` has no key).
const FORGET: [&str; 6] = [
    "DELETE FROM api_sessions WHERE user_id IN (SELECT id FROM users WHERE username LIKE ANY($1))
        OR token_id IN (SELECT t.id FROM api_tokens t JOIN users u ON u.id = t.user_id WHERE u.username LIKE ANY($1))",
    "UPDATE message_actions SET user_id = NULL WHERE user_id IN (SELECT id FROM users WHERE username LIKE ANY($1))",
    "UPDATE message_actions SET token_id = NULL
        WHERE token_id IN (SELECT t.id FROM api_tokens t JOIN users u ON u.id = t.user_id WHERE u.username LIKE ANY($1))",
    "DELETE FROM api_tokens WHERE user_id IN (SELECT id FROM users WHERE username LIKE ANY($1))",
    "DELETE FROM user_settings WHERE user_id IN (SELECT id FROM users WHERE username LIKE ANY($1))",
    "DELETE FROM users WHERE username LIKE ANY($1)",
];

/// Delete test accounts and what refers to them, in one transaction. `patterns` are `LIKE`
/// patterns (a plain name matches itself), each starting with `test-user-`: nothing else is ever
/// deleted. Each also takes the accounts it named that a reused directory name moved aside
/// (`<name>#<id>`). Returns how many accounts went.
pub async fn forget_test_users(pool: &PgPool, patterns: &[String]) -> Result<u64> {
    if let Some(p) = patterns.iter().find(|p| !p.starts_with("test-user-")) {
        bail!("{p:?} isn't a test account's name: only test-user-* accounts are deleted");
    }
    let patterns: Vec<String> = patterns.iter().flat_map(|p| [p.clone(), format!("{p}#%")]).collect();
    let mut tx = pool.begin().await.context("forgetting test accounts")?;
    let mut gone = 0;
    for sql in FORGET {
        gone = sqlx::query(sql)
            .bind(&patterns)
            .execute(&mut *tx)
            .await
            .context("forgetting test accounts")?
            .rows_affected();
    }
    tx.commit().await.context("forgetting test accounts")?;
    Ok(gone)
}

impl Store {
    /// [`forget_test_users`] on this store's database.
    pub async fn forget_test_users(&self, patterns: &[String]) -> Result<u64> {
        forget_test_users(&self.pool, patterns).await
    }
}

/// A schema of one test's own, searched before `public`: tables made in it hide `public`'s of the
/// same name for connections through [`TestSchema::url`], so a test can show a command an older
/// database (a migration row removed, say) without changing what other tests share. The test ends
/// with [`TestSchema::forget`].
pub struct TestSchema {
    url: String,
    name: String,
    pool: PgPool,
}

impl TestSchema {
    pub async fn new(url: &str, prefix: &str) -> Result<Self> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let name = format!("test_{prefix}_{nanos}");
        let pool = PgPool::connect(&crate::tls::connect_url(url)).await.context("connecting for a test schema")?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE SCHEMA {name}"))).execute(&pool).await?;
        Ok(Self { url: url.to_string(), name, pool })
    }

    /// The schema's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The database URL with this schema first in the search path.
    pub fn url(&self) -> String {
        self.searching(&format!("{}%2Cpublic", self.name))
    }

    /// The database URL with only this schema in the search path: the database looks new.
    pub fn url_alone(&self) -> String {
        self.searching(&self.name)
    }

    fn searching(&self, path: &str) -> String {
        let join = if self.url.contains('?') { '&' } else { '?' };
        format!("{}{join}options=-c%20search_path%3D{path}", self.url)
    }

    /// Statements run with this schema first in the search path (several, separated by `;`).
    pub async fn run(&self, sql: &str) -> Result<()> {
        let sql = format!("SET search_path = {}, public; {sql}; RESET search_path", self.name);
        let mut conn = self.pool.acquire().await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *conn).await.context("running a test's statements")?;
        Ok(())
    }

    pub async fn forget(self) -> Result<()> {
        let drop = format!("DROP SCHEMA {} CASCADE", self.name);
        sqlx::raw_sql(sqlx::AssertSqlSafe(drop)).execute(&self.pool).await.context("dropping a test schema")?;
        Ok(())
    }
}

/// Run one statement on `url` (a schema made or dropped by name, say), on a connection of its own.
pub async fn execute(url: &str, sql: &str) -> Result<()> {
    let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect(&crate::tls::connect_url(url)).await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&pool).await.context("running a test's statement")?;
    pool.close().await;
    Ok(())
}

/// A connection to `url` that shows in `pg_stat_activity` as `application_name`, held until
/// dropped: what a running engine's lock connection looks like to `ductus bench`.
pub async fn connection_named(url: &str, application_name: &str) -> Result<sqlx::PgConnection> {
    use sqlx::Connection;
    let options: sqlx::postgres::PgConnectOptions = crate::tls::connect_url(url).parse()?;
    Ok(sqlx::PgConnection::connect_with(&options.application_name(application_name)).await?)
}

/// The accounts one test makes. Name each with [`TestUsers::name`]; an async test ends with
/// [`TestUsers::forget`]. Dropping the guard deletes them too: that's all a plain `#[test]` needs,
/// and what catches an async test that failed before `forget` (as best it can: see `Drop`).
pub struct TestUsers {
    url: String,
    names: std::sync::Mutex<Vec<String>>,
}

impl TestUsers {
    pub fn new(url: &str) -> Self {
        TestUsers { url: url.to_string(), names: Default::default() }
    }

    /// A new account name, `<prefix>-<process>-<n>` (unique per run; `prefix` starts with
    /// `test-user`), deleted with the guard.
    pub fn name(&self, prefix: &str) -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("{prefix}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        self.names.lock().unwrap().push(name.clone());
        name
    }

    /// Delete the accounts, with what refers to them. Call it at the end of the test, while its
    /// runtime runs: a refused change's ROLLBACK is sent from a task on that runtime, and until it
    /// is, the change's row locks stay (the last-admin guard's are on every admin).
    pub async fn forget(self) -> Result<u64> {
        let names = self.take();
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect(&self.url).await?;
        forget_test_users(&pool, &names).await
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.names.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// A throwaway Postgres with TLS (`scripts/dev/pgtls.sh`: its own CA and certificates, on
/// 127.0.0.1 and 127.0.0.2), stopped and deleted when dropped. `start` is None, with a note, when
/// the Postgres server binaries aren't installed, unless `DUCTUS_TEST_PGTLS=required` (CI), which
/// makes that a failure. Always None on Windows (the script is bash; `bash` there may be WSL's).
pub struct PgTls {
    pub dir: std::path::PathBuf,
    pub port: u16,
}

impl PgTls {
    fn script() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/dev/pgtls.sh")
    }

    pub fn start() -> Option<Self> {
        use std::time::{SystemTime, UNIX_EPOCH};
        if cfg!(windows) {
            eprintln!("(Postgres TLS tests skipped on Windows: scripts/dev/pgtls.sh is bash; Linux CI runs them)");
            return None;
        }
        let required = std::env::var("DUCTUS_TEST_PGTLS").as_deref() == Ok("required");
        // A free port is free only until someone else binds it (another test in this binary, say),
        // and Postgres then listens on 127.0.0.2 only: the script says so (3) and we pick another.
        for _ in 0..5 {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
            let dir = std::env::temp_dir().join(format!("ductus-pgtls.{}.{nanos}", std::process::id()));
            let port = std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
            let started = std::process::Command::new("bash")
                .arg(Self::script())
                .args(["start", dir.to_str()?, &port.to_string()])
                .status()
                .expect("running scripts/dev/pgtls.sh");
            match started.code() {
                Some(0) => return Some(Self { dir, port }),
                Some(3) => {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                Some(2) if !required => {
                    eprintln!("(Postgres TLS tests skipped: apt-get install postgresql)");
                    let _ = std::fs::remove_dir_all(&dir);
                    return None;
                }
                _ => panic!("the TLS Postgres didn't start (scripts/dev/pgtls.sh)"),
            }
        }
        panic!("the TLS Postgres found its port taken five times running (scripts/dev/pgtls.sh)")
    }

    /// A file it made (`ca.pem`, `other-ca.pem`, `client.pem`, `client.key`, ...).
    pub fn file(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }

    /// `postgres://ductus:ductus@<host>:<port>/ductus?<query>`.
    pub fn url(&self, host: &str, query: &str) -> String {
        format!("postgres://ductus:ductus@{host}:{}/ductus?{query}", self.port)
    }

    /// verify-full against its own CA.
    pub fn verified_url(&self) -> String {
        self.url("127.0.0.1", &format!("sslmode=verify-full&sslrootcert={}", self.file("ca.pem")))
    }
}

impl Drop for PgTls {
    fn drop(&mut self) {
        let _ = std::process::Command::new("bash").arg(Self::script()).arg("stop").arg(&self.dir).status();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A test that failed before `forget`. Drop can't await and can't block on the test's runtime (it
/// runs inside it), so a thread of its own deletes them. That blocks the test's runtime meanwhile:
/// a ROLLBACK it hasn't sent yet keeps its locks, so the delete gives up after `lock_timeout` and
/// names what it left rather than hang the test run.
impl Drop for TestUsers {
    fn drop(&mut self) {
        let names = self.take();
        if names.is_empty() {
            return;
        }
        let url = self.url.clone();
        let left = names.join(", ");
        let done = std::thread::spawn(move || -> Result<u64> {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            runtime.block_on(async {
                let options = url.parse::<sqlx::postgres::PgConnectOptions>()?.options([("lock_timeout", "5s")]);
                let pool = sqlx::postgres::PgPoolOptions::new().max_connections(1).connect_with(options).await?;
                forget_test_users(&pool, &names).await
            })
        })
        .join();
        match done {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("couldn't delete this test's accounts ({left}): {e:#}"),
            Err(_) => eprintln!("couldn't delete this test's accounts ({left}): the cleanup panicked"),
        }
    }
}

/// Make `interface`'s code versions look as an engine before 0.7.4.2 saved them: without which
/// files each part runs (`code_versions.parts`), as history then has to say it can't tell.
pub async fn forget_version_parts(store: &Store, interface: &str) -> Result<u64> {
    let done = sqlx::query("UPDATE code_versions SET parts = NULL WHERE interface = $1")
        .bind(interface)
        .execute(&store.pool)
        .await
        .context("forgetting the versions' parts")?;
    Ok(done.rows_affected())
}

/// Delete releases a test stored, with their checks (the same files give the same id at the next
/// run, which would find them "stored before"), and the releases engines composed from them
/// (0.7.5.3.2). Deployments naming them stay, as deployments do.
pub async fn forget_releases(store: &Store, ids: &[Vec<u8>]) -> Result<()> {
    let mut ids = ids.to_vec();
    let composed: Vec<Vec<u8>> = sqlx::query_scalar("SELECT id FROM releases WHERE composed_from = ANY($1)")
        .bind(&ids)
        .fetch_all(&store.pool)
        .await
        .context("finding the releases composed from the test's")?;
    ids.extend(composed);
    for statement in [
        "DELETE FROM release_checks WHERE release_id = ANY($1)",
        "DELETE FROM release_places WHERE release_id = ANY($1)",
        "DELETE FROM releases WHERE id = ANY($1)",
    ] {
        sqlx::query(statement).bind(&ids).execute(&store.pool).await.context("forgetting the test's releases")?;
    }
    Ok(())
}

/// Delete every release of `project` (a test's temporary folder name, so no one else's), with
/// what `forget_releases` deletes: what a test's drop guard calls, so a test that fails half-way
/// leaves none (they made a later demo's "nothing deployed yet" step fail).
pub async fn forget_project_releases(store: &Store, project: &str) -> Result<()> {
    let ids: Vec<Vec<u8>> = sqlx::query_scalar("SELECT id FROM releases WHERE project = $1")
        .bind(project)
        .fetch_all(&store.pool)
        .await
        .context("finding the test's releases")?;
    forget_releases(store, &ids).await
}

/// While it lives, the database refuses `interface`'s retention row (a trigger on `retention` for
/// that name only, so other tests' engines on the same database aren't touched): what a start
/// does when it can't apply the configured retention. Drop it with `allow`.
pub struct RefusedRetention {
    trigger: String,
}

impl RefusedRetention {
    pub async fn new(store: &Store, interface: &str) -> Result<Self> {
        if !interface.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            bail!("a test interface's name is letters, digits and `-`: {interface}");
        }
        let trigger = format!("test_refuse_{}", interface.replace('-', "_"));
        let statements = [
            "CREATE OR REPLACE FUNCTION ductus_test_refuse_retention() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'refused by a test'; END $$"
                .to_string(),
            format!(
                "CREATE TRIGGER {trigger} BEFORE INSERT OR UPDATE ON retention FOR EACH ROW
                 WHEN (NEW.interface = '{interface}') EXECUTE FUNCTION ductus_test_refuse_retention()"
            ),
        ];
        for s in statements {
            sqlx::query(sqlx::AssertSqlSafe(s)).execute(&store.pool).await.context("refusing a retention")?;
        }
        Ok(Self { trigger })
    }

    pub async fn allow(self, store: &Store) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(format!("DROP TRIGGER IF EXISTS {} ON retention", self.trigger)))
            .execute(&store.pool)
            .await
            .context("allowing a retention again")?;
        Ok(())
    }
}
