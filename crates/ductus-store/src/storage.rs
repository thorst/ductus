//! Storage analytics (1.3.5): what each interface stored, by day and MSH-9 type, counted by the
//! engine as it stored them (`InterfaceStats::tally`, written by the activity saver) into
//! `message_days` (migration 0058). Reading it is a few hundred rows a day, never a scan of the
//! messages.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::{NaiveDate, TimeDelta, Utc};

use crate::Store;

/// One interface's count of one type since the last save.
#[derive(Debug, Clone, PartialEq)]
pub struct Tallied {
    pub interface: String,
    /// MSH-9's code and event, `""` for a message that isn't HL7 v2.
    pub message_type: String,
    pub messages: i64,
    pub bytes: i64,
}

/// A day's count of one interface's messages of one type.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct MessageDay {
    pub day: NaiveDate,
    pub interface: String,
    pub message_type: String,
    pub messages: i64,
    pub bytes: i64,
}

/// A hot-store partition that drops within the preview's days (1.3.5's lifecycle preview).
#[derive(Debug, Clone, PartialEq)]
pub struct UpcomingDrop {
    pub partition: String,
    /// Its tier: how many days its messages are kept.
    pub tier: i16,
    /// The days it holds: `[from, until)`.
    pub from: NaiveDate,
    pub until: NaiveDate,
    /// When the hourly run drops it (if nothing keeps it: an archive behind, messages still
    /// needed, which move to the held area).
    pub drops_on: NaiveDate,
    /// Its messages' and deliveries' partitions on disk, with their indexes (the catalog's).
    pub bytes: i64,
    /// Rows Postgres last counted in it (its estimate: `reltuples`); none until it has counted
    /// (autovacuum's analyze, or maintenance).
    pub rows_estimate: Option<i64>,
    /// Per interface in its tier, messages counted arriving those days (`message_days`).
    pub interfaces: Vec<(String, i64)>,
    /// Archiving interfaces it still has messages of that their archive doesn't (it waits).
    pub archive_behind: Vec<String>,
}

/// What an archive's daily purge takes within the preview's days, by the day it goes.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchivePreview {
    pub interface: String,
    /// The windows applied.
    pub windows: crate::ArchiveWindows,
    /// Per day: payloads that go (messages, bytes as received) and index rows that go.
    pub days: Vec<ArchiveDay>,
    /// Its windows have rules by status, which the counts can't tell apart (counted as `sent`).
    pub status_rules: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchiveDay {
    pub day: NaiveDate,
    pub payloads: i64,
    pub payload_bytes: i64,
    pub index: i64,
}

/// How long `message_days` keeps a day.
pub const MESSAGE_DAYS_KEPT: i32 = 400;

impl Store {
    /// Add `tallied` to today's (UTC) counts: one statement, adding to what's there (a cluster's
    /// members each add their own).
    pub async fn add_message_days(&self, tallied: &[Tallied]) -> Result<()> {
        if tallied.is_empty() {
            return Ok(());
        }
        let interfaces: Vec<&str> = tallied.iter().map(|t| t.interface.as_str()).collect();
        let types: Vec<&str> = tallied.iter().map(|t| t.message_type.as_str()).collect();
        let messages: Vec<i64> = tallied.iter().map(|t| t.messages).collect();
        let bytes: Vec<i64> = tallied.iter().map(|t| t.bytes).collect();
        sqlx::query(
            "INSERT INTO message_days AS d (day, interface, message_type, messages, bytes)
             SELECT (now() AT TIME ZONE 'UTC')::date, i, t, m, b
             FROM unnest($1::text[], $2::text[], $3::bigint[], $4::bigint[]) AS u(i, t, m, b)
             ON CONFLICT (day, interface, message_type)
             DO UPDATE SET messages = d.messages + excluded.messages, bytes = d.bytes + excluded.bytes",
        )
        .bind(&interfaces)
        .bind(&types)
        .bind(&messages)
        .bind(&bytes)
        .execute(&self.pool)
        .await
        .context("saving the day's message counts")?;
        Ok(())
    }

