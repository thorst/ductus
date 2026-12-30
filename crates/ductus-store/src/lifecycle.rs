//! What the engine deletes, moves and locks, told to the audit log (1.3.9, migration 0062).
//!
//! Each batch adds to a tally in the transaction that does the work (`add`), and the log's row is
//! written from the tally, cleared in the same transaction (`Store::log_lifecycle`): an engine
//! killed halfway loses no count, and a purge of a thousand batches is one row. A whole partition
//! dropped writes its row in the `DROP`'s own transaction instead (`retention.rs`,
//! `archive_windows.rs`): it names every interface in it, in `detail.interfaces`.

use super::Store;
use crate::audit::{self, Audit, By};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::PgConnection;

/// What a tally counts, `lifecycle_tallies.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Messages a shorter retention deleted (added to in `retention_step`'s own statement).
    Retention,
    /// What the archive's daily purge deleted.
    Windows,
    /// Segments moved to the cold tier: a row a day at most.
    Move,
    /// Segments locked after they had moved.
    Lock,
    /// Objects deleted from the cold tier after a purge.
    Objects,
}

impl Kind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Kind::Retention => "retention",
            Kind::Windows => "windows",
            Kind::Move => "move",
            Kind::Lock => "lock",
            Kind::Objects => "objects",
        }
    }
}

/// One batch's work. `messages` are the archive's index rows in a purge.
#[derive(Debug, Default, sqlx::FromRow)]
pub(crate) struct Tally {
    pub messages: i64,
    pub segments: i64,
    pub bytes: i64,
    pub objects: i64,
    pub locked: i64,
    pub lock_until: Option<DateTime<Utc>>,
    pub oldest: Option<DateTime<Utc>>,
    pub newest: Option<DateTime<Utc>>,
}

/// Add a batch to its tally, in the caller's transaction (last in it: after the progress and month
/// rows, so no two take them in another order).
pub(crate) async fn add(conn: &mut PgConnection, interface: &str, kind: Kind, store: &str, t: &Tally) -> Result<()> {
    sqlx::query(
        "INSERT INTO lifecycle_tallies AS t (interface, kind, store, messages, segments, bytes, objects, locked,
                                             lock_until, oldest, newest, since)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now())
         ON CONFLICT (interface, kind, store) DO UPDATE SET
             messages = t.messages + excluded.messages, segments = t.segments + excluded.segments,
             bytes = t.bytes + excluded.bytes, objects = t.objects + excluded.objects,
             locked = t.locked + excluded.locked, lock_until = greatest(t.lock_until, excluded.lock_until),
             oldest = least(t.oldest, excluded.oldest), newest = greatest(t.newest, excluded.newest),
             since = coalesce(t.since, excluded.since)",
    )
    .bind(interface)
    .bind(kind.as_str())
    .bind(store)
    .bind(t.messages)
    .bind(t.segments)
    .bind(t.bytes)
    .bind(t.objects)
    .bind(t.locked)
    .bind(t.lock_until)
    .bind(t.oldest)
    .bind(t.newest)
    .execute(conn)
    .await
    .context("counting what the audit log will say")?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Due {
    interface: String,
    kind: String,
    store: String,
    since: DateTime<Utc>,
    #[sqlx(flatten)]
    tally: Tally,
}

impl Due {
    fn audit(&self) -> Audit<'_> {
        let t = &self.tally;
        let time = |at: Option<DateTime<Utc>>| at.map(|at| at.to_rfc3339());
        let (action, mut detail) = match self.kind.as_str() {
            "retention" => {
                ("retention.purge", serde_json::json!({ "why": "a shorter retention", "messages": t.messages }))
            }
            "windows" => (
                "retention.purge",
                serde_json::json!({ "why": "past the archive's windows", "index_rows": t.messages,
                                    "segments": t.segments, "bytes": t.bytes }),
            ),
            "move" => ("archive.move", serde_json::json!({ "segments": t.segments, "bytes": t.bytes })),
            "lock" => ("archive.lock", serde_json::json!({ "segments": t.segments })),
            _ => ("archive.object_delete", serde_json::json!({ "objects": t.objects })),
        };
        if t.locked > 0 {
            detail["locked"] = t.locked.into();
        }
        for (name, at) in [("locked_until", t.lock_until), ("oldest", t.oldest), ("newest", t.newest)] {
            if let Some(at) = time(at) {
                detail[name] = at.into();
            }
        }
        detail["since"] = self.since.to_rfc3339().into();
        let audit = Audit::new(By::engine(), action).interface(&self.interface).detail(detail);
        if self.store.is_empty() { audit } else { audit.subject(&self.store) }
    }
}

