//! Replay from the archive (1.3.7, migration 0060): archived messages queued again as new
//! messages (new ids, at the back of their lanes, never deduplicated), each recorded in
//! `archive_replays` with the message it came from. The official build's `POST /archive/replay`
//! drives it (`ductus_runtime::archive_replay`); this keeps the rows.
//!
//! Three steps, so a request can be counted before anything is queued: the candidates (the
//! archive's index, a search's filters, in arrival order), their payloads (read a segment at a
//! time, so a segment in the cold tier is fetched once), then the batch queued in one transaction.

use super::search::{Search, filters};
use super::{DestinationId, MessageRef, Store, Tier, retrying};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, QueryBuilder};

/// The most messages one replay request queues: a longer period is refused with its count (split
/// it by time), as a period resend's is (`MAX_PERIOD_RESEND`).
pub const MAX_REPLAY: i64 = 100_000;

/// An archived message a replay's filters found.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReplayCandidate {
    pub interface: String,
    pub message_id: i64,
    pub received_at: DateTime<Utc>,
    pub ordering_key: Option<String>,
    pub control_id: Option<String>,
    pub message_type: Option<String>,
    /// Its segment, and the segment's `received_from` (which finds its month). None: archived
    /// without its payload, or its payload window has passed: it can't be replayed.
    pub segment_id: Option<i64>,
    pub segment_from: Option<DateTime<Utc>>,
    pub seg_offset: i32,
    pub length: i32,
    /// Still in the hot store (its partition not dropped yet): resend it instead.
    pub hot: bool,
    /// How many times it was replayed before (`archive_replays`).
    pub replayed: i64,
}

impl ReplayCandidate {
    /// Its payload is still in the archive.
    pub fn payload_kept(&self) -> bool {
        self.segment_from.is_some()
    }

    pub fn original(&self) -> MessageRef {
        MessageRef { id: self.message_id, received_at: self.received_at }
    }
}

/// One archived message to queue again, its keys read from its payload for the interface it goes
/// to.
#[derive(Debug, Clone, Copy)]
pub struct ReplayCopy<'a> {
    pub original: &'a ReplayCandidate,
    pub partition_key: i32,
    pub ordering_key: Option<&'a str>,
    pub control_id: Option<&'a str>,
    pub payload: &'a [u8],
}

/// A batch of copies, all to one interface and the same destinations.
#[derive(Debug, Clone, Copy)]
pub struct ReplayBatch<'a> {
    pub to_interface: &'a str,
    pub tier: Tier,
    pub destinations: &'a [DestinationId],
    /// The request's audit row (`archive.replay`), recorded with each copy.
    pub audit_id: Option<i64>,
    pub copies: &'a [ReplayCopy<'a>],
}

/// Where a message replayed from the archive came from, as its page says it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReplayedFrom {
    pub at: DateTime<Utc>,
    pub interface: String,
    pub message_id: i64,
    pub received_at: DateTime<Utc>,
    pub audit_id: Option<i64>,
}

impl Store {
    /// The archive's messages that `s` finds (its index filters; never a content scan), oldest
    /// first, at most `limit` (ask for one more to know there are more). Hot or not, payload kept
    /// or not: the caller counts what can't go and why.
    pub async fn replay_candidates(&self, s: &Search, limit: i64) -> Result<Vec<ReplayCandidate>> {
        // The filters name `archive_index`'s columns bare; `archive_segments` has some of the
        // same names, so they're applied inside, before the join.
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT a.interface, a.message_id, a.received_at, a.ordering_key, a.control_id, a.message_type,
                    a.segment_id, g.received_from AS segment_from, a.seg_offset, a.length,
                    EXISTS (SELECT 1 FROM messages m WHERE m.id = a.message_id AND m.received_at = a.received_at) AS hot,
                    (SELECT count(*) FROM archive_replays r
                     WHERE r.interface = a.interface AND r.message_id = a.message_id AND r.received_at = a.received_at) AS replayed
             FROM (SELECT * FROM archive_index WHERE true",
        );
        filters(&mut q, s, "");
        q.push(
            ") a
             LEFT JOIN archive_segments g ON g.id = a.segment_id
                  AND g.received_from <= a.received_at AND g.received_from > a.received_at - interval '32 days'
             ORDER BY a.received_at, a.message_id LIMIT ",
        )
        .push_bind(limit);
        q.build_query_as().fetch_all(&self.pool).await.context("finding the archived messages to replay")
    }

