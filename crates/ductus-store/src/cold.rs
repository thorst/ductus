//! The archive's cold tier (1.3.6, migration 0059): segments past an interface's `archive.cold.after`
//! moved to an object store, their rows and the whole index kept here. The official build supplies
//! the stores (`ColdStore`: S3, Azure Blob, a folder); this crate keeps the rows that say where each
//! segment is, reads one back for a search or a read, and queues the objects a purge deletes.
//!
//! A segment in the cold tier: `format` 2, `data` empty, `cold_store` and `cold_key` saying where
//! its bytes are (exactly what `data` held, format 1), `cold_bytes` their size. It moves in three
//! steps: the object written, read back and compared, then the row changed (`mark_cold`, guarded
//! by `format = 1`): a move cut off anywhere leaves the segment readable where it was.
//!
//! Locked (WORM, 1.3.8, migration 0061): `archive.cold.lock` has the store keep the object until a
//! date, read back from it into `lock_until`; the purge leaves such a segment, its index rows and
//! its month until then. `cold_version` is the object's version where the store keeps them.

use super::Store;
use super::lifecycle::{self, Kind, Tally};
use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Utc};
use std::future::Future;
use std::pin::Pin;

/// `archive_segments.format` for a segment whose bytes (format 1's) are in the cold tier.
pub const FORMAT: i16 = 2;

/// What a store's call returns.
pub type ColdFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// The cold tier's object stores, by the name ductus.yaml's `cold_stores` gives each.
pub trait ColdStore: Send + Sync {
    /// Write `bytes` as `key` in store `store` (replacing an object of that key: a move cut off
    /// after its write is written again). The version it became, where the store keeps versions.
    fn put<'a>(&'a self, store: &'a str, key: &'a str, bytes: Vec<u8>) -> ColdFuture<'a, Option<String>>;
    /// The object's bytes: `version`'s, or the current one's.
    fn get<'a>(&'a self, store: &'a str, key: &'a str, version: Option<&'a str>) -> ColdFuture<'a, Vec<u8>>;
    /// Delete the object (`version`, for good, where one is given: without it a store that keeps
    /// versions only hides the object); one that isn't there is deleted already (not an error).
    fn delete<'a>(&'a self, store: &'a str, key: &'a str, version: Option<&'a str>) -> ColdFuture<'a, ()>;
    /// The object's version and lock, as the store reports them (`version`'s, or the current
    /// one's); `None`: no such object.
    fn state<'a>(&'a self, store: &'a str, key: &'a str, version: Option<&'a str>)
    -> ColdFuture<'a, Option<ColdState>>;
    /// Have the store keep this version until `until`, past anyone's undoing (S3's compliance mode,
    /// Azure's locked policy). Asks only: `state` says whether it's held.
    fn lock<'a>(&'a self, store: &'a str, key: &'a str, version: &'a str, until: DateTime<Utc>) -> ColdFuture<'a, ()>;
}

/// An object's version, and the date its store keeps it until past anyone's undoing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColdState {
    pub version: Option<String>,
    /// `None`: not locked, or in a way an administrator can undo.
    pub locked_until: Option<DateTime<Utc>>,
}

/// Where a segment's bytes went: its row's `cold_*` columns and `lock_until`.
#[derive(Debug, Clone, Copy)]
pub struct ColdObject<'a> {
    pub store: &'a str,
    pub key: &'a str,
    pub version: Option<&'a str>,
    pub lock_until: Option<DateTime<Utc>>,
}

/// A segment already in the cold tier that `archive.cold.lock` asks to lock (longer).
#[derive(Debug, sqlx::FromRow)]
pub struct ColdToLock {
    pub id: i64,
    pub received_from: DateTime<Utc>,
    pub received_to: DateTime<Utc>,
    pub cold_key: String,
    pub cold_version: Option<String>,
}

/// One interface's segments locked now, and when the first and the last are released.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ArchiveLocks {
    pub interface: String,
    pub segments: i64,
    pub first_release: DateTime<Utc>,
    pub last_release: DateTime<Utc>,
}

