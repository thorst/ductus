//! Search (1.3.4): messages across the hot store and the archive, newest first.
//!
//! **By key or control id** (the MRN, MSH-10): each side is one index lookup
//! (`messages_by_key` / `messages_by_control_id`, migration 0056; `archive_index_by_key` /
//! `archive_index_by_control_id`, 0053), narrowed by the rest; the two are merged, a message in
//! both shown once.
//!
//! **Otherwise a scan** (1.3.4b): by content (`text`, the payload's bytes), by type alone, or by
//! interface, status and dates alone. Nothing indexes those, so it reads: the hot store in ranges
//! of ids (its primary key), newest first, then the archive a segment at a time
//! (its rows found by its time span, `archive_index_by_time`'s BRIN, and its id), within at most
//! [`SCAN_DAYS`] days. It's busy at most half
//! the time (after each range or segment it waits as long as that took) and stops after
//! [`SCAN_BUDGET`] of work, with the page found so far and where to go on from (`next`).

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{Postgres, QueryBuilder};

use crate::archive_windows::like_pattern;
use crate::{Status, Store};

/// What to search for.
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// The ordering key's value (the MRN, for HL7 by default), exactly.
    pub key: Option<String>,
    /// MSH-10, exactly.
    pub control_id: Option<String>,
    /// Bytes the payload contains (case as given): a scan.
    pub text: Option<String>,
    /// MSH-9's code and event (`ADT^A08`), `*` matching any run of characters (`ADT^*`).
    pub message_type: Option<String>,
    pub interface: Option<String>,
    pub status: Option<Status>,
    /// Received at or after.
    pub from: Option<DateTime<Utc>>,
    /// Received before.
    pub to: Option<DateTime<Utc>>,
    /// Where the last page stopped (its `next`).
    pub page: Option<Page>,
    pub limit: i64,
}

impl Search {
    /// It reads every message in its dates (no key or control id to look up, or a `text`).
    pub fn scans(&self) -> bool {
        let filled = |s: &Option<String>| s.as_deref().is_some_and(|v| !v.is_empty());
        filled(&self.text) || !(filled(&self.key) || filled(&self.control_id))
    }

    /// A scan's dates: `to` (or now) and `from` (or [`SCAN_DAYS`] before it), at most that apart.
    pub fn scan_dates(&self) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
        let to = self.to.unwrap_or_else(Utc::now);
        let from = self.from.unwrap_or(to - TimeDelta::days(SCAN_DAYS));
        if to - from > TimeDelta::days(SCAN_DAYS) {
            bail!(
                "a search without a key or control id, or by content, reads every message in its dates: at most \
                 {SCAN_DAYS} days at a time (narrow from/to, or search by key or control id)"
            );
        }
        Ok((from, to))
    }
}

/// Where a search goes on from: the previous page's `next`, as text (`Page::parse`, `Display`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Page {
    /// By key or control id: results before this one (`received_at`, id).
    Before(DateTime<Utc>, i64),
    /// A scan, in the hot store: ids below this.
    Hot(i64),
    /// A scan, in the archive: segments before this one (`received_from`, id).
    Archive(DateTime<Utc>, i64),
}

impl std::fmt::Display for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = |t: &DateTime<Utc>| t.timestamp_micros();
        match self {
            Page::Before(t, id) => write!(f, "b{}.{id}", at(t)),
            Page::Hot(id) => write!(f, "h{id}"),
            Page::Archive(t, id) => write!(f, "a{}.{id}", at(t)),
        }
    }
}

impl Page {
    /// A `next` as `Display` wrote it.
    pub fn parse(text: &str) -> Result<Page> {
        let bad = || anyhow::anyhow!("`page` isn't a search's `next`: pass it back as it was given");
        let at = |s: &str| -> Result<(DateTime<Utc>, i64)> {
            let (t, id) = s.split_once('.').ok_or_else(bad)?;
            let t = DateTime::from_timestamp_micros(t.parse().map_err(|_| bad())?).ok_or_else(bad)?;
            Ok((t, id.parse().map_err(|_| bad())?))
        };
        match text.split_at_checked(1).ok_or_else(bad)? {
            ("b", rest) => at(rest).map(|(t, id)| Page::Before(t, id)),
            ("h", rest) => rest.parse().map(Page::Hot).map_err(|_| bad()),
            ("a", rest) => at(rest).map(|(t, id)| Page::Archive(t, id)),
            _ => Err(bad()),
        }
    }
}

