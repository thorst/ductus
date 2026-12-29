//! Replay from the archive (1.3.7, migration 0060): archived messages queued again as new
//! messages (new ids, at the back of their lanes, never deduplicated), each recorded in
//! `archive_replays` with the message it came from. The official build's `POST /archive/replay`
//! drives it (`ductus_runtime::archive_replay`); this keeps the rows. `ductus replay` (1.3.7b), which
//! compares and queues nothing, reads its archived originals here too.
//!
//! Three steps, so a request can be counted before anything is queued: the candidates (the
//! archive's index, a search's filters, in arrival order), their payloads (read a segment at a
//! time, so a segment in the cold tier is fetched once), then the batch queued in one transaction.

use super::search::{Search, filters};
use super::{DestinationId, MessageRef, Store, Tier, retrying};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, QueryBuilder};
use std::collections::VecDeque;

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

/// Segments kept decompressed while messages are read in order (about 1 MB each). More than one: an
/// interface whose message types have payload windows of their own fills a segment per window at
/// once, so messages in arrival order take turns between them.
const SEGMENTS_KEPT: usize = 8;

/// The segments read last, decompressed: each is read (or fetched from the cold tier) once while
/// messages are taken in arrival order. None: gone.
#[derive(Default)]
pub struct Segments(VecDeque<(i64, Option<Vec<u8>>)>);

/// An interface's archive, as `ductus replay` needs to know it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ArchiveOf {
    pub interface: String,
    /// The first month it has anything in.
    pub first_month: chrono::NaiveDate,
    /// Some of it is in the cold tier.
    pub cold: bool,
}

/// Where an archived message is.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct Archived {
    pub message_id: i64,
    pub received_at: DateTime<Utc>,
    pub segment_id: Option<i64>,
    pub segment_from: Option<DateTime<Utc>>,
    pub seg_offset: i32,
    pub length: i32,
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
    /// segment purged meanwhile). `segments` keeps the segments read last, for the next batch.
    pub async fn replay_payloads(
        &self,
        candidates: &[ReplayCandidate],
        segments: &mut Segments,
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let mut out = Vec::with_capacity(candidates.len());
        for c in candidates {
            let segment = c.segment_id.zip(c.segment_from);
            out.push(self.payload_in(segment, c.seg_offset, c.length, segments).await?);
        }
        Ok(out)
    }

    /// The bytes at `offset` of `segment` (its id and `received_from`), read through `segments`.
    /// None: no segment, or it's gone (its payload window passed).
    async fn payload_in(
        &self,
        segment: Option<(i64, DateTime<Utc>)>,
        offset: i32,
        length: i32,
        segments: &mut Segments,
    ) -> Result<Option<Vec<u8>>> {
        let Some((id, from)) = segment else { return Ok(None) };
        let at = match segments.0.iter().position(|(kept, _)| *kept == id) {
            Some(at) => at,
            None => {
                let bytes = self.segment_bytes(id, from).await?;
                if segments.0.len() == SEGMENTS_KEPT {
                    segments.0.pop_front();
                }
                segments.0.push_back((id, bytes));
                segments.0.len() - 1
            }
        };
        let Some(bytes) = &segments.0[at].1 else { return Ok(None) };
        let (start, end) = (offset as usize, offset as usize + length as usize);
        let found = bytes.get(start..end).context("an archive index row points past its segment")?;
        Ok(Some(found.to_vec()))
    }

    /// Which of `interfaces` have an archive, for `ductus replay` (1.3.7b). Empty on a database from
    /// before the archive (a new version's binary replays before the upgrade migrates it).
    pub async fn archives_of(&self, interfaces: &[String]) -> Result<Vec<ArchiveOf>> {
        let has: bool = sqlx::query_scalar("SELECT to_regclass('archive_cold_deletes') IS NOT NULL")
            .fetch_one(&self.pool)
            .await
            .context("looking for the archive")?;
        if !has {
            return Ok(Vec::new());
        }
        sqlx::query_as(
            "SELECT p.interface, min(m.month) AS first_month, p.cold_segments > 0 AS cold
             FROM archive_progress p JOIN archive_months m ON m.interface = p.interface
             WHERE p.interface = ANY($1) GROUP BY p.interface, p.cold_segments",
        )
        .bind(interfaces)
        .fetch_all(&self.pool)
        .await
        .context("reading which interfaces have an archive")
    }

    /// `interface`'s archived messages received in `[from, to)`, in id order, duplicates left out as
    /// in `originals`: where each payload is, not the payload. Whether a message is still hot isn't
    /// asked (`ductus replay` has the hot ones beside these, and takes those).
    pub async fn archived_between(
        &self,
        interface: &str,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Archived>> {
        sqlx::query_as(
            "SELECT a.message_id, a.received_at, a.segment_id, g.received_from AS segment_from, a.seg_offset, a.length
             FROM archive_index a
             LEFT JOIN archive_segments g ON g.id = a.segment_id
                  AND g.received_from <= a.received_at AND g.received_from > a.received_at - interval '32 days'
                  AND g.received_from < $3 AND g.received_from > $2::timestamptz - interval '32 days'
             WHERE a.interface = $1 AND a.received_at >= $2 AND a.received_at < $3 AND a.status <> 4
             ORDER BY a.message_id",
        )
        .bind(interface)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await
        .context("finding archived messages to replay")
    }

    /// An archived message's payload, through `segments`. None: it's past the archive's payload window.
    pub async fn archived_payload(&self, a: &Archived, segments: &mut Segments) -> Result<Option<Vec<u8>>> {
        self.payload_in(a.segment_id.zip(a.segment_from), a.seg_offset, a.length, segments).await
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
