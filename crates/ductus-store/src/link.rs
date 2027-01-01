//! What a receiving Ductus link keeps (migration 0037, `docs/link-protocol.md`): the streams it
//! takes and the link id of every message they brought, written in the message's own
//! transaction, so a message sent again is recognized and stored once.

use crate::{BEGIN_RELAXED, Batch, MessageRef, Store};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// A message's link id in its stream, and when the sending engine received it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkId {
    pub lane: i32,
    pub id: i64,
    pub resend: i32,
    pub sent_received_at: DateTime<Utc>,
    /// Where its journey began, when the sending engine had it over a link too (a relay).
    pub first: Option<LinkFirst>,
    /// What the engines on its way signed (the link's `provenance.steps`, as JSON).
    pub provenance: Option<String>,
}

/// The engine that first received a relayed message: its name, the message's id there and when.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkFirst {
    pub engine: String,
    pub id: i64,
    pub received_at: DateTime<Utc>,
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
    /// Where its journey began, when the sending engine had it over a link too (since 1.1.7;
    /// none: the sending engine received it first).
    pub first_engine: Option<String>,
    pub first_id: Option<i64>,
    pub first_received_at: Option<DateTime<Utc>>,
    /// What the engines on its way signed, as JSON (since 1.4.12; none: it came unsigned).
    pub provenance: Option<String>,
}