impl Store {
    /// Write the audit rows of what was tallied as `kinds`, and clear those tallies: any engine's,
    /// so one that stopped halfway is still told of. Moves wait until a day after the last row that
    /// said some (nothing is lost by a move). Answers how many rows.
    pub async fn log_lifecycle(&self, kinds: &[Kind]) -> Result<u64> {
        let kinds: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        let mut tx = self.pool.begin().await?;
        let due: Vec<Due> = sqlx::query_as(
            "SELECT * FROM lifecycle_tallies
             WHERE since IS NOT NULL AND kind = ANY($1)
               AND (kind <> 'move' OR logged_at IS NULL OR logged_at < now() - interval '23 hours')
             ORDER BY interface, kind, store FOR UPDATE SKIP LOCKED",
        )
        .bind(&kinds)
        .fetch_all(&mut *tx)
        .await
        .context("reading what the audit log should say")?;
        for d in &due {
            audit::insert(&mut tx, &d.audit()).await?;
            sqlx::query(
                "UPDATE lifecycle_tallies SET messages = 0, segments = 0, bytes = 0, objects = 0, locked = 0,
                     lock_until = NULL, oldest = NULL, newest = NULL, since = NULL, logged_at = now()
                 WHERE interface = $1 AND kind = $2 AND store = $3",
            )
            .bind(&d.interface)
            .bind(&d.kind)
            .bind(&d.store)
            .execute(&mut *tx)
            .await
            .context("clearing what the audit log says now")?;
        }
        tx.commit().await.context("writing the audit log (deletions and moves)")?;
        Ok(due.len() as u64)
    }

    /// Each interface's `archive.cold` as applied now (`None`: none), as `{"store", "after",
    /// "lock"}`; a change is written to the audit log (`retention.change`, `detail.cold`).
    /// Interfaces that never archived have no row and are passed over.
    pub async fn set_cold_policies(&self, policies: &[(String, Option<serde_json::Value>)]) -> Result<()> {
        if policies.is_empty() {
            return Ok(());
        }
        let (names, to): (Vec<&str>, Vec<Option<&serde_json::Value>>) =
            policies.iter().map(|(n, p)| (n.as_str(), p.as_ref())).unzip();
        let mut tx = self.pool.begin().await?;
        let changed: Vec<(String, Option<serde_json::Value>, Option<serde_json::Value>)> = sqlx::query_as(
            "UPDATE archive_progress a SET cold_policy = old.wanted, updated_at = now()
             FROM (SELECT p.interface, p.cold_policy, t.wanted FROM archive_progress p
                   JOIN unnest($1::text[], $2::jsonb[]) AS t(name, wanted) ON p.interface = t.name
                   WHERE p.cold_policy IS DISTINCT FROM t.wanted ORDER BY p.interface FOR UPDATE OF p) old
             WHERE a.interface = old.interface
             RETURNING a.interface, old.cold_policy, old.wanted",
        )
        .bind(&names)
        .bind(&to)
        .fetch_all(&mut *tx)
        .await
        .context("saving the cold tier's settings")?;
        for (interface, from, to) in &changed {
            changed_setting(&mut tx, interface, "cold", serde_json::json!({ "from": from, "to": to })).await?;
        }
        tx.commit().await.context("saving the cold tier's settings")?;
        Ok(())
    }
}

/// A setting that decides how long an interface's messages are kept changed: `retention.change`,
/// with what it is in `detail`, in the caller's transaction.
pub(crate) async fn changed_setting(
    conn: &mut PgConnection,
    interface: &str,
    what: &str,
    change: serde_json::Value,
) -> Result<()> {
    let detail = serde_json::json!({ what: change });
    audit::insert(conn, &Audit::new(By::engine(), "retention.change").interface(interface).detail(detail)).await?;
    Ok(())
}
