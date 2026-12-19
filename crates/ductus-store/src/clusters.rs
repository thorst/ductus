//! Clusters (1.2.3, migration 0049): engines started with the same `--cluster` share their
//! interfaces. Each lane of a clustered interface is leased to one member (`lane_leases`), which
//! alone reads it; the cluster's coordinator (the official build's) decides the leases. What
//! the database keeps is open, so either build can read and show a cluster; deciding is paid.
//!
//! Alive is an engine's advisory lock, as for claims: nothing here is a heartbeat, and nothing
//! runs while the cluster doesn't change.

use super::Store;
use super::engines::ALIVE;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// A live member of a cluster.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Member {
    pub instance: String,
    pub lock_key: i64,
    pub started_at: DateTime<Utc>,
    /// What it does (1.2.5, `ductus run --role`): `intake`, `deliver`, or None for both.
    pub role: Option<String>,
}

impl Member {
    /// It reads lanes: the coordinator may lease it some (not `--role intake`).
    pub fn delivers(&self) -> bool {
        self.role.as_deref() != Some(INTAKE)
    }

    /// It listens, and may run file pickup and schedules (not `--role deliver`).
    pub fn takes_input(&self) -> bool {
        self.role.as_deref() != Some(DELIVER)
    }
}

/// The role of a cluster member that listens and stores, and reads no lane (`engines.role`).
pub const INTAKE: &str = "intake";
/// The role of a cluster member that reads lanes, and listens for nothing (`engines.role`).
pub const DELIVER: &str = "deliver";

/// A lane leased to a member, and where the coordinator moves it, if anywhere.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Lease {
    pub interface: String,
    pub lane: i32,
    pub instance: String,
    pub moving_to: Option<String>,
    /// When it was leased to `instance` (assigned, or handed over to it): the coordinator moves a
    /// lane by load at most once a minute (1.2.4).
    pub since: DateTime<Utc>,
}

/// What the coordinator decides from: one statement's worth each, read in one transaction.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClusterState {
    /// The live members, oldest first.
    pub members: Vec<Member>,
    /// Which live member runs which interface, by interface.
    pub runs: Vec<(String, String)>,
    /// Each clustered interface's lane generations, oldest first.
    pub generations: Vec<super::LaneGeneration>,
    /// Every lease of those interfaces, live holder or not.
    pub leases: Vec<Lease>,
    /// Each clustered interface's owner row (the member that runs its file pickup and schedules).
    pub owners: Vec<(String, String)>,
    /// Members that ended with rows still listing what they ran: forgotten by the next plan.
    pub ended: Vec<String>,
}

/// What the coordinator changes, all in one transaction (`Store::apply_cluster_plan`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClusterPlan {
    /// Leased to this member at once (the lane was nobody's, or its holder ended):
    /// `(interface, lane, instance)`.
    pub assign: Vec<(String, i32, String)>,
    /// Moved: the holder hands it over once its workers have saved what they had in hand.
    pub r#move: Vec<(String, i32, String)>,
    /// A move called off (its target ended, or the holder keeps the lane after all).
    pub stay: Vec<(String, i32)>,
    /// Owner rows passed to another live member: `(interface, instance)`.
    pub owners: Vec<(String, String)>,
    /// Members that ended, forgotten (their `interface_members` rows).
    pub ended: Vec<String>,
}

impl ClusterPlan {
    pub fn is_empty(&self) -> bool {
        self.assign.is_empty()
            && self.r#move.is_empty()
            && self.stay.is_empty()
            && self.owners.is_empty()
            && self.ended.is_empty()
    }
}