/// A message a search found.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Found {
    pub id: i64,
    pub received_at: DateTime<Utc>,
    pub interface: String,
    #[sqlx(try_from = "i16")]
    pub status: Status,
    pub ordering_key: Option<String>,
    pub control_id: Option<String>,
    /// Its size as received, in bytes.
    pub size: i32,
    /// MSH-9's code and event (`ADT^A08`).
    #[sqlx(default)]
    pub message_type: Option<String>,
    /// In the hot store (the console, resends, its deliveries).
    #[sqlx(default)]
    pub hot: bool,
    /// In the archive (a scan doesn't look for a hot message there: `false`).
    #[sqlx(default)]
    pub archived: bool,
    /// Its payload can still be read: from the hot store, or from the archive while its payload
    /// window keeps it (`false` past it: only that it came is kept).
    #[sqlx(default)]
    pub payload_kept: bool,
}

/// A page of results.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Searched {
    pub found: Vec<Found>,
    /// More may follow: pass it as the next call's `page`.
    pub next: Option<Page>,
    /// A scan: how far back it has read (everything received after this was searched).
    pub scanned_to: Option<DateTime<Utc>>,
    /// By key or control id: the hot store's partitions without that index yet (made before
    /// 1.3.4: read whole, slower, until database maintenance builds it, DOC023).
    pub unindexed: i64,
}

/// At most this many results a page.
pub const SEARCH_LIMIT: i64 = 500;
/// A scan reads at most this many days (from `to`, or now, back).
pub const SCAN_DAYS: i64 = 31;
/// A scan's work a call (it waits as long again, so a call takes about twice this).
pub const SCAN_BUDGET: Duration = Duration::from_secs(1);
/// Ids a scan reads in one statement of the hot store.
const HOT_RANGE: i64 = 20_000;

impl Store {
    /// A page of messages matching `s`, newest first, from the hot store and the archive.
    pub async fn search(&self, s: &Search) -> Result<Searched> {
        let limit = s.limit.clamp(1, SEARCH_LIMIT);
        match (s.scans(), s.page) {
            (false, None | Some(Page::Before(..))) => self.search_indexed(s, limit).await,
            (true, None | Some(Page::Hot(_) | Page::Archive(..))) => self.scan(s, limit).await,
            _ => bail!("`page` is another search's: start this one again without it"),
        }
    }

    async fn search_indexed(&self, s: &Search, limit: i64) -> Result<Searched> {
        let before = match s.page {
            Some(Page::Before(at, id)) => Some((at, id)),
            _ => None,
        };
        let mut hot = QueryBuilder::<Postgres>::new(
            "SELECT id, received_at, interface, status, ordering_key, control_id, octet_length(payload) AS size,
                    ductus_message_type(payload) AS message_type, true AS hot, true AS payload_kept
             FROM messages WHERE true",
        );
        filters(&mut hot, s, "payload");
        if let Some((at, id)) = before {
            hot.push(" AND (received_at, id) < (").push_bind(at).push(", ").push_bind(id).push(")");
        }
        hot.push(" ORDER BY received_at DESC, id DESC LIMIT ").push_bind(limit + 1);
        let mut found: Vec<Found> =
            hot.build_query_as().fetch_all(&self.pool).await.context("searching the hot store")?;
        let mut archive = QueryBuilder::<Postgres>::new(
            "SELECT message_id AS id, received_at, interface, status, ordering_key, control_id, length AS size,
                    message_type, true AS archived,
                    (segment_id IS NOT NULL
                     AND EXISTS (SELECT 1 FROM archive_segments g WHERE g.id = a.segment_id)) AS payload_kept
             FROM archive_index a WHERE true",
        );
        filters(&mut archive, s, "");
        if let Some((at, id)) = before {
            archive.push(" AND (received_at, message_id) < (").push_bind(at).push(", ").push_bind(id).push(")");
        }
        archive.push(" ORDER BY received_at DESC, message_id DESC LIMIT ").push_bind(limit + 1);
        let archived: Vec<Found> =
            archive.build_query_as().fetch_all(&self.pool).await.context("searching the archive")?;
        // A message in both: the hot copy, said to be archived too.
        for a in archived {
            match found.iter_mut().find(|h| h.id == a.id && h.interface == a.interface) {
                Some(h) => h.archived = true,
                None => found.push(a),
            }
        }
        found.sort_by(|a, b| b.received_at.cmp(&a.received_at).then(b.id.cmp(&a.id)));
        let more = found.len() > limit as usize;
        found.truncate(limit as usize);
        let next = more.then(|| found.last().map(|f| Page::Before(f.received_at, f.id))).flatten();
        let index =
            if s.key.as_deref().is_some_and(|k| !k.is_empty()) { "messages_by_key" } else { "messages_by_control_id" };
        let unindexed = self.unindexed(index).await?;
        Ok(Searched { found, next, scanned_to: None, unindexed })
    }

