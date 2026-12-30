//! Engines on this database and the interfaces each runs (migration 0023).
//!
//! **One owner per interface.** Each engine holds a session advisory lock for its whole life on
//! a connection of its own (`EngineLock`): Postgres frees it however the process ends, so whether
//! an engine is alive is whether its lock is held (`pg_locks`), with no heartbeat and no timeout
//! to wait out. Before an engine changes anything for its interfaces it claims them
//! (`Store::claim`): an interface with no owner, or whose owner's lock is gone, becomes its;
//! one owned by a live engine refuses the whole claim. Two engines with different interfaces may
//! share a database.
//!
//! **Lanes.** `interface_applied` keeps the end of the lanes each interface last ran with (for
//! older binaries; the lanes themselves are in `lane_generations`, the `lanes` module).

use super::Store;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection};
use std::time::Duration;

/// Whether the engine owning `e.lock_key` (an `engines` row aliased `e`) still holds its lock.
/// A bigint advisory lock shows in `pg_locks` as its high half in `classid` and its low half in
/// `objid` (keys are positive and below 2^62, so the high half never reaches the sign bit).
/// An owner row's engine (`e`) isn't a member of the cluster bound as `$3` (NULL: none): what a
/// claim counts as owned by someone else.
const NOT_MY_CLUSTER: &str = "NOT (e.cluster IS NOT NULL AND e.cluster IS NOT DISTINCT FROM $3)";

pub(crate) const ALIVE: &str = "EXISTS (SELECT 1 FROM pg_locks l
     WHERE l.locktype = 'advisory' AND l.granted AND l.objsubid = 1
       AND l.database = (SELECT oid FROM pg_database WHERE datname = current_database())
       AND ((l.classid::bigint << 32) | l.objid::bigint) = e.lock_key)";

/// The engine starting, as `engines` records it.
#[derive(Debug, Clone)]
pub struct NewEngine<'a> {
    pub instance: &'a str,
    pub host: &'a str,
    pub pid: u32,
    pub version: &'a str,
    pub environment: &'a str,
    /// A standby (1.2.2): alive, owning nothing, waiting to take over its environment's
    /// interfaces from an engine that ends.
    pub standby: bool,
    /// The cluster it's a member of (1.2.3, `ductus run --cluster`): its interfaces are the
    /// cluster's, their lanes shared between the members. None: an engine on its own.
    pub cluster: Option<&'a str>,
    /// A cluster member's pools (1.2.5, `ductus run --pool`): empty for the pool `default`.
    pub pools: &'a [String],
    /// A cluster member's role (1.2.5, `ductus run --role`): `intake` or `deliver`; None: both.
    pub role: Option<&'a str>,
}

/// Another engine, alive on this database.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct EngineRow {
    pub instance: String,
    pub host: String,
    pub pid: i32,
    pub version: String,
    pub environment: String,
    pub started_at: DateTime<Utc>,
    /// The interfaces it owns, by name.
    pub interfaces: Vec<String>,
    /// Waiting to take over (`ductus run --standby`); it owns nothing while it waits.
    pub standby: bool,
    /// The cluster it's a member of (`ductus run --cluster`), if any.
    pub cluster: Option<String>,
    /// A cluster member's pools (`ductus run --pool`); None: the pool `default`.
    pub pools: Option<Vec<String>>,
    /// A cluster member's role (`ductus run --role`): `intake` or `deliver`; None: both.
    pub role: Option<String>,
    /// The interfaces a cluster member runs (`interface_members`), by name: those it owns and
    /// those whose lanes it shares without owning them. Empty for an engine on its own.
    pub runs: Vec<String>,
    /// How many lanes a cluster member reads (`lane_leases`); 0 for an engine on its own.
    pub lanes: i64,
}

/// An interface a claim found owned by a live engine.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Owned {
    pub interface: String,
    pub instance: String,
    pub host: String,
    pub pid: i32,
    pub version: String,
    pub started_at: DateTime<Utc>,
}