impl Store {
    /// What the coordinator of `cluster` decides from (`ClusterState`).
    pub async fn cluster_state(&self, cluster: &str) -> Result<ClusterState> {
        let mut tx = self.pool.begin().await.context("reading the cluster")?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await
            .context("reading the cluster")?;
        let members: Vec<Member> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT e.instance, e.lock_key, e.started_at, e.role FROM engines e
             WHERE e.cluster = $1 AND e.stopped_at IS NULL AND {ALIVE}
             ORDER BY e.started_at, e.instance"
        )))
        .bind(cluster)
        .fetch_all(&mut *tx)
        .await
        .context("reading the cluster's members")?;
        let live: Vec<String> = members.iter().map(|m| m.instance.clone()).collect();
        // The cluster's interfaces: those any member of it (live or not) runs or owns.
        let interfaces: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT im.interface FROM interface_members im JOIN engines e ON e.instance = im.instance
             WHERE e.cluster = $1
             UNION
             SELECT o.interface FROM interface_owners o JOIN engines e ON e.instance = o.instance WHERE e.cluster = $1
             ORDER BY 1",
        )
        .bind(cluster)
        .fetch_all(&mut *tx)
        .await
        .context("reading the cluster's interfaces")?;
        let runs: Vec<(String, String)> = sqlx::query_as(
            "SELECT interface, instance FROM interface_members
             WHERE interface = ANY($1) AND instance = ANY($2) ORDER BY interface, instance",
        )
        .bind(&interfaces)
        .bind(&live)
        .fetch_all(&mut *tx)
        .await
        .context("reading who runs what")?;
        let generations: Vec<super::LaneGeneration> = sqlx::query_as(
            "SELECT interface, first_lane, lanes, key, mixed, since FROM lane_generations
             WHERE interface = ANY($1) ORDER BY interface, first_lane",
        )
        .bind(&interfaces)
        .fetch_all(&mut *tx)
        .await
        .context("reading the lanes")?;
        let leases: Vec<Lease> = sqlx::query_as(
            "SELECT interface, lane, instance, moving_to, since FROM lane_leases
             WHERE interface = ANY($1) ORDER BY interface, lane",
        )
        .bind(&interfaces)
        .fetch_all(&mut *tx)
        .await
        .context("reading the leases")?;
        let owners: Vec<(String, String)> =
            sqlx::query_as("SELECT interface, instance FROM interface_owners WHERE interface = ANY($1) ORDER BY 1")
                .bind(&interfaces)
                .fetch_all(&mut *tx)
                .await
                .context("reading the owners")?;
        let ended: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT im.instance FROM interface_members im JOIN engines e ON e.instance = im.instance
             WHERE e.cluster = $1 AND NOT im.instance = ANY($2) ORDER BY 1",
        )
        .bind(cluster)
        .bind(&live)
        .fetch_all(&mut *tx)
        .await
        .context("reading the members that ended")?;
        tx.commit().await.context("reading the cluster")?;
        Ok(ClusterState { members, runs, generations, leases, owners, ended })
    }

    /// Make the coordinator's decision (`ClusterPlan`), all of it or none. A move or a call-off
    /// only touches a lane its holder still has; an assignment writes the lease whoever held it.
    pub async fn apply_cluster_plan(&self, plan: &ClusterPlan) -> Result<()> {
        if plan.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await.context("changing the cluster's leases")?;
        let (interfaces, lanes, instances) = unzip3(&plan.assign);
        sqlx::query(
            "INSERT INTO lane_leases (interface, lane, instance)
             SELECT * FROM unnest($1::text[], $2::int[], $3::text[]) ORDER BY 1, 2
             ON CONFLICT (interface, lane) DO UPDATE SET instance = excluded.instance, moving_to = NULL, since = now()",
        )
        .bind(&interfaces)
        .bind(&lanes)
        .bind(&instances)
        .execute(&mut *tx)
        .await
        .context("leasing lanes")?;
        let (interfaces, lanes, instances) = unzip3(&plan.r#move);
        sqlx::query(
            "UPDATE lane_leases l SET moving_to = m.target
             FROM unnest($1::text[], $2::int[], $3::text[]) AS m(interface, lane, target)
             WHERE l.interface = m.interface AND l.lane = m.lane AND l.instance <> m.target",
        )
        .bind(&interfaces)
        .bind(&lanes)
        .bind(&instances)
        .execute(&mut *tx)
        .await
        .context("moving lanes")?;
        let (interfaces, lanes): (Vec<&str>, Vec<i32>) = plan.stay.iter().map(|(i, l)| (i.as_str(), *l)).unzip();
        sqlx::query(
            "UPDATE lane_leases l SET moving_to = NULL
             FROM unnest($1::text[], $2::int[]) AS s(interface, lane)
             WHERE l.interface = s.interface AND l.lane = s.lane",
        )
        .bind(&interfaces)
        .bind(&lanes)
        .execute(&mut *tx)
        .await
        .context("calling lane moves off")?;
        let (interfaces, instances): (Vec<&str>, Vec<&str>) =
            plan.owners.iter().map(|(i, e)| (i.as_str(), e.as_str())).unzip();
        sqlx::query(
            "UPDATE interface_owners o SET instance = p.instance, since = now()
             FROM unnest($1::text[], $2::text[]) AS p(interface, instance) WHERE o.interface = p.interface",
        )
        .bind(&interfaces)
        .bind(&instances)
        .execute(&mut *tx)
        .await
        .context("passing interfaces between members")?;
        sqlx::query("DELETE FROM interface_members WHERE instance = ANY($1)")
            .bind(&plan.ended)
            .execute(&mut *tx)
            .await
            .context("forgetting members that ended")?;
        tx.commit().await.context("changing the cluster's leases")
    }

    /// The lanes leased to `instance`, with where each is moving, and the interfaces it owns (it
    /// runs their file pickup and schedules): what a member reads after the coordinator changed
    /// something.
    pub async fn my_leases(&self, instance: &str) -> Result<(Vec<Lease>, Vec<String>)> {
        let leases = sqlx::query_as(
            "SELECT interface, lane, instance, moving_to, since FROM lane_leases WHERE instance = $1 ORDER BY interface, lane",
        )
        .bind(instance)
        .fetch_all(&self.pool)
        .await
        .context("reading this engine's lanes")?;
        let owns = sqlx::query_scalar("SELECT interface FROM interface_owners WHERE instance = $1 ORDER BY 1")
            .bind(instance)
            .fetch_all(&self.pool)
            .await
            .context("reading this engine's interfaces")?;
        Ok((leases, owns))
    }

    /// Engine `from` has saved everything it had in hand in these lanes: each goes where the
    /// coordinator moves it. Returns the lanes handed over (a lane no longer moving, or no longer
    /// `from`'s, is left as it is).
    pub async fn hand_lanes_over(&self, from: &str, lanes: &[(String, i32)]) -> Result<Vec<(String, i32)>> {
        let (interfaces, lanes): (Vec<&str>, Vec<i32>) = lanes.iter().map(|(i, l)| (i.as_str(), *l)).unzip();
        sqlx::query_as(
            "UPDATE lane_leases l SET instance = l.moving_to, moving_to = NULL, since = now()
             FROM unnest($2::text[], $3::int[]) AS h(interface, lane)
             WHERE l.interface = h.interface AND l.lane = h.lane AND l.instance = $1 AND l.moving_to IS NOT NULL
             RETURNING l.interface, l.lane",
        )
        .bind(from)
        .bind(&interfaces)
        .bind(&lanes)
        .fetch_all(&self.pool)
        .await
        .context("handing lanes over")
    }

    /// Tell the members of a cluster something on its channel (`pg_notify`), one statement for
    /// any number of payloads. The channel is the cluster's: `cluster_channel`.
    pub async fn notify_cluster(&self, channel: &str, payloads: &[String]) -> Result<()> {
        if payloads.is_empty() {
            return Ok(());
        }
        sqlx::query("SELECT pg_notify($1, p) FROM unnest($2::text[]) p")
            .bind(channel)
            .bind(payloads)
            .execute(&self.pool)
            .await
            .context("telling the cluster")?;
        Ok(())
    }

    /// A connection listening on `channel`, for a member's notifications.
    pub async fn listen(&self, channel: &str) -> Result<sqlx::postgres::PgListener> {
        let mut listener =
            sqlx::postgres::PgListener::connect_with(&self.pool).await.context("connecting to listen")?;
        listener.listen(channel).await.with_context(|| format!("listening on {channel}"))?;
        Ok(listener)
    }

    /// Wait, doing no work, for advisory lock `key` on a connection of its own (the cluster's
    /// coordinator: whoever holds it decides), with the engine lock's keepalives. Returns it held:
    /// dropping it (or `release`) frees it; `check` says whether it still is.
    pub async fn wait_for_lock(&self, key: i64, name: &str) -> Result<super::EngineLock> {
        use sqlx::Connection;
        // Not logged: a wait that lasts is the point, not a slow statement.
        let options = sqlx::ConnectOptions::disable_statement_logging(
            self.pool.connect_options().as_ref().clone().application_name(name),
        );
        let mut conn = sqlx::PgConnection::connect_with(&options).await.context("connecting for a lock")?;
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
            .context("waiting for the lock")?;
        Ok(super::EngineLock { conn, instance: name.to_string(), key })
    }
}

