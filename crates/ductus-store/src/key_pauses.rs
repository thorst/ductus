//! Pauses by key (1.1): one ordering key's messages held (or quarantined) for one destination
//! while the destination goes on sending every other key's.
//!
//! Nothing changes at pause time but the `key_pauses` row: a worker that reads one of the key's
//! deliveries holds it then (`hold_for_key`, status 5) and records it in `paused_deliveries`.
//! Resuming deletes the pause and puts what it held back to pending, in one transaction; the
//! worker's hold locks the pause row, so a hold and a resume can't cross (a hold after the
//! resume finds no pause, and the worker reads its lanes again: see the runtime's `worker.rs`).

use crate::actions::newest_lanes;
use crate::{DestinationId, MessageRef, Store, retrying, span};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// A pause of one key for one destination, as stored.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct KeyPause {
    pub destination_id: DestinationId,
    /// The ordering key's value (`messages.ordering_key`).
    pub key: String,
    /// The key's messages are quarantined instead of held.
    pub quarantine: bool,
    pub reason: Option<String>,
    pub paused_by: String,
    pub paused_at: DateTime<Utc>,
    /// When it ends by itself.
    pub until: Option<DateTime<Utc>>,
}

/// What resuming a key did.
#[derive(Debug, Default)]
pub struct Resumed {
    /// The pause it ended (none: the key wasn't paused).
    pub pause: Option<KeyPause>,
    /// How many deliveries went back to pending.
    pub deliveries: u64,
}

impl Store {
    /// Pause `key` for `destination` (or change its pause: a second pause replaces the first's
    /// `quarantine`, `until` and reason, and keeps who paused it first and when).
    pub async fn pause_key(
        &self,
        destination: DestinationId,
        key: &str,
        quarantine: bool,
        reason: Option<&str>,
        by: &str,
        until: Option<DateTime<Utc>>,
    ) -> Result<KeyPause> {
        sqlx::query_as(
            "INSERT INTO key_pauses (destination_id, key, quarantine, reason, paused_by, until)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (destination_id, key) DO UPDATE
             SET quarantine = excluded.quarantine, until = excluded.until,
                 reason = coalesce(excluded.reason, key_pauses.reason)
             RETURNING destination_id, key, quarantine, reason, paused_by, paused_at, until",
        )
        .bind(destination)
        .bind(key)
        .bind(quarantine)
        .bind(reason)
        .bind(by)
        .bind(until)
        .fetch_one(&self.pool)
        .await
        .context("pausing the key")
    }

    /// The key pauses of `destinations` (all of them when empty), by destination and key.
    pub async fn key_pauses(&self, destinations: &[DestinationId]) -> Result<Vec<KeyPause>> {
        sqlx::query_as(
            "SELECT destination_id, key, quarantine, reason, paused_by, paused_at, until FROM key_pauses
             WHERE cardinality($1::int[]) = 0 OR destination_id = ANY($1)
             ORDER BY destination_id, key",
        )
        .bind(destinations)
        .fetch_all(&self.pool)
        .await
        .context("reading key pauses")
    }

    /// How many deliveries each key pause of `destinations` holds now, by (destination, key).
    pub async fn paused_counts(&self, destinations: &[DestinationId]) -> Result<Vec<(DestinationId, String, i64)>> {
        sqlx::query_as(
            "SELECT destination_id, key, count(*) FROM paused_deliveries
             WHERE destination_id = ANY($1) GROUP BY 1, 2 ORDER BY 1, 2",
        )
        .bind(destinations)
        .fetch_all(&self.pool)
        .await
        .context("counting paused deliveries")
    }