/// The lock that says an engine is alive, on a connection of its own (not the pool's: a pooled
/// connection is handed back and forth, and the lock would go with it). Dropping it closes the
/// connection, which frees the lock.
pub struct EngineLock {
    pub(crate) conn: PgConnection,
    pub instance: String,
    pub key: i64,
}

impl EngineLock {
    /// Is the lock still held: the connection answers within `timeout`. An error means the
    /// connection is gone, and with it the lock (Postgres frees it with the session).
    pub async fn check(&mut self, timeout: Duration) -> Result<()> {
        match tokio::time::timeout(timeout, sqlx::query("SELECT 1").execute(&mut self.conn)).await {
            Ok(r) => r.map(|_| ()).context("the engine's lock connection failed"),
            Err(_) => bail!("the engine's lock connection didn't answer within {timeout:?}"),
        }
    }

    /// Close the connection, freeing the lock now.
    pub async fn release(self) {
        let _ = self.conn.close().await;
    }
}

/// A random lock key, positive and below 2^62.
fn new_key() -> i64 {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("OS random number generator");
    (u64::from_le_bytes(bytes) >> 2) as i64
}

impl Store {
    /// Take this engine's lock on a connection of its own and record the engine. `key`: the lock
    /// key to take again after the connection was lost (`None`: a new engine, a new key).
    ///
    /// The connection asks the server to notice a vanished client within ~25 s (TCP keepalives;
    /// without them, a powered-off host's session and lock can last the OS default of about two
    /// hours), and turns off `idle_session_timeout` for itself (it is idle on purpose).
    pub async fn lock_engine(&self, engine: &NewEngine<'_>, key: Option<i64>) -> Result<EngineLock> {
        let options = self.pool.connect_options().as_ref().clone().application_name("ductus engine lock");
        let mut conn = PgConnection::connect_with(&options).await.context("connecting for the engine's lock")?;
        for setting in [
            "SET tcp_keepalives_idle = 10",
            "SET tcp_keepalives_interval = 5",
            "SET tcp_keepalives_count = 3",
            "SET idle_session_timeout = 0",
        ] {
            sqlx::query(setting)
                .execute(&mut conn)
                .await
                .with_context(|| format!("setting up the lock connection: {setting}"))?;
        }
        let mut tries = 0;
        let key = loop {
            let key = match key {
                Some(k) => k,
                None => new_key(),
            };
            let taken: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
                .bind(key)
                .fetch_one(&mut conn)
                .await
                .context("taking the engine's lock")?;
            if taken {
                break key;
            }
            tries += 1;
            // Our own key after a lost connection: the server hasn't noticed the old session is
            // gone yet (up to the keepalive window). A new key taken by someone else: pick again.
            if tries >= 30 {
                bail!("the engine's lock (key {key}) is still held by another session");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        sqlx::query(
            // `cold_tier`: this engine's purge queues a cold segment's object (migration 0059);
            // `cold_lock`: and leaves a locked one until its date (0061).
            "INSERT INTO engines (instance, lock_key, host, pid, version, environment, standby, cluster, pools, role, cold_tier, cold_lock)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, true, true)
             ON CONFLICT (instance) DO UPDATE SET lock_key = excluded.lock_key, stopped_at = NULL, cold_tier = true, cold_lock = true",
        )
        .bind(engine.instance)
        .bind(key)
        .bind(engine.host)
        .bind(engine.pid as i32)
        .bind(engine.version)
        .bind(engine.environment)
        .bind(engine.standby)
        .bind(engine.cluster)
        .bind((!engine.pools.is_empty()).then_some(engine.pools))
        .bind(engine.role)
        .execute(&mut conn)
        .await
        .context("recording the engine")?;
        Ok(EngineLock { conn, instance: engine.instance.to_string(), key })
    }

    /// Claim `interfaces` for engine `instance`, all or none: each must have no owner, be this
    /// engine's already, or be owned by an engine that no longer holds its lock. Returns the
    /// interfaces owned by live engines (empty: all claimed).
    ///
    /// Rows are written in name order, so two engines claiming overlapping sets at once wait for
    /// each other instead of deadlocking; the later one then sees the earlier one's rows.
    ///
    /// A member of `cluster` (1.2.3) may also claim what another member of it owns: it joins,
    /// listed in `interface_members` (whom the cluster's coordinator leases lanes to). An owner
    /// that ended while another member of its cluster lives still owns (the coordinator passes
    /// its rows on), so an engine outside the cluster can't claim an interface the cluster runs.
    /// An engine on its own that claims an interface drops what a cluster that ran it before
    /// leased (nobody alive holds it).
    pub async fn claim(&self, instance: &str, interfaces: &[String], cluster: Option<&str>) -> Result<Vec<Owned>> {
        let mut tx = self.pool.begin().await.context("claiming interfaces")?;
        let member_alive = ALIVE.replace("e.lock_key", "m.lock_key");
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM interface_owners o USING engines e
             WHERE o.instance = e.instance AND o.interface = ANY($1) AND o.instance <> $2 AND NOT {ALIVE}
               AND NOT EXISTS (SELECT 1 FROM interface_members im JOIN engines m ON m.instance = im.instance
                               WHERE im.interface = o.interface AND im.instance <> o.instance AND {member_alive})"
        )))
        .bind(interfaces)
        .bind(instance)
        .execute(&mut *tx)
        .await
        .context("taking interfaces over from engines that stopped")?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM interface_members im USING engines e
             WHERE im.instance = e.instance AND im.interface = ANY($1) AND NOT {ALIVE}"
        )))
        .bind(interfaces)
        .execute(&mut *tx)
        .await
        .context("forgetting cluster members that ended")?;
        sqlx::query(
            "INSERT INTO interface_owners (interface, instance)
             SELECT n, $2 FROM unnest($1::text[]) n ORDER BY n
             ON CONFLICT (interface) DO NOTHING",
        )
        .bind(interfaces)
        .bind(instance)
        .execute(&mut *tx)
        .await
        .context("claiming interfaces")?;
        let owned: Vec<Owned> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT o.interface, e.instance, e.host, e.pid, e.version, e.started_at
             FROM interface_owners o JOIN engines e ON e.instance = o.instance
             WHERE o.interface = ANY($1) AND o.instance <> $2 AND {NOT_MY_CLUSTER}
             ORDER BY e.started_at, e.instance, o.interface"
        )))
        .bind(interfaces)
        .bind(instance)
        .bind(cluster)
        .fetch_all(&mut *tx)
        .await
        .context("reading who owns the interfaces")?;
        match cluster {
            Some(_) => {
                sqlx::query(
                    "INSERT INTO interface_members (interface, instance)
                     SELECT n, $2 FROM unnest($1::text[]) n ORDER BY n
                     ON CONFLICT DO NOTHING",
                )
                .bind(interfaces)
                .bind(instance)
                .execute(&mut *tx)
                .await
                .context("joining the cluster")?;
            }
            None => {
                sqlx::query("DELETE FROM lane_leases WHERE interface = ANY($1)")
                    .bind(interfaces)
                    .execute(&mut *tx)
                    .await
                    .context("dropping the lane leases of a cluster that ran the interfaces before")?;
            }
        }
        if owned.is_empty() {
            tx.commit().await.context("claiming interfaces")?;
        } else {
            tx.rollback().await.context("claiming interfaces")?;
        }
        Ok(owned)
    }

    /// Does engine `instance` still own every one of `interfaces` (after its lock connection came
    /// back)? Returns those owned by another engine now (another member of `cluster` may).
    pub async fn lost_claims(
        &self,
        instance: &str,
        interfaces: &[String],
        cluster: Option<&str>,
    ) -> Result<Vec<Owned>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT o.interface, e.instance, e.host, e.pid, e.version, e.started_at
             FROM interface_owners o JOIN engines e ON e.instance = o.instance
             WHERE o.interface = ANY($1) AND o.instance <> $2 AND {NOT_MY_CLUSTER}
             ORDER BY e.started_at, e.instance, o.interface"
        )))
        .bind(interfaces)
        .bind(instance)
        .bind(cluster)
        .fetch_all(&self.pool)
        .await
        .context("reading who owns the interfaces")
    }

    /// Which of `interfaces` a live engine other than those in `except` owns (a takeover's check
    /// before it claims: the engine it takes over from owns them, and may).
    pub async fn live_owners(&self, interfaces: &[String], except: &[&str]) -> Result<Vec<Owned>> {
        let except: Vec<String> = except.iter().map(|s| s.to_string()).collect();
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT o.interface, e.instance, e.host, e.pid, e.version, e.started_at
             FROM interface_owners o JOIN engines e ON e.instance = o.instance
             WHERE o.interface = ANY($1) AND o.instance <> ALL($2) AND {ALIVE}
             ORDER BY e.started_at, e.instance, o.interface"
        )))
        .bind(interfaces)
        .bind(&except)
        .fetch_all(&self.pool)
        .await
        .context("reading who owns the interfaces")
    }

    /// Engine `instance` no longer runs `interfaces` (removed from it by a deploy in place): let
    /// go of them, so another engine may claim them. Those it didn't own are left alone.
    pub async fn unclaim(&self, instance: &str, interfaces: &[String]) -> Result<()> {
        sqlx::query("DELETE FROM interface_owners WHERE instance = $1 AND interface = ANY($2)")
            .bind(instance)
            .bind(interfaces)
            .execute(&self.pool)
            .await
            .context("letting go of interfaces")?;
        Ok(())
    }

    /// A clean stop: let go of the interfaces and record when. A cluster member's interfaces go to
    /// another live member that runs them (the oldest), and its lanes become nobody's until the
    /// coordinator leases them again; each is let go only once the engine's workers ended.
    pub async fn release_engine(&self, instance: &str) -> Result<()> {
        let mut tx = self.pool.begin().await.context("releasing interfaces")?;
        let member_alive = ALIVE.replace("e.lock_key", "m.lock_key");
        let another = format!(
            "SELECT im.instance FROM interface_members im JOIN engines m ON m.instance = im.instance
             WHERE im.interface = o.interface AND im.instance <> $1 AND m.stopped_at IS NULL AND {member_alive}
             ORDER BY m.started_at, m.instance LIMIT 1"
        );
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE interface_owners o SET instance = ({another}), since = now()
             WHERE o.instance = $1 AND EXISTS ({another})"
        )))
        .bind(instance)
        .execute(&mut *tx)
        .await
        .context("passing interfaces to another member of the cluster")?;
        for (sql, what) in [
            ("DELETE FROM interface_members WHERE instance = $1", "leaving the cluster"),
            ("DELETE FROM lane_leases WHERE instance = $1", "letting go of lanes"),
            ("UPDATE lane_leases SET moving_to = NULL WHERE moving_to = $1", "refusing lanes moving here"),
        ] {
            sqlx::query(sql).bind(instance).execute(&mut *tx).await.context(what)?;
        }
        sqlx::query("DELETE FROM interface_owners WHERE instance = $1")
            .bind(instance)
            .execute(&mut *tx)
            .await
            .context("releasing interfaces")?;
        sqlx::query("UPDATE engines SET stopped_at = now() WHERE instance = $1")
            .bind(instance)
            .execute(&mut *tx)
            .await
            .context("recording the stop")?;
        tx.commit().await.context("releasing interfaces")
    }

    /// A handover's end (1.2.2): the old engine's interfaces become the new engine's in one
    /// statement, so a standby waiting for the old engine to end finds them owned by a live engine
    /// and keeps waiting, instead of claiming them between the old engine's release and the new
    /// one's claim. Records the old engine's stop, as `release_engine`.
    pub async fn pass_engine(&self, from: &str, to: &str) -> Result<()> {
        let mut tx = self.pool.begin().await.context("passing interfaces to the new engine")?;
        sqlx::query("UPDATE interface_owners SET instance = $2, since = now() WHERE instance = $1")
            .bind(from)
            .bind(to)
            .execute(&mut *tx)
            .await
            .context("passing interfaces to the new engine")?;
        sqlx::query("UPDATE engines SET stopped_at = now() WHERE instance = $1")
            .bind(from)
            .execute(&mut *tx)
            .await
            .context("recording the stop")?;
        tx.commit().await.context("passing interfaces to the new engine")
    }

    /// The lock keys of the live engines in `environment` that own interfaces (not standbys):
    /// those a standby waits on (`wait_for_locks`). Empty: nothing runs there now.
    pub async fn running_engine_keys(&self, environment: &str) -> Result<Vec<(String, i64)>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT e.instance, e.lock_key FROM engines e
             WHERE e.environment = $1 AND NOT e.standby AND e.stopped_at IS NULL AND {ALIVE}
               AND EXISTS (SELECT 1 FROM interface_owners o WHERE o.instance = e.instance)
             ORDER BY e.started_at"
        )))
        .bind(environment)
        .fetch_all(&self.pool)
        .await
        .context("reading the engines running in this environment")
    }

    /// The lock keys of those of `instances` still alive: the engines a standby's start found
    /// running its interfaces, waited on next (`wait_for_locks`).
    pub async fn engine_keys(&self, instances: &[String]) -> Result<Vec<(String, i64)>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT e.instance, e.lock_key FROM engines e
             WHERE e.instance = ANY($1) AND e.stopped_at IS NULL AND {ALIVE}
             ORDER BY e.started_at"
        )))
        .bind(instances)
        .fetch_all(&self.pool)
        .await
        .context("reading the engines running the interfaces")
    }

    /// Wait, doing no work, until one of the engines holding `keys` ends (Postgres frees its lock
    /// with its session: a crash at once, a vanished host within ~25 s). Each key is waited on with
    /// `pg_advisory_lock` on a connection of its own, released the moment it's granted. Returns the
    /// instance whose lock came free; an error when a connection failed (then look again).
    ///
    /// The connections have the engine lock's keepalives, and `client_connection_check_interval`
    /// where the server has it: a wait abandoned (the standby stopping) ends on the server within
    /// seconds. Postgres on Windows refuses that setting; there an abandoned wait ends when it's
    /// granted (the server can't send the answer to the closed connection, and frees the lock).
    pub async fn wait_for_locks(&self, keys: &[(String, i64)]) -> Result<String> {
        if keys.is_empty() {
            bail!("nothing to wait for");
        }
        // Not logged: a wait that lasts is the point, not a slow statement.
        let options = sqlx::ConnectOptions::disable_statement_logging(
            self.pool.connect_options().as_ref().clone().application_name("ductus standby (waiting)"),
        );
        let mut waits = tokio::task::JoinSet::new();
        for (instance, key) in keys {
            let (instance, key, options) = (instance.clone(), *key, options.clone());
            waits.spawn(async move {
                let mut conn = PgConnection::connect_with(&options).await.context("connecting to wait")?;
                for setting in [
                    "SET tcp_keepalives_idle = 10",
                    "SET tcp_keepalives_interval = 5",
                    "SET tcp_keepalives_count = 3",
                    "SET idle_session_timeout = 0",
                    "SET statement_timeout = 0",
                    "SET lock_timeout = 0",
                ] {
                    sqlx::query(setting).execute(&mut conn).await.with_context(|| format!("setting up: {setting}"))?;
                }
                // Where the server supports it (not Postgres on Windows, which refuses any value but 0):
                // an abandoned wait ends on the server within seconds, not when it would be granted.
                let _ = sqlx::query("SET client_connection_check_interval = '2s'").execute(&mut conn).await;
                sqlx::query("SELECT pg_advisory_lock($1)")
                    .bind(key)
                    .execute(&mut conn)
                    .await
                    .context("waiting for the running engine")?;
                let _ = sqlx::query("SELECT pg_advisory_unlock($1)").bind(key).execute(&mut conn).await;
                let _ = conn.close().await;
                anyhow::Ok(instance)
            });
        }
        // The first to end; dropping the set aborts the other waits (their connections close).
        match waits.join_next().await {
            Some(Ok(result)) => result,
            Some(Err(e)) => Err(anyhow::anyhow!("waiting for the running engine: {e}")),
            None => bail!("nothing to wait for"),
        }
    }

    /// A refused start: the engine never ran, so it leaves no row (nor claims).
    pub async fn forget_engine(&self, instance: &str) -> Result<()> {
        sqlx::query("DELETE FROM engines WHERE instance = $1")
            .bind(instance)
            .execute(&self.pool)
            .await
            .context("removing the refused engine's record")?;
        Ok(())
    }

    /// The live engines on this database other than `instance`, oldest first, with what they own
    /// and, for cluster members, what they run and how many lanes they read.
    pub async fn other_engines(&self, instance: &str) -> Result<Vec<EngineRow>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT e.instance, e.host, e.pid, e.version, e.environment, e.started_at, e.standby, e.cluster, e.pools, e.role,
                    coalesce(array_agg(o.interface ORDER BY o.interface) FILTER (WHERE o.interface IS NOT NULL), '{{}}') AS interfaces,
                    array(SELECT m.interface FROM interface_members m WHERE m.instance = e.instance ORDER BY 1) AS runs,
                    (SELECT count(*) FROM lane_leases l WHERE l.instance = e.instance) AS lanes
             FROM engines e LEFT JOIN interface_owners o ON o.instance = e.instance
             WHERE e.instance <> $1 AND e.stopped_at IS NULL AND {ALIVE}
             GROUP BY e.instance ORDER BY e.started_at"
        )))
        .bind(instance)
        .fetch_all(&self.pool)
        .await
        .context("reading the other engines")
    }

    /// Every live engine on this database, oldest first, with what it owns.
    pub async fn live_engines(&self) -> Result<Vec<EngineRow>> {
        self.other_engines("").await
    }

    /// Delete the records of engines that started more than `keep` ago, stopped or dead, and own
    /// nothing. Returns how many.
    pub async fn trim_engines(&self, keep: Duration) -> Result<u64> {
        let done = sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM engines e
             WHERE e.started_at < now() - make_interval(secs => $1)
               AND NOT EXISTS (SELECT 1 FROM interface_owners o WHERE o.instance = e.instance)
               AND NOT {ALIVE}"
        )))
        .bind(keep.as_secs_f64())
        .execute(&self.pool)
        .await
        .context("trimming the engines")?;
        Ok(done.rows_affected())
    }

    /// The end of the lanes each of `interfaces` last ran with (absent: never recorded): the lane
    /// count before 0.7.4.4.4, the end of the newest lane generation since (`write_lanes`). A
    /// value other than that end means an older binary ran it since.
    pub async fn applied_lanes(&self, interfaces: &[String]) -> Result<Vec<(String, i32)>> {
        sqlx::query_as("SELECT interface, lanes FROM interface_applied WHERE interface = ANY($1)")
            .bind(interfaces)
            .fetch_all(&self.pool)
            .await
            .context("reading the lanes interfaces last ran with")
    }

    /// How many messages wait for each of `interfaces` (all destinations), for those with any.
    /// Read once from the queue index (a materialized CTE): a count per destination (`LATERAL`)
    /// let the plan scan a partition holding one destination's backlog once for every destination
    /// (18 s for 1,001 destinations with 300,000 waiting, against 18–55 ms this way).
    pub async fn waiting_by_interface(&self, interfaces: &[String]) -> Result<Vec<(String, i64)>> {
        sqlx::query_as(
            "WITH t AS MATERIALIZED (SELECT id, interface FROM destinations WHERE interface = ANY($1)),
             waiting AS MATERIALIZED (
                 SELECT d.destination_id FROM deliveries d
                 WHERE d.status = 0 AND d.destination_id = ANY (SELECT id FROM t))
             SELECT t.interface, count(*) FROM waiting w JOIN t ON t.id = w.destination_id
             GROUP BY t.interface ORDER BY t.interface",
        )
        .bind(interfaces)
        .fetch_all(&self.pool)
        .await
        .context("counting waiting messages")
    }

    /// Whether this database has a table (a read-only connection to a database an older version
    /// migrated may lack the newest ones).
    pub async fn has_table(&self, name: &str) -> Result<bool> {
        sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .context("looking for a table")
    }
}