    /// Days from `from` (inclusive) on, every interface's (or `interface`'s), oldest first.
    pub async fn message_days(&self, from: NaiveDate, interface: Option<&str>) -> Result<Vec<MessageDay>> {
        sqlx::query_as(
            "SELECT day, interface, message_type, messages, bytes FROM message_days
             WHERE day >= $1 AND ($2::text IS NULL OR interface = $2)
             ORDER BY day, interface, message_type",
        )
        .bind(from)
        .bind(interface)
        .fetch_all(&self.pool)
        .await
        .context("reading the day's message counts")
    }

    /// The first day counted (the upgrade to 1.3.5, or the oldest day still kept): averages start
    /// there. One row, from the primary key.
    pub async fn first_counted_day(&self) -> Result<Option<NaiveDate>> {
        sqlx::query_scalar("SELECT min(day) FROM message_days")
            .fetch_one(&self.pool)
            .await
            .context("reading the first day counted")
    }

    /// The hot store's partitions that drop within `days` days (today included), oldest first,
    /// with what the counts say is in them: read from the catalog and `message_days`, no scan.
    pub async fn upcoming_drops(&self, days: i32) -> Result<Vec<UpcomingDrop>> {
        let parts: Vec<(String, i16, NaiveDate, NaiveDate, i64, f32)> = sqlx::query_as(
            "SELECT c.relname::text, substring(t.relname from 11)::smallint AS tier,
                    to_date(right(c.relname, 8), 'YYYYMMDD') AS from_day,
                    (to_date(right(c.relname, 8), 'YYYYMMDD')
                     + ('1 ' || ductus_tier_unit(substring(t.relname from 11)::integer))::interval)::date AS until_day,
                    -- NULL for a partition dropped meanwhile (the hourly run): counted as 0.
                    coalesce(pg_total_relation_size(c.oid), 0)
                      + coalesce(pg_total_relation_size(to_regclass('deliveries' || substr(c.relname, 9))), 0),
                    c.reltuples
             FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_class t ON t.oid = i.inhparent
              AND t.relnamespace = current_schema()::regnamespace AND c.relnamespace = t.relnamespace
             WHERE t.relname ~ '^messages_t[0-9]+$' AND c.relname ~ '^messages_t[0-9]+_[0-9]{8}$' AND NOT i.inhdetachpending
             ORDER BY 3, 1",
        )
        .fetch_all(&self.pool)
        .await
        .context("listing the hot store's partitions")?;
        let today = Utc::now().date_naive();
        let horizon = today + TimeDelta::days(i64::from(days));
        let soon: Vec<_> = parts
            .into_iter()
            .map(|(partition, tier, from, until, bytes, rows)| {
                let drops_on = (until + TimeDelta::days(i64::from(tier))).max(today);
                (partition, tier, from, until, drops_on, bytes, rows)
            })
            .filter(|p| p.4 < horizon)
            .collect();
        if soon.is_empty() {
            return Ok(Vec::new());
        }
        let tiers: Vec<(String, i16)> = sqlx::query_as("SELECT interface, days FROM retention")
            .fetch_all(&self.pool)
            .await
            .context("reading retention")?;
        let first = soon.iter().map(|p| p.2).min().unwrap_or(today);
        let counted = self.message_days(first, None).await?;
        let mut out = Vec::new();
        for (partition, tier, from, until, drops_on, bytes, rows) in soon {
            let mut interfaces: BTreeMap<String, i64> = BTreeMap::new();
            for d in counted.iter().filter(|d| d.day >= from && d.day < until) {
                if tiers.iter().any(|(i, t)| *i == d.interface && *t == tier) {
                    *interfaces.entry(d.interface.clone()).or_default() += d.messages;
                }
            }
            let start = from.and_hms_opt(0, 0, 0).map(|t| t.and_utc()).unwrap_or_default();
            let end = until.and_hms_opt(0, 0, 0).map(|t| t.and_utc()).unwrap_or_default();
            let archive_behind = match self.archive_behind(&partition, start, end).await {
                Ok(behind) => behind,
                // Dropped since it was listed (the hourly run): it's gone, not upcoming.
                Err(_) if !self.relation_exists(&partition).await? => continue,
                Err(e) => return Err(e),
            };
            out.push(UpcomingDrop {
                partition,
                tier,
                from,
                until,
                drops_on,
                bytes,
                rows_estimate: (rows >= 0.0).then_some(rows as i64),
                interfaces: interfaces.into_iter().collect(),
                archive_behind,
            });
        }
        out.sort_by(|a, b| (a.drops_on, &a.partition).cmp(&(b.drops_on, &b.partition)));
        Ok(out)
    }