    /// The hot store in ranges of ids, then the archive a segment at a time, until `limit` are
    /// found, the range is read, or the budget is spent.
    async fn scan(&self, s: &Search, limit: i64) -> Result<Searched> {
        let (from, to) = s.scan_dates()?;
        let narrowed = Search { from: Some(from), to: Some(to), ..s.clone() };
        let mut out = Searched::default();
        let mut work = Duration::ZERO;
        if !matches!(s.page, Some(Page::Archive(..))) {
            let ids = self.hot_ids(from, to, s.interface.as_deref()).await?;
            let start = match s.page {
                Some(Page::Hot(below)) => Some(below),
                _ => ids.map(|(_, high)| high + 1),
            };
            if let (Some(mut high), Some((low, _))) = (start, ids) {
                while high > low {
                    let began = Instant::now();
                    let bottom = (high - HOT_RANGE).max(low);
                    let need = limit - out.found.len() as i64;
                    let rows = self.scan_hot(&narrowed, bottom, high, need).await?;
                    let full = rows.len() as i64 >= need;
                    high = if full { rows.last().map_or(bottom, |r| r.id) } else { bottom };
                    out.found.extend(rows);
                    let took = began.elapsed();
                    work += took;
                    if full || work >= SCAN_BUDGET {
                        // The hot store read to its end: the archive is next.
                        out.next = Some(if high > low { Page::Hot(high) } else { Page::Archive(to, i64::MAX) });
                        out.scanned_to = self.received_at(high).await?.map(|at| at.max(from));
                        return Ok(out);
                    }
                    tokio::time::sleep(took).await;
                }
            }
        }
        // The archive, newest segment first.
        let mut cursor = match s.page {
            Some(Page::Archive(at, id)) => (at, id),
            _ => (to, i64::MAX),
        };
        let text = s.text.as_deref().filter(|t| !t.is_empty()).map(str::as_bytes);
        let mut segments: Vec<(i64, DateTime<Utc>, DateTime<Utc>)> = Vec::new();
        loop {
            let began = Instant::now();
            if segments.is_empty() {
                let mut q = QueryBuilder::<Postgres>::new(
                    "SELECT id, received_from, received_to FROM archive_segments WHERE received_from < ",
                );
                q.push_bind(to).push(" AND received_to >= ").push_bind(from);
                if let Some(interface) = &s.interface {
                    q.push(" AND interface = ").push_bind(interface.clone());
                }
                q.push(" AND (received_from, id) < (").push_bind(cursor.0).push(", ").push_bind(cursor.1);
                q.push(") ORDER BY received_from DESC, id DESC LIMIT 100");
                segments = q.build_query_as().fetch_all(&self.pool).await.context("finding the archive's segments")?;
                segments.reverse(); // popped from the end: newest first
            }
            let Some((segment, seg_from, seg_to)) = segments.pop() else {
                out.next = None;
                out.scanned_to = Some(from);
                return Ok(out);
            };
            cursor = (seg_from, segment);
            let need = limit - out.found.len() as i64;
            let rows = self.scan_segment(&narrowed, segment, seg_from, seg_to, text).await?;
            let full = rows.len() as i64 >= need;
            out.found.extend(rows.into_iter().take(need as usize));
            let took = began.elapsed();
            work += took;
            if full || work >= SCAN_BUDGET {
                // A full page stops at a segment's end: the rest of a segment that filled it is
                // skipped only when it found more than `need` (rare: then raise the limit).
                out.next = Some(Page::Archive(cursor.0, cursor.1));
                out.scanned_to = Some(seg_from.max(from));
                return Ok(out);
            }
            tokio::time::sleep(took).await;
        }
    }

    /// The hot store's partitions that `index` (one of 0056's) isn't on yet: none once it's valid.
    async fn unindexed(&self, index: &str) -> Result<i64> {
        sqlx::query_scalar(
            "SELECT count(*) FROM pg_partition_tree('messages') t
             WHERE t.isleaf
               AND NOT (SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass($1))
               AND NOT EXISTS (SELECT 1 FROM pg_partition_tree(to_regclass($1)) i
                               JOIN pg_index x ON x.indexrelid = i.relid
                               WHERE i.isleaf AND x.indrelid = t.relid)",
        )
        .bind(index)
        .fetch_one(&self.pool)
        .await
        .context("counting the partitions without the search's index")
    }

    /// The lowest and highest id received in `[from, to)` in the hot store (`interface`'s: its
    /// index by interface and id finds them).
    async fn hot_ids(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        interface: Option<&str>,
    ) -> Result<Option<(i64, i64)>> {
        // Built, not `$3 IS NULL OR …`: a generic plan of that wouldn't use the interface's index.
        let mut q = QueryBuilder::<Postgres>::new("SELECT min(id), max(id) FROM messages WHERE received_at >= ");
        q.push_bind(from).push(" AND received_at < ").push_bind(to);
        if let Some(interface) = interface {
            q.push(" AND interface = ").push_bind(interface.to_string());
        }
        let (low, high): (Option<i64>, Option<i64>) = q
            .build_query_as()
            .fetch_one(&self.pool)
            .await
            .context("finding the hot store's ids in the search's dates")?;
        Ok(low.zip(high))
    }

