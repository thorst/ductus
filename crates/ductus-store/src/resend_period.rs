//! Sending a period again to one destination (`ductus resend`): what it quarantined, what it
//! didn't get (quarantined, filtered, or no delivery at all: the backfill of a destination added
//! later), or everything, chosen by period and optionally one ordering key. In batches, each its
//! own transaction, so a large one never holds thousands of message locks at once; one audit row
//! for the whole request.

use crate::actions::{Actor, newest_lanes};
use crate::audit::{self, Audit};
use crate::{DestinationId, Store, retrying, span};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::json;

/// At most this many messages per request: a larger period is refused with its count, to be
/// split. Putting them back is quick (20,000 took 1.5 s on a desktop, 1.1.2); sending them is what
/// takes time, at the destination's own pace, ahead of its new messages
/// (`docs/nuances/resend.md`), and a cap keeps one request from queueing a day's work there.
pub const MAX_PERIOD_RESEND: usize = 100_000;

/// Messages per transaction.
const BATCH: usize = 500;

/// Which deliveries of the period to send again. Pending deliveries and the ones a key pause holds
/// are never touched (they will be sent anyway), and duplicates never sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// What the destination quarantined (the quarantine screen's resend, by period).
    Quarantined,
    /// Everything the destination didn't get: quarantined, filtered, or no delivery at all.
    Missing,
    /// Sent too: the receiver lost what it got.
    All,
}

impl Which {
    /// The delivery statuses it sends again.
    fn statuses(self) -> &'static [i16] {
        match self {
            Which::Quarantined => &[3],
            Which::Missing => &[2, 3],
            Which::All => &[1, 2, 3],
        }
    }

    /// Whether messages with no delivery for the destination get one.
    fn adds(self) -> bool {
        self != Which::Quarantined
    }

    pub fn label(self) -> &'static str {
        match self {
            Which::Quarantined => "quarantined",
            Which::Missing => "missing",
            Which::All => "all",
        }
    }
}

/// The period, destination and key to send again.
#[derive(Debug, Clone, Copy)]
pub struct PeriodResend<'a> {
    pub interface: &'a str,
    /// A configured destination of `interface` (a removed one's deliveries would never be sent).
    pub destination: DestinationId,
    /// Received at or after.
    pub since: DateTime<Utc>,
    /// Received before.
    pub until: DateTime<Utc>,
    pub which: Which,
    /// Only messages with this ordering key.
    pub key: Option<&'a str>,
}

/// What a period resend sends (or sent), by what each delivery was.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub quarantined: u64,
    pub filtered: u64,
    pub sent: u64,
    /// Messages with no delivery for the destination (it was added after them).
    pub none: u64,
}

impl Counts {
    /// Messages: one delivery each.
    pub fn messages(&self) -> u64 {
        self.quarantined + self.filtered + self.sent + self.none
    }

    fn add(&mut self, status: Option<i16>) {
        match status {
            Some(3) => self.quarantined += 1,
            Some(2) => self.filtered += 1,
            Some(1) => self.sent += 1,
            _ => self.none += 1,
        }
    }
}

/// What a period resend did.
#[derive(Debug, Clone)]
pub enum PeriodResent {
    /// More than `MAX_PERIOD_RESEND` messages: nothing was done. The counts say how many.
    TooMany(Counts),
    Done(Counts),
}

/// The messages of the period that would go (a constant: the only text formatted into SQL here), and what their delivery is (none: no delivery).
/// `$1` interface, `$2` destination, `$3`/`$4` the period, `$5` key, `$6` statuses, `$7` adds.
const CHOSEN: &str = "FROM messages m
     LEFT JOIN deliveries d ON d.message_id = m.id AND d.received_at = m.received_at AND d.tier = m.tier
                           AND d.destination_id = $2 AND d.received_at >= $3 AND d.received_at < $4
     WHERE m.interface = $1 AND m.received_at >= $3 AND m.received_at < $4 AND m.status <> 4
       AND ($5::text IS NULL OR m.ordering_key = $5)
       AND (d.status = ANY($6) OR (d.message_id IS NULL AND $7))";