    /// The payloads of `candidates`, in their order: None for one whose payload is gone (its
    /// segment purged meanwhile). Each segment is read once, in Postgres or the cold tier, as long
    /// as its messages come together (arrival order keeps them together).
    pub async fn replay_payloads(&self, candidates: &[ReplayCandidate]) -> Result<Vec<Option<Vec<u8>>>> {
        let mut out = Vec::with_capacity(candidates.len());
        let mut segment: Option<(i64, Option<Vec<u8>>)> = None;
        for c in candidates {
            let (Some(id), Some(from)) = (c.segment_id, c.segment_from) else {
                out.push(None);
                continue;
            };
            if segment.as_ref().is_none_or(|(s, _)| *s != id) {
                segment = Some((id, self.segment_bytes(id, from).await?));
            }
            let bytes = segment.as_ref().and_then(|(_, b)| b.as_deref());
            let (start, end) = (c.seg_offset as usize, c.seg_offset as usize + c.length as usize);
            out.push(match bytes {
                Some(b) => Some(b.get(start..end).context("an archive index row points past its segment")?.to_vec()),
                None => None,
            });
        }
        Ok(out)
    }

    /// Queue `b`'s copies as new messages (new ids, at the back of their lanes, never
    /// deduplicated) for `b.destinations`, each recorded in `archive_replays`. One transaction:
    /// all of the batch or none. Answers the new messages, in the batch's order.
    pub async fn queue_replays(&self, b: ReplayBatch<'_>) -> Result<Vec<MessageRef>> {
        if b.copies.is_empty() {
            return Ok(Vec::new());
        }
        let lanes: Vec<i32> = b.copies.iter().map(|c| c.partition_key).collect();
        let keys: Vec<Option<&str>> = b.copies.iter().map(|c| c.ordering_key).collect();
        let controls: Vec<Option<&str>> = b.copies.iter().map(|c| c.control_id).collect();
        let payloads: Vec<&[u8]> = b.copies.iter().map(|c| c.payload).collect();
        let interfaces: Vec<&str> = b.copies.iter().map(|c| c.original.interface.as_str()).collect();
        let ids: Vec<i64> = b.copies.iter().map(|c| c.original.message_id).collect();
        let ats: Vec<DateTime<Utc>> = b.copies.iter().map(|c| c.original.received_at).collect();
        retrying(|| async {
            // `ord` keeps the batch's order: the copies' ids follow it, so a lane sends them in
            // the order they first arrived.
            let rows: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "WITH src AS (
                     SELECT * FROM unnest($2::int[], $3::text[], $4::text[], $5::bytea[], $8::text[], $9::bigint[],
                                          $10::timestamptz[]) WITH ORDINALITY
                         AS s(lane, ordering_key, control_id, payload, interface, message_id, received_at, ord)
                 ), m AS (
                     INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, tier)
                     SELECT $1, lane, ordering_key, control_id, payload, 0, $6 FROM src ORDER BY ord
                     RETURNING id, received_at, partition_key
                 ), numbered AS (
                     SELECT id, received_at, row_number() OVER (ORDER BY id) AS ord FROM m
                 ), queued AS (
                     INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier)
                     SELECT m.id, m.received_at, d, m.partition_key, $6 FROM m, unnest($7::int[]) d
                 ), recorded AS (
                     INSERT INTO archive_replays (interface, message_id, received_at, to_interface, copy_id,
                                                  copy_received_at, audit_id)
                     SELECT src.interface, src.message_id, src.received_at, $1, n.id, n.received_at, $11
                     FROM src JOIN numbered n ON n.ord = src.ord
                 )
                 SELECT id, received_at FROM numbered ORDER BY ord",
            )
            .bind(b.to_interface)
            .bind(&lanes)
            .bind(&keys)
            .bind(&controls)
            .bind(&payloads)
            .bind(b.tier)
            .bind(b.destinations)
            .bind(&interfaces)
            .bind(&ids)
            .bind(&ats)
            .bind(b.audit_id)
            .fetch_all(&self.pool)
            .await
            .context("queueing the replayed messages")?;
            anyhow::Ok(rows.into_iter().map(|(id, received_at)| MessageRef { id, received_at }).collect())
        })
        .await
    }

    /// Where message `id` came from, if a replay from the archive queued it.
    pub async fn replayed_from(&self, id: i64) -> Result<Option<ReplayedFrom>> {
        sqlx::query_as(
            "SELECT at, interface, message_id, received_at, audit_id FROM archive_replays WHERE copy_id = $1
             ORDER BY id DESC LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .context("reading where a message was replayed from")
    }
}