    async fn received_at(&self, id: i64) -> Result<Option<DateTime<Utc>>> {
        sqlx::query_scalar("SELECT received_at FROM messages WHERE id < $1 ORDER BY id DESC LIMIT 1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .context("reading how far a search got")
    }

    /// The hot store's messages with ids in `[low, high)` matching `s`, newest first.
    async fn scan_hot(&self, s: &Search, low: i64, high: i64, limit: i64) -> Result<Vec<Found>> {
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT id, received_at, interface, status, ordering_key, control_id, octet_length(payload) AS size,
                    ductus_message_type(payload) AS message_type, true AS hot, true AS payload_kept
             FROM messages WHERE id >= ",
        );
        q.push_bind(low).push(" AND id < ").push_bind(high);
        filters(&mut q, s, "payload");
        if let Some(text) = s.text.as_deref().filter(|t| !t.is_empty()) {
            q.push(" AND position(").push_bind(text.as_bytes().to_vec()).push(" IN payload) > 0");
        }
        q.push(" ORDER BY id DESC LIMIT ").push_bind(limit);
        q.build_query_as().fetch_all(&self.pool).await.context("searching the hot store")
    }

    /// One archive segment's messages matching `s` (and containing `text`), newest first; those
    /// still in the hot store are left out (the hot part of the scan found them).
    async fn scan_segment(
        &self,
        s: &Search,
        segment: i64,
        seg_from: DateTime<Utc>,
        seg_to: DateTime<Utc>,
        text: Option<&[u8]>,
    ) -> Result<Vec<Found>> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            found: Found,
            seg_offset: i32,
        }
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT message_id AS id, received_at, interface, status, ordering_key, control_id, length AS size,
                    message_type, true AS archived, true AS payload_kept, seg_offset
             FROM archive_index a WHERE segment_id = ",
        );
        // By its time span (the BRIN index: the archive writes in time order), then its id: no
        // index of its own for every archived row to pay for.
        q.push_bind(segment).push(" AND received_at >= ").push_bind(seg_from);
        q.push(" AND received_at <= ").push_bind(seg_to);
        filters(&mut q, s, "");
        q.push(
            " AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.id = a.message_id AND m.received_at = a.received_at)
             ORDER BY received_at DESC, message_id DESC",
        );
        let rows: Vec<Row> = q.build_query_as().fetch_all(&self.pool).await.context("reading a segment's index")?;
        let Some(text) = text else { return Ok(rows.into_iter().map(|r| r.found).collect()) };
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let Some(raw) = self.segment_bytes(segment, seg_from).await? else { return Ok(Vec::new()) };
        Ok(rows
            .into_iter()
            .filter(|r| {
                let at = r.seg_offset as usize;
                raw.get(at..at + r.found.size as usize).is_some_and(|b| b.windows(text.len()).any(|w| w == text))
            })
            .map(|r| r.found)
            .collect())
    }
}

/// `s`'s conditions but the key's and control id's when scanning by content, on either side
/// (`payload`: the hot store's payload column, for the type; empty: the archive's `message_type`).
pub(crate) fn filters(q: &mut QueryBuilder<Postgres>, s: &Search, payload: &str) {
    if let Some(key) = s.key.as_deref().filter(|k| !k.is_empty()) {
        q.push(" AND ordering_key = ").push_bind(key.to_string());
    }
    if let Some(control_id) = s.control_id.as_deref().filter(|c| !c.is_empty()) {
        q.push(" AND control_id = ").push_bind(control_id.to_string());
    }
    if let Some(kind) = s.message_type.as_deref().filter(|t| !t.is_empty()) {
        let column = match payload {
            "" => "message_type".to_string(),
            p => format!("ductus_message_type({p})"),
        };
        q.push(format!(" AND {column} LIKE ")).push_bind(like_pattern(kind));
    }
    if let Some(interface) = &s.interface {
        q.push(" AND interface = ").push_bind(interface.clone());
    }
    if let Some(status) = s.status {
        q.push(" AND status = ").push_bind(status as i16);
    }
    if let Some(from) = s.from {
        q.push(" AND received_at >= ").push_bind(from);
    }
    if let Some(to) = s.to {
        q.push(" AND received_at < ").push_bind(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reads_back_as_it_was_written() {
        let at = DateTime::from_timestamp_micros(1_798_000_000_123_456).unwrap();
        for page in [Page::Before(at, 42), Page::Hot(7), Page::Archive(at, 3)] {
            assert_eq!(Page::parse(&page.to_string()).unwrap(), page);
        }
        assert!(Page::parse("").is_err() && Page::parse("x1").is_err() && Page::parse("b12").is_err());
    }
}