impl Store {
    /// What `resend_period` would send, without changing anything (`--dry-run`, the Preview).
    pub async fn resend_period_counts(&self, r: &PeriodResend<'_>) -> Result<Counts> {
        let (quarantined, filtered, sent, none): (i64, i64, i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FILTER (WHERE d.status = 3), count(*) FILTER (WHERE d.status = 2),
                    count(*) FILTER (WHERE d.status = 1), count(*) FILTER (WHERE d.message_id IS NULL) {CHOSEN}"
        )))
        .bind(r.interface)
        .bind(r.destination)
        .bind(r.since)
        .bind(r.until)
        .bind(r.key)
        .bind(r.which.statuses())
        .bind(r.which.adds())
        .fetch_one(&self.pool)
        .await
        .context("counting what the period would send")?;
        Ok(Counts { quarantined: quarantined as u64, filtered: filtered as u64, sent: sent as u64, none: none as u64 })
    }

    /// Send a period's messages again to one destination, in batches of 500 in id order, each
    /// its own transaction: as `resend` (messages locked in id order, newest lanes, each delivery
    /// recorded in `message_actions` with what it was), and with `Which::Missing`/`All`, a delivery
    /// inserted where the message has none (recorded with no previous status). `woken` gets each
    /// batch's lanes as it commits, so the destination's workers start on it while the rest is
    /// put back. One audit row (`destination.resend`, subject `label`) says what was asked and,
    /// at the end, what was done; a batch that fails stops it there, and the audit row says so.
    pub async fn resend_period(
        &self,
        r: &PeriodResend<'_>,
        label: &str,
        by: Actor<'_>,
        mut woken: impl FnMut(&[i32]),
    ) -> Result<PeriodResent> {
        let chosen: Vec<(i64, DateTime<Utc>)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT m.id, m.received_at {CHOSEN} ORDER BY m.id LIMIT $8")))
                .bind(r.interface)
                .bind(r.destination)
                .bind(r.since)
                .bind(r.until)
                .bind(r.key)
                .bind(r.which.statuses())
                .bind(r.which.adds())
                .bind(MAX_PERIOD_RESEND as i64 + 1)
                .fetch_all(&self.pool)
                .await
                .context("choosing what the period sends")?;
        if chosen.len() > MAX_PERIOD_RESEND {
            return Ok(PeriodResent::TooMany(self.resend_period_counts(r).await?));
        }
        if chosen.is_empty() {
            return Ok(PeriodResent::Done(Counts::default()));
        }
        let asked = json!({
            "destination": label, "which": r.which.label(), "since": r.since.to_rfc3339(), "until": r.until.to_rfc3339(),
            "key": r.key, "reason": by.reason, "messages": chosen.len(),
        });
        let mut conn = self.pool.acquire().await.context("connecting")?;
        let audit_id = audit::insert(
            &mut conn,
            &Audit::new(by.by, "destination.resend").subject(label).interface(r.interface).detail(asked.clone()),
        )
        .await?;
        drop(conn);
        let mut done = Counts::default();
        let mut failed = None;
        for batch in chosen.chunks(BATCH) {
            match self.resend_period_batch(r, batch, by, audit_id).await {
                Ok((counts, lanes)) => {
                    done.quarantined += counts.quarantined;
                    done.filtered += counts.filtered;
                    done.sent += counts.sent;
                    done.none += counts.none;
                    woken(&lanes);
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        let mut detail = asked;
        detail["done"] = json!({
            "quarantined": done.quarantined, "filtered": done.filtered, "sent": done.sent, "none": done.none,
        });
        if let Some(e) = &failed {
            detail["stopped"] = json!(format!("{e:#}"));
        }
        sqlx::query("UPDATE audit_log SET detail = $2::text::jsonb, outcome = $3 WHERE id = $1")
            .bind(audit_id)
            .bind(detail.to_string())
            .bind(if failed.is_some() { "failed" } else { "ok" })
            .execute(&self.pool)
            .await
            .context("completing the audit row")?;
        match failed {
            Some(e) => Err(e.context(format!("stopped after {} messages", done.messages()))),
            None => Ok(PeriodResent::Done(done)),
        }
    }

    /// One batch of `resend_period`: returns what it sent again, by what each was, and the lanes.
    async fn resend_period_batch(
        &self,
        r: &PeriodResend<'_>,
        batch: &[(i64, DateTime<Utc>)],
        by: Actor<'_>,
        audit_id: i64,
    ) -> Result<(Counts, Vec<i32>)> {
        let ids: Vec<i64> = batch.iter().map(|(id, _)| *id).collect();
        retrying(|| async {
            let mut tx = self.pool.begin().await.context("starting transaction")?;
            let locked: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "SELECT id, received_at FROM messages WHERE id = ANY($1) AND status <> 4 ORDER BY id FOR UPDATE",
            )
            .bind(&ids)
            .fetch_all(&mut *tx)
            .await
            .context("locking messages")?;
            let times: Vec<DateTime<Utc>> = locked.iter().map(|(_, t)| *t).collect();
            let Some((first, last)) = span(&times) else { return Ok((Counts::default(), Vec::new())) };
            let (lane_ids, lanes) = newest_lanes(&mut tx, &ids, first, last).await?;
            // Checked again under the locks: a worker or a person may have changed one since.
            let previous: Vec<(i64, Option<i16>)> = sqlx::query_as(
                "WITH lane AS (
                     SELECT * FROM unnest($1::bigint[], $2::int[]) AS l(id, lane)
                 ), old AS (
                     SELECT d.message_id, d.received_at, d.destination_id, d.status, d.attempts, d.last_error,
                            d.output, d.code_version
                     FROM deliveries d
                     WHERE d.message_id = ANY($1) AND d.received_at BETWEEN $3 AND $4 AND d.destination_id = $5
                       AND d.status = ANY($6)
                     ORDER BY d.message_id
                     FOR UPDATE
                 ), reset AS (
                     UPDATE deliveries d
                     SET status = 0, attempts = 0, last_error = NULL, output = NULL, code_version = NULL,
                         partition_key = lane.lane, updated_at = now(), resends = d.resends + 1
                     FROM old JOIN lane ON lane.id = old.message_id
                     WHERE d.message_id = old.message_id AND d.received_at = old.received_at
                       AND d.destination_id = old.destination_id AND d.received_at BETWEEN $3 AND $4
                 ), added AS (
                     INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier)
                     SELECT m.id, m.received_at, $5, lane.lane, m.tier
                     FROM messages m JOIN lane ON lane.id = m.id
                     WHERE $7 AND m.id = ANY($1) AND m.received_at BETWEEN $3 AND $4 AND m.status <> 4
                       AND NOT EXISTS (SELECT 1 FROM deliveries d WHERE d.message_id = m.id
                                       AND d.received_at = m.received_at AND d.destination_id = $5)
                     ON CONFLICT DO NOTHING
                     RETURNING message_id, received_at
                 ), recorded AS (
                     INSERT INTO message_actions (action, token_id, actor, reason, message_id, received_at, interface,
                                                  destination_id, previous_status, previous_attempts, previous_error,
                                                  previous_output, previous_code_version, user_id, audit_id)
                     SELECT 'resend', $8, $9, $10, old.message_id, old.received_at, $11, $5,
                            old.status, old.attempts, old.last_error, old.output, old.code_version, $12, $13
                     FROM old
                     UNION ALL
                     SELECT 'resend', $8, $9, $10, added.message_id, added.received_at, $11, $5,
                            NULL, NULL, NULL, NULL, NULL, $12, $13
                     FROM added
                 )
                 SELECT message_id, status FROM old
                 UNION ALL
                 SELECT message_id, NULL::smallint FROM added",
            )
            .bind(&lane_ids)
            .bind(&lanes)
            .bind(first)
            .bind(last)
            .bind(r.destination)
            .bind(r.which.statuses())
            .bind(r.which.adds())
            .bind(by.by.token_id())
            .bind(by.by.name)
            .bind(by.reason)
            .bind(r.interface)
            .bind(by.by.user_id)
            .bind(audit_id)
            .fetch_all(&mut *tx)
            .await
            .context("putting the batch back")?;
            let mut counts = Counts::default();
            for (_, status) in &previous {
                counts.add(*status);
            }
            let again: Vec<i64> = previous.iter().map(|(id, _)| *id).collect();
            // Pending again until the destination is done, and in its key's newest lane, as `resend`.
            sqlx::query(
                "UPDATE messages m SET status = 0, last_error = NULL, updated_at = now(), partition_key = l.lane
                 FROM unnest($1::bigint[], $2::int[]) AS l(id, lane)
                 WHERE m.id = l.id AND m.received_at BETWEEN $3 AND $4 AND m.id = ANY($5)",
            )
            .bind(&lane_ids)
            .bind(&lanes)
            .bind(first)
            .bind(last)
            .bind(&again)
            .execute(&mut *tx)
            .await
            .context("marking messages pending again")?;
            tx.commit().await.context("committing the batch")?;
            let mut woken: Vec<i32> =
                lane_ids.iter().zip(&lanes).filter(|(id, _)| again.contains(id)).map(|(_, lane)| *lane).collect();
            woken.sort_unstable();
            woken.dedup();
            anyhow::Ok((counts, woken))
        })
        .await
    }
}