impl LinkOrigin {
    /// The engine that received it first, its id there and when: the sending engine's, unless it
    /// was relayed.
    pub fn first(&self) -> LinkFirst {
        match (&self.first_engine, self.first_id, self.first_received_at) {
            (Some(engine), Some(id), Some(received_at)) => LinkFirst { engine: engine.clone(), id, received_at },
            _ => LinkFirst { engine: self.engine.clone(), id: self.id, received_at: self.sent_received_at },
        }
    }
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
                "INSERT INTO link_received (stream, lane, id, resend, message_id, received_at, sent_received_at,
                                            first_engine, first_id, first_received_at, provenance)
                 SELECT $1, * FROM unnest($2::int[], $3::bigint[], $4::int[], $5::bigint[], $6::timestamptz[], $7::timestamptz[],
                                          $8::text[], $9::bigint[], $10::timestamptz[], $11::text[])",
            )
            .bind(stream)
            .bind(new.iter().map(|(i, _)| i.lane).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.id).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.resend).collect::<Vec<_>>())
            .bind(new.iter().map(|(_, m)| m.id).collect::<Vec<_>>())
            .bind(new.iter().map(|(_, m)| m.received_at).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.sent_received_at).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.first.as_ref().map(|f| f.engine.clone())).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.first.as_ref().map(|f| f.id)).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.first.as_ref().map(|f| f.received_at)).collect::<Vec<_>>())
            .bind(new.iter().map(|(i, _)| i.provenance.clone()).collect::<Vec<_>>())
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
            "SELECT s.engine, s.sender_interface AS interface, r.id, r.sent_received_at, r.resend,
                    r.first_engine, r.first_id, r.first_received_at, r.provenance
             FROM link_received r JOIN link_streams s ON s.key = r.stream
             WHERE r.message_id = $1",
        )
        .bind(message)
        .fetch_optional(&self.pool)
        .await
        .context("reading where the message came from")
    }

    /// Keep the certificates messages were signed with, each once.
    pub async fn keep_link_certificates(&self, chains: &[(String, Vec<Vec<u8>>)]) -> Result<()> {
        for (fingerprint, chain) in chains {
            sqlx::query(
                "INSERT INTO link_certificates (fingerprint, chain) VALUES ($1, $2) ON CONFLICT (fingerprint) DO NOTHING",
            )
            .bind(fingerprint)
            .bind(chain)
            .execute(&self.pool)
            .await
            .context("keeping a link's certificate")?;
        }
        Ok(())
    }

    /// The certificates kept under `fingerprints`.
    pub async fn link_certificates(&self, fingerprints: &[String]) -> Result<Vec<(String, Vec<Vec<u8>>)>> {
        sqlx::query_as("SELECT fingerprint, chain FROM link_certificates WHERE fingerprint = ANY($1)")
            .bind(fingerprints)
            .fetch_all(&self.pool)
            .await
            .context("reading the certificates a message was signed with")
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

    /// Pause interface `interface`'s links (by `by`, the API token's name): its sending engines
    /// hold their messages until `until` (none: until it's resumed). Pausing a paused interface
    /// again keeps when and by whom; a reason or an end given replaces the one before. A pause
    /// past its end counts as none, so pausing again starts a new one.
    pub async fn pause_link(
        &self,
        interface: &str,
        by: &str,
        reason: Option<&str>,
        until: Option<DateTime<Utc>>,
    ) -> Result<LinkPauseRow> {
        sqlx::query_as(
            "INSERT INTO interface_activity AS a (interface, link_paused_at, link_paused_by, link_pause_reason, link_paused_until)
             VALUES ($1, now(), $2, $3, $4)
             ON CONFLICT (interface) DO UPDATE SET
                 link_paused_at = CASE WHEN a.link_paused_at IS NULL OR a.link_paused_until <= now()
                                       THEN now() ELSE a.link_paused_at END,
                 link_paused_by = CASE WHEN a.link_paused_at IS NULL OR a.link_paused_until <= now()
                                       THEN $2 ELSE a.link_paused_by END,
                 link_pause_reason = CASE WHEN a.link_paused_at IS NULL OR a.link_paused_until <= now()
                                          THEN $3 ELSE coalesce($3, a.link_pause_reason) END,
                 link_paused_until = CASE WHEN a.link_paused_at IS NULL OR a.link_paused_until <= now()
                                          THEN $4 ELSE coalesce($4, a.link_paused_until) END,
                 updated_at = now()
             RETURNING link_paused_at, link_paused_by, link_pause_reason, link_paused_until",
        )
        .bind(interface)
        .bind(by)
        .bind(reason)
        .bind(until)
        .fetch_one(&self.pool)
        .await
        .context("pausing the interface's links")
    }

    /// End interface `interface`'s link pause; returns the pause it ended (empty if it wasn't
    /// paused, or its pause had already ended at its `until`).
    pub async fn unpause_link(&self, interface: &str) -> Result<LinkPauseRow> {
        let ended: Option<LinkPauseRow> = sqlx::query_as(
            "UPDATE interface_activity a
             SET link_paused_at = NULL, link_paused_by = NULL, link_pause_reason = NULL, link_paused_until = NULL,
                 updated_at = now()
             FROM (SELECT * FROM interface_activity WHERE interface = $1 FOR UPDATE) old
             WHERE a.interface = old.interface
             RETURNING old.link_paused_at, old.link_paused_by, old.link_pause_reason, old.link_paused_until",
        )
        .bind(interface)
        .fetch_optional(&self.pool)
        .await
        .context("resuming the interface's links")?;
        Ok(ended.map(LinkPauseRow::current).unwrap_or_default())
    }

    /// Every interface's link pause still on (a pause past its `until` is left out): what a
    /// receiving engine's link listener reads when it starts.
    pub async fn link_pauses(&self) -> Result<Vec<(String, LinkPauseRow)>> {
        #[derive(sqlx::FromRow)]
        struct Row {
            interface: String,
            #[sqlx(flatten)]
            pause: LinkPauseRow,
        }
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT interface, link_paused_at, link_paused_by, link_pause_reason, link_paused_until
             FROM interface_activity
             WHERE link_paused_at IS NOT NULL AND (link_paused_until IS NULL OR link_paused_until > now())",
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the interfaces' link pauses")?;
        Ok(rows.into_iter().map(|r| (r.interface, r.pause)).collect())
    }
}

/// A link-sourced interface's pause as stored (migration 0039): all `None` when not paused.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct LinkPauseRow {
    pub link_paused_at: Option<DateTime<Utc>>,
    pub link_paused_by: Option<String>,
    pub link_pause_reason: Option<String>,
    /// When it ends by itself (none: when someone resumes it).
    pub link_paused_until: Option<DateTime<Utc>>,
}

impl LinkPauseRow {
    /// The row as it stands now: a pause past its `until` is no pause.
    fn current(self) -> Self {
        match self.link_paused_until {
            Some(until) if until <= Utc::now() => Self::default(),
            _ => self,
        }
    }
}