/// A segment's lock: its newest message plus `lock`, up to the next whole second (stores keep
/// seconds: never short).
pub fn lock_until(received_to: DateTime<Utc>, lock: chrono::TimeDelta) -> DateTime<Utc> {
    let at = received_to + lock;
    DateTime::from_timestamp(at.timestamp() + i64::from(at.timestamp_subsec_nanos() > 0), 0).unwrap_or(at)
}

/// A cold-tier segment that can't be read now: its store failed (`cause` set, the error under this
/// context), or this build has no cold tier. Carried as the error's context, so the API can say
/// which store and segment in its answer, 503, instead of a bare internal error; the store's own
/// reason stays in the log, since it can name an internal host.
#[derive(Debug, Clone)]
pub struct Unreadable {
    pub segment: i64,
    pub store: String,
    pub key: String,
    /// False when this build reads no cold tier at all (the community build).
    pub store_failed: bool,
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { segment, store, key, .. } = self;
        match self.store_failed {
            true => write!(f, "reading archive segment {segment} from cold store `{store}` ({key})"),
            false => write!(
                f,
                "archive segment {segment} is in the cold tier (store `{store}`, object `{key}`): this build doesn't \
                 read the cold tier; the official build does"
            ),
        }
    }
}

impl std::error::Error for Unreadable {}

/// A segment old enough to move, with its bytes.
#[derive(Debug, sqlx::FromRow)]
pub struct ColdCandidate {
    pub id: i64,
    pub received_from: DateTime<Utc>,
    pub received_to: DateTime<Utc>,
    pub data: Vec<u8>,
}

impl ColdCandidate {
    /// Its object's key: `<interface>/<yyyy-mm>/<id>.dseg` (the month of its first message, as its
    /// partition), so a store's listing reads like the archive's months.
    pub fn key(&self, interface: &str) -> String {
        let at = self.received_from;
        format!("{interface}/{:04}-{:02}/{}.dseg", at.year(), at.month(), self.id)
    }
}

/// An object waiting to be deleted from its store (its segment was purged).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ColdDelete {
    pub cold_store: String,
    pub cold_key: String,
    pub cold_version: Option<String>,
    pub queued_at: DateTime<Utc>,
    pub attempts: i32,
    pub last_error: Option<String>,
}

/// What waits to be deleted from the cold tier, for `ductus retention`.
#[derive(Debug, Clone, Default, PartialEq, sqlx::FromRow)]
pub struct ColdDeletesWaiting {
    pub objects: i64,
    pub oldest: Option<DateTime<Utc>>,
    /// The latest failure's reason (`None`: none failed yet).
    pub last_error: Option<String>,
}

impl Store {
    /// Give this store (and every clone of it) the cold tier's objects: once, at the start.
    pub fn set_cold(&self, cold: std::sync::Arc<dyn ColdStore>) {
        let _ = self.cold.set(cold);
    }

    /// The cold tier's objects, when this build and ductus.yaml give them.
    pub fn cold(&self) -> Option<&std::sync::Arc<dyn ColdStore>> {
        self.cold.get()
    }

    /// A running engine older than 1.3.6 (`engines.cold_tier` false), as `host (version)`: while
    /// one runs, nothing moves (its purge would delete a cold segment's row and leave the object).
    pub async fn cold_tier_blocked(&self) -> Result<Option<String>> {
        self.engine_without("cold_tier").await.context("looking for engines older than 1.3.6")
    }

    /// A running engine older than 1.3.8 (`engines.cold_lock` false), as `host (version)`: while
    /// one runs, nothing is locked (its purge doesn't know to leave a locked segment).
    pub async fn cold_lock_blocked(&self) -> Result<Option<String>> {
        self.engine_without("cold_lock").await.context("looking for engines older than 1.3.8")
    }