/// The channel a cluster's members tell each other on: `ductus_cluster_` and a hash of its name
/// (a channel name is an identifier, at most 63 bytes; a cluster's name may be anything).
pub fn cluster_channel(cluster: &str) -> String {
    format!("ductus_cluster_{:016x}", fnv64(cluster.as_bytes()))
}

/// The advisory lock key a cluster's coordinator holds: positive, from its name (engine lock keys
/// are random below 2^62; this one is at or above it, so they never meet).
pub fn coordinator_key(cluster: &str) -> i64 {
    ((fnv64(cluster.as_bytes()) >> 2) | (1 << 62)) as i64
}

fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

fn unzip3(rows: &[(String, i32, String)]) -> (Vec<&str>, Vec<i32>, Vec<&str>) {
    let mut out = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()));
    for (a, b, c) in rows {
        out.0.push(a.as_str());
        out.1.push(*b);
        out.2.push(c.as_str());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clusters_channel_and_key_are_its_own_and_stable() {
        assert_eq!(cluster_channel("east"), cluster_channel("east"));
        assert_ne!(cluster_channel("east"), cluster_channel("west"));
        assert!(cluster_channel(&"x".repeat(500)).len() <= 63);
        let key = coordinator_key("east");
        assert!(key >= 1 << 62, "above every engine's random key");
        assert_ne!(key, coordinator_key("west"));
    }
}