    /// What each archive's daily purge takes within `days` days, from the counts of what arrived
    /// (`message_days`: messages the archive skipped, already past their window, are in them too)
    /// and each interface's windows applied. Days counted over [`MESSAGE_DAYS_KEPT`] days ago
    /// aren't kept: an index window longer than that previews nothing.
    pub async fn archive_previews(&self, days: i32) -> Result<Vec<ArchivePreview>> {
        let archives = self.archive_progress().await?;
        let today = Utc::now().date_naive();
        let horizon = today + TimeDelta::days(i64::from(days));
        let counted = self.message_days(today - TimeDelta::days(i64::from(MESSAGE_DAYS_KEPT)), None).await?;
        let mut out = Vec::new();
        for a in archives.iter().filter(|a| a.enabled || a.messages > 0) {
            let windows = a.windows();
            if windows.keeps_everything() {
                continue;
            }
            let mut by_day: BTreeMap<NaiveDate, ArchiveDay> = BTreeMap::new();
            for d in counted.iter().filter(|d| d.interface == a.interface) {
                let kind = Some(d.message_type.as_str()).filter(|t| !t.is_empty());
                let (payloads, index) = windows.class(kind, crate::Status::Sent as i16);
                // A message goes within a day after its window (the daily purge).
                let goes = |window: Option<i32>| window.map(|w| d.day + TimeDelta::days(i64::from(w) + 1));
                if let Some(day) = goes(payloads).filter(|g| *g >= today && *g < horizon) {
                    let e = by_day.entry(day).or_insert_with(|| ArchiveDay { day, ..Default::default() });
                    e.payloads += d.messages;
                    e.payload_bytes += d.bytes;
                }
                if let Some(day) = goes(index).filter(|g| *g >= today && *g < horizon) {
                    by_day.entry(day).or_insert_with(|| ArchiveDay { day, ..Default::default() }).index += d.messages;
                }
            }
            out.push(ArchivePreview {
                interface: a.interface.clone(),
                days: by_day.into_values().collect(),
                status_rules: windows.rules.iter().any(|r| r.status.is_some()),
                windows,
            });
        }
        Ok(out)
    }

    async fn relation_exists(&self, name: &str) -> Result<bool> {
        sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(name)
            .fetch_one(&self.pool)
            .await
            .context("checking a partition is still there")
    }

    /// The hot store on disk: every partition of `messages` and `deliveries` (the held area's
    /// too), with their indexes and TOAST: the catalog's sizes, no scan.
    pub async fn hot_store_bytes(&self) -> Result<i64> {
        sqlx::query_scalar(
            "SELECT coalesce(sum(pg_total_relation_size(relid)), 0)::bigint
             FROM (SELECT relid FROM pg_partition_tree('messages') WHERE isleaf
                   UNION ALL SELECT relid FROM pg_partition_tree('deliveries') WHERE isleaf) p",
        )
        .fetch_one(&self.pool)
        .await
        .context("reading the hot store's size")
    }

    /// Forget days older than [`MESSAGE_DAYS_KEPT`] (the retention run, once a day).
    pub async fn forget_message_days(&self) -> Result<u64> {
        let done = sqlx::query("DELETE FROM message_days WHERE day < (now() AT TIME ZONE 'UTC')::date - $1")
            .bind(MESSAGE_DAYS_KEPT)
            .execute(&self.pool)
            .await
            .context("forgetting old day counts")?;
        Ok(done.rows_affected())
    }
}
