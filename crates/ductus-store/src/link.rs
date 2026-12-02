//! What a receiving Ductus link keeps (migration 0037, `docs/link-protocol.md`): the streams it
//! takes and the link id of every message they brought, written in the message's own
//! transaction, so a message sent again is recognized and stored once.

use crate::{BEGIN_RELAXED, Batch, MessageRef, Store};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// A message's link id in its stream, and when the sending engine received it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkId {
    pub lane: i32,
    pub id: i64,
    pub resend: i32,
    pub sent_received_at: DateTime<Utc>,
}

impl LinkId {
    fn key(&self) -> (i32, i64, i32) {
        (self.lane, self.id, self.resend)
    }
}

/// What became of one message of a link's batch.
#[derive(Debug, Clone, Copy)]
pub enum LinkStored {
    /// Stored here now (possibly as the receiving interface's own duplicate, by its dedupe keys:
    /// stored either way, so acknowledged as stored).
    Stored(MessageRef),
    /// Its link id was already known: stored before, not again.
    Known,
}

/// Where a message stored by a link came from.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct LinkOrigin {
    /// The sending engine (its certificate's name).
    pub engine: String,
    /// The sending interface, when its messages named it.
    pub interface: Option<String>,
    /// The message's id on the sending engine, and when that engine received it.
    pub id: i64,
    pub sent_received_at: DateTime<Utc>,
    /// How many times a person there had resent it (0: the first time).
    pub resend: i32,
}

impl Store {
    /// The key of the stream `stream` from engine `engine` to interface `interface`, made on its
    /// first connection. Read first: the row almost always exists (an upsert's conflict check
    /// costs more than a read at every reconnect).
    pub async fn link_stream(
        &self,
        engine: &str,
        stream: &str,
        interface: &str,
        sender_interface: Option<&str>,
    ) -> Result<i32> {
        let known: Option<i32> = sqlx::query_scalar(
            "UPDATE link_streams SET last_seen = now(), sender_interface = COALESCE($4, sender_interface)
             WHERE engine = $1 AND stream = $2 AND interface = $3 RETURNING key",
        )
        .bind(engine)
        .bind(stream)
        .bind(interface)
        .bind(sender_interface)
        .fetch_optional(&self.pool)
        .await
        .context("reading the link's stream")?;
        if let Some(key) = known {
            return Ok(key);
        }
        sqlx::query_scalar(
            "INSERT INTO link_streams (engine, stream, interface, sender_interface) VALUES ($1, $2, $3, $4)
             ON CONFLICT (engine, stream, interface) DO UPDATE SET last_seen = now()
             RETURNING key",
        )
        .bind(engine)
        .bind(stream)
        .bind(interface)
        .bind(sender_interface)
        .fetch_one(&self.pool)
        .await
        .context("recording the link's stream")
    }

    /// Store a link's batch (one stream's messages, in the order they came, `ids` beside
    /// `batch.messages`) in one transaction: the ones whose link id is known are left out
    /// (`Known`), the rest stored with their ids. Two connections of one stream (a sender that
    /// reconnected while its old connection still commits) take turns, so a message can't be
    /// stored by both. Fails as a whole: then nothing of the batch was stored.
    pub async fn insert_link_batch(&self, stream: i32, batch: &Batch<'_>, ids: &[LinkId]) -> Result<Vec<LinkStored>> {
        anyhow::ensure!(ids.len() == batch.messages.len(), "a link id for each message");
        let mut tx = if batch.relaxed { self.pool.begin_with(BEGIN_RELAXED).await } else { self.pool.begin().await }
            .context("starting transaction")?;
        // One stream at a time: its id check and its inserts can't interleave with another
        // connection's of the same stream.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('ductus link stream'), $1)")
            .bind(stream)
            .execute(&mut *tx)
            .await
            .context("taking the stream's turn")?;
        let lanes: Vec<i32> = ids.iter().map(|i| i.lane).collect();
        let numbers: Vec<i64> = ids.iter().map(|i| i.id).collect();
        let resends: Vec<i32> = ids.iter().map(|i| i.resend).collect();
        let known: Vec<(i32, i64, i32)> = sqlx::query_as(
            "SELECT lane, id, resend FROM link_received
             WHERE stream = $1 AND (lane, id, resend) IN (SELECT * FROM unnest($2::int[], $3::bigint[], $4::int[]))",
        )
        .bind(stream)
        .bind(&lanes)
        .bind(&numbers)
        .bind(&resends)
        .fetch_all(&mut *tx)
        .await
        .context("looking up the link's ids")?;
        let mut seen: std::collections::HashSet<(i32, i64, i32)> = known.into_iter().collect();
        // Known before, or earlier in this batch (a peer shouldn't send one twice, but if it does,
        // it's stored once).
        let fresh: Vec<bool> = ids.iter().map(|i| seen.insert(i.key())).collect();
        let messages = batch.messages.iter().zip(&fresh).filter(|(_, f)| **f).map(|(m, _)| m.clone()).collect();
        let stored = crate::insert_batch_stored_in(&mut tx, &Batch { messages, ..*batch }).await?;
        let new: Vec<(&LinkId, &MessageRef)> =
            ids.iter().zip(&fresh).filter(|(_, f)| **f).map(|(i, _)| i).zip(stored.iter().map(|(_, m)| m)).collect();
        if !new.is_empty() {
            sqlx::query(
                "INSERT INTO link_received (stream, lane, id, resend, message_id, received_at, sent_received_at)
                 SELECT $1, * FROM unnest($2::int[], $3::bigint[], $4::int[], $5::bigint[], $6::timestamptz[], $7::timestamptz[])",
            )
            .bind(stream)
            .bind(new.iter().map(|(i, _)| i.lane).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.id).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.resend).collect::<Vec<_>>())
            .bind(new.iter().map(|(_, m)| m.id).collect::<Vec<_>>())
            .bind(new.iter().map(|(_, m)| m.received_at).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.sent_received_at).collect::<Vec<_>>())
            .execute(&mut *tx)
            .await
            .context("recording the link's ids")?;
        }
        tx.commit().await.context("committing the link's batch")?;
        let mut stored = stored.into_iter().map(|(_, m)| m);
        Ok(fresh
            .into_iter()
            .map(
                |f| {
                    if f {
                        LinkStored::Stored(stored.next().expect("one per fresh message"))
                    } else {
                        LinkStored::Known
                    }
                },
            )
            .collect())
    }

    /// Where message `message` came from, when a link brought it.
    pub async fn link_origin(&self, message: i64) -> Result<Option<LinkOrigin>> {
        sqlx::query_as(
            "SELECT s.engine, s.sender_interface AS interface, r.id, r.sent_received_at, r.resend
             FROM link_received r JOIN link_streams s ON s.key = r.stream
             WHERE r.message_id = $1",
        )
        .bind(message)
        .fetch_optional(&self.pool)
        .await
        .context("reading where the message came from")
    }

    /// Forget the link ids of messages stored before `before`, at most `limit` at a time (a
    /// big table's purge in small steps, so no statement holds it long). Returns how many went.
    pub async fn purge_link_received(&self, before: DateTime<Utc>, limit: i64) -> Result<u64> {
        let result = sqlx::query(
            "DELETE FROM link_received WHERE ctid = ANY(ARRAY(
                 SELECT ctid FROM link_received WHERE received_at < $1 LIMIT $2))",
        )
        .bind(before)
        .bind(limit)
        .execute(&self.pool)
        .await
        .context("forgetting old link ids")?;
        Ok(result.rows_affected())
    }
}