    async fn engine_without(&self, column: &'static str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT e.host || ' (' || e.version || ')' FROM engines e
             WHERE NOT e.{column} AND e.stopped_at IS NULL AND {} ORDER BY e.started_at LIMIT 1",
            super::engines::ALIVE
        )))
        .fetch_optional(&self.pool)
        .await?)
    }

    /// `interface`'s segments in cold store `store` whose lock is missing or shorter than `lock`
    /// asks, and wouldn't be over already: the next `limit` after segment `after`, by id. The
    /// mover asks when a lock is new to it, not every pass.
    pub async fn cold_to_lock(
        &self,
        interface: &str,
        store: &str,
        lock: chrono::TimeDelta,
        after: i64,
        limit: i64,
    ) -> Result<Vec<ColdToLock>> {
        sqlx::query_as(
            "SELECT id, received_from, received_to, cold_key, cold_version FROM archive_segments
             WHERE interface = $1 AND format = $2 AND cold_store = $3 AND id > $5 AND received_to + $4 > now()
               AND (lock_until IS NULL OR lock_until < received_to + $4)
             ORDER BY id LIMIT $6",
        )
        .bind(interface)
        .bind(FORMAT)
        .bind(store)
        .bind(lock)
        .bind(after)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .context("reading cold segments to lock")
    }

    /// The segment's object is held until `at.lock_until` now, as its store says.
    pub async fn mark_locked(&self, c: &ColdToLock, version: Option<&str>, until: DateTime<Utc>) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<(String, String)> = sqlx::query_as(
            "UPDATE archive_segments SET lock_until = greatest(lock_until, $3), cold_version = coalesce($4, cold_version)
             WHERE id = $1 AND received_from = $2 RETURNING interface, coalesce(cold_store, '')",
        )
        .bind(c.id)
        .bind(c.received_from)
        .bind(until)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await
        .context("marking a cold segment as locked")?;
        if let Some((interface, store)) = locked {
            let t = Tally {
                segments: 1,
                lock_until: Some(until),
                oldest: Some(c.received_from),
                newest: Some(c.received_to),
                ..Tally::default()
            };
            lifecycle::add(&mut tx, &interface, Kind::Lock, &store, &t).await?;
        }
        tx.commit().await.context("marking a cold segment as locked")?;
        Ok(())
    }

    /// Each interface's segments locked now (those with any).
    pub async fn archive_locks(&self) -> Result<Vec<ArchiveLocks>> {
        sqlx::query_as(
            "SELECT interface, count(*) AS segments, min(lock_until) AS first_release, max(lock_until) AS last_release
             FROM archive_segments WHERE lock_until > now() GROUP BY interface ORDER BY interface",
        )
        .fetch_all(&self.pool)
        .await
        .context("counting the archive's locked segments")
    }

    /// `interface`'s segments still in Postgres whose last message was received before `before`,
    /// oldest first, at most `limit`.
    pub async fn cold_candidates(
        &self,
        interface: &str,
        before: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<ColdCandidate>> {
        sqlx::query_as(
            "SELECT id, received_from, received_to, data FROM archive_segments
             WHERE interface = $1 AND format = 1 AND received_to < $2
             ORDER BY received_from, id LIMIT $3",
        )
        .bind(interface)
        .bind(before)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .context("reading segments old enough for the cold tier")
    }

    /// Segment `c` is at `at` now (written, read back and compared, its lock read back too): its row
    /// says so and its bytes leave Postgres, counted on its interface and month. False: it had
    /// moved (or gone) meanwhile, and nothing changed.
    pub async fn mark_cold(&self, interface: &str, c: &ColdCandidate, at: ColdObject<'_>) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        // The progress row first, as an archive step takes it (no deadlock with the walk).
        sqlx::query("SELECT 1 FROM archive_progress WHERE interface = $1 FOR UPDATE")
            .bind(interface)
            .execute(&mut *tx)
            .await
            .context("locking the archive's progress")?;
        let moved = sqlx::query(
            "UPDATE archive_segments SET format = $4, data = '', cold_store = $5, cold_key = $6, cold_bytes = $7,
                 cold_version = $8, lock_until = $9
             WHERE interface = $1 AND id = $2 AND received_from = $3 AND format = 1",
        )
        .bind(interface)
        .bind(c.id)
        .bind(c.received_from)
        .bind(FORMAT)
        .bind(at.store)
        .bind(at.key)
        .bind(c.data.len() as i32)
        .bind(at.version)
        .bind(at.lock_until)
        .execute(&mut *tx)
        .await
        .context("marking a segment as in the cold tier")?
        .rows_affected()
            == 1;
        if moved {
            let bytes = c.data.len() as i64;
            sqlx::query(
                "UPDATE archive_progress SET cold_segments = cold_segments + 1, cold_bytes = cold_bytes + $2,
                     updated_at = now() WHERE interface = $1",
            )
            .bind(interface)
            .bind(bytes)
            .execute(&mut *tx)
            .await
            .context("counting the cold tier")?;
            sqlx::query(
                "UPDATE archive_months SET cold_segments = cold_segments + 1, cold_bytes = cold_bytes + $3
                 WHERE month = date_trunc('month', $2 AT TIME ZONE 'UTC')::date AND interface = $1",
            )
            .bind(interface)
            .bind(c.received_from)
            .bind(bytes)
            .execute(&mut *tx)
            .await
            .context("counting the cold tier's month")?;
            let t = Tally {
                segments: 1,
                bytes,
                locked: i64::from(at.lock_until.is_some()),
                lock_until: at.lock_until,
                oldest: Some(c.received_from),
                newest: Some(c.received_to),
                ..Tally::default()
            };
            lifecycle::add(&mut tx, interface, Kind::Move, at.store, &t).await?;
        }
        tx.commit().await.context("committing a segment's move to the cold tier")?;
        Ok(moved)
    }

    /// Objects to delete from the cold tier, least tried first, at most `limit`; those that failed
    /// wait `retry` since their last try.
    pub async fn cold_deletes(&self, limit: i64, retry: chrono::TimeDelta) -> Result<Vec<ColdDelete>> {
        sqlx::query_as(
            "SELECT cold_store, cold_key, cold_version, queued_at, attempts, last_error FROM archive_cold_deletes
             WHERE tried_at IS NULL OR tried_at < now() - $2
             ORDER BY attempts, queued_at LIMIT $1",
        )
        .bind(limit)
        .bind(retry)
        .fetch_all(&self.pool)
        .await
        .context("reading the cold tier's deletes")
    }

    /// The object is deleted (or wasn't there): off the list.
    pub async fn cold_deleted(&self, store: &str, key: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let gone = sqlx::query("DELETE FROM archive_cold_deletes WHERE cold_store = $1 AND cold_key = $2")
            .bind(store)
            .bind(key)
            .execute(&mut *tx)
            .await
            .context("noting a cold object deleted")?
            .rows_affected();
        if gone > 0 {
            // `<interface>/<yyyy-mm>/<id>.dseg` (`ColdCandidate::key`).
            let interface = key.rsplitn(3, '/').nth(2).unwrap_or(key);
            let t = Tally { objects: 1, ..Tally::default() };
            lifecycle::add(&mut tx, interface, Kind::Objects, store, &t).await?;
        }
        tx.commit().await.context("noting a cold object deleted")?;
        Ok(())
    }

    /// Deleting the object failed: kept, with why, and tried again later.
    pub async fn cold_delete_failed(&self, store: &str, key: &str, error: &str) -> Result<()> {
        sqlx::query(
            "UPDATE archive_cold_deletes SET attempts = attempts + 1, tried_at = now(), last_error = $3
             WHERE cold_store = $1 AND cold_key = $2",
        )
        .bind(store)
        .bind(key)
        .bind(error)
        .execute(&self.pool)
        .await
        .context("noting a cold object's delete failed")?;
        Ok(())
    }

    /// What waits to be deleted from the cold tier.
    pub async fn cold_deletes_waiting(&self) -> Result<ColdDeletesWaiting> {
        sqlx::query_as(
            "SELECT count(*) AS objects, min(queued_at) AS oldest,
                    (SELECT last_error FROM archive_cold_deletes WHERE last_error IS NOT NULL
                     ORDER BY tried_at DESC LIMIT 1) AS last_error
             FROM archive_cold_deletes",
        )
        .fetch_one(&self.pool)
        .await
        .context("counting the cold tier's deletes")
    }
}