    /// Hold a pending delivery because its key is paused (status 5), if the pause is still
    /// there: true when it was held. False means the pause ended (resumed by someone, or past its
    /// `until`) since the worker last looked, and its earlier messages may be pending again,
    /// ahead of this one: the worker must read its lanes again before sending anything.
    ///
    /// One statement. The pause row is locked `FOR SHARE`: a resume deleting it waits for this to
    /// commit (and then puts this delivery back too), or this waits for the resume and finds no
    /// pause.
    pub async fn hold_for_key(&self, destination: DestinationId, key: &str, message: MessageRef) -> Result<bool> {
        let held: i64 = retrying(|| {
            sqlx::query_scalar(
                "WITH pause AS (
                     SELECT 1 FROM key_pauses WHERE destination_id = $1 AND key = $2 AND NOT quarantine FOR SHARE
                 ), held AS (
                     UPDATE deliveries SET status = 5, updated_at = now()
                     WHERE message_id = $3 AND received_at = $4 AND destination_id = $1 AND status = 0
                       AND EXISTS (SELECT 1 FROM pause)
                     RETURNING 1
                 ), recorded AS (
                     INSERT INTO paused_deliveries (destination_id, key, message_id, received_at)
                     SELECT $1, $2, $3, $4 FROM held
                     ON CONFLICT DO NOTHING
                 )
                 SELECT count(*) FROM held",
            )
            .bind(destination)
            .bind(key)
            .bind(message.id)
            .bind(message.received_at)
            .fetch_one(&self.pool)
        })
        .await
        .context("holding a delivery for its paused key")?;
        Ok(held > 0)
    }

    /// End `key`'s pause for `destination`, and put the deliveries it held back to pending, each
    /// in its key's lane of its interface's newest lanes (`ordering` may have changed while it
    /// was paused). They keep their ids, so the destination's worker sends them before anything
    /// newer of the key. Wake the destination's workers after.
    ///
    /// The messages are locked first, in id order, as settling locks them (see `resend`). Also
    /// puts back what a key pause held when there's no pause any more (none should be).
    pub async fn resume_key(&self, destination: DestinationId, key: &str) -> Result<Resumed> {
        retrying(|| async {
            let mut tx = self.pool.begin().await.context("starting transaction")?;
            // First: a worker's hold waits for this, or finds it gone.
            let pause: Option<KeyPause> = sqlx::query_as(
                "DELETE FROM key_pauses WHERE destination_id = $1 AND key = $2
                 RETURNING destination_id, key, quarantine, reason, paused_by, paused_at, until",
            )
            .bind(destination)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .context("ending the key's pause")?;
            let held: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "DELETE FROM paused_deliveries WHERE destination_id = $1 AND key = $2 RETURNING message_id, received_at",
            )
            .bind(destination)
            .bind(key)
            .fetch_all(&mut *tx)
            .await
            .context("reading what the pause held")?;
            let (ids, times): (Vec<i64>, Vec<DateTime<Utc>>) = held.into_iter().unzip();
            let Some((first, last)) = span(&times) else {
                tx.commit().await.context("committing the resume")?;
                return anyhow::Ok(Resumed { pause, deliveries: 0 });
            };
            let locked: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "SELECT id, received_at FROM messages
                 WHERE (id, received_at) IN (SELECT * FROM unnest($1::bigint[], $2::timestamptz[]))
                   AND received_at BETWEEN $3 AND $4
                 ORDER BY id FOR UPDATE",
            )
            .bind(&ids)
            .bind(&times)
            .bind(first)
            .bind(last)
            .fetch_all(&mut *tx)
            .await
            .context("locking messages")?;
            let (ids, times): (Vec<i64>, Vec<DateTime<Utc>>) = locked.into_iter().unzip();
            let (lane_ids, lanes) = newest_lanes(&mut tx, &ids, first, last).await?;
            let deliveries = sqlx::query(
                "UPDATE deliveries d SET status = 0, partition_key = l.lane, updated_at = now()
                 FROM unnest($1::bigint[], $2::timestamptz[]) AS m(id, received_at)
                 JOIN unnest($3::bigint[], $4::int[]) AS l(id, lane) ON l.id = m.id
                 WHERE d.message_id = m.id AND d.received_at = m.received_at AND d.destination_id = $5
                   AND d.status = 5 AND d.received_at BETWEEN $6 AND $7",
            )
            .bind(&ids)
            .bind(&times)
            .bind(&lane_ids)
            .bind(&lanes)
            .bind(destination)
            .bind(first)
            .bind(last)
            .execute(&mut *tx)
            .await
            .context("putting the key's deliveries back to pending")?
            .rows_affected();
            // The message's own lane follows (as a resend's does), so a destination added later
            // finds it in a lane that is read.
            sqlx::query(
                "UPDATE messages m SET partition_key = l.lane
                 FROM unnest($1::bigint[], $2::int[]) AS l(id, lane)
                 WHERE m.id = l.id AND m.received_at BETWEEN $3 AND $4 AND m.id = ANY($1) AND m.partition_key <> l.lane",
            )
            .bind(&lane_ids)
            .bind(&lanes)
            .bind(first)
            .bind(last)
            .execute(&mut *tx)
            .await
            .context("moving messages to the newest lanes")?;
            tx.commit().await.context("committing the resume")?;
            anyhow::Ok(Resumed { pause, deliveries })
        })
        .await
    }
}
