//! The archive's windows (1.3.3, migration 0055): how long each interface's archived payloads and
//! index rows are kept, and the daily purge of what passed them.
//!
//! The windows applied are kept in `archive_progress.policy` (JSON; NULL keeps everything
//! forever). Each message's windows are its interface's, or the first rule's it matches (by its
//! message type and status as archived). Segments are cut per payload window as they're written,
//! so a segment goes whole; an index row goes on its own (deleted a day's slice at a time, found
//! by the BRIN index on `received_at`); a month whose every row is past its windows is dropped
//! whole, like the hot store's partitions.
//!
//! Windows that would delete sooner than the applied ones wait in `policy_waiting` for a
//! confirmation; meanwhile nothing is deleted from that interface's archive (the safe side of
//! both). Longer ones apply at once.

use super::Store;
use super::lifecycle::{self, Kind, Tally};
use crate::audit::{self, Audit, By};
use anyhow::{Context, Result};
use chrono::{DateTime, TimeDelta, Utc};
use std::time::{Duration, Instant};

/// How long an interface's archive keeps payloads and index rows, in days (`None`: forever).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveWindows {
    pub payloads: Option<i32>,
    pub index: Option<i32>,
    /// The first a message matches decides.
    pub rules: Vec<ArchiveRule>,
}

/// Other windows for an interface's messages of a type (`ADT^A08`, `*` for any part) and/or a
/// status (`messages.status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveRule {
    pub message_type: Option<String>,
    pub status: Option<i16>,
    pub payloads: Option<i32>,
    pub index: Option<i32>,
}

impl ArchiveRule {
    fn matches(&self, message_type: Option<&str>, status: i16) -> bool {
        let type_ok = match (&self.message_type, message_type) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(pattern), Some(t)) => glob(pattern, t),
        };
        type_ok && self.status.is_none_or(|s| s == status)
    }
}

/// `*` matches any run of characters, everything else itself (as SQL's `LIKE` with `like_pattern`).
fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((head, rest)) => {
            let Some(mut tail) = text.strip_prefix(head) else { return false };
            loop {
                if glob(rest, tail) {
                    return true;
                }
                let mut chars = tail.chars();
                if chars.next().is_none() {
                    return false;
                }
                tail = chars.as_str();
            }
        }
    }
}

/// `pattern` (with `*`) for SQL's `LIKE`, its own `%`, `_` and `\` escaped.
pub(crate) fn like_pattern(pattern: &str) -> String {
    let mut out = String::new();
    for c in pattern.chars() {
        match c {
            '*' => out.push('%'),
            '%' | '_' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

fn later(a: Option<i32>, b: Option<i32>) -> Option<i32> {
    Some(a?.max(b?))
}

fn at_least(a: Option<i32>, b: Option<i32>) -> bool {
    match (a, b) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => a >= b,
    }
}

impl ArchiveWindows {
    /// Everything kept forever (`archive: true` with no windows anywhere).
    pub fn forever() -> Self {
        Self::default()
    }

    pub fn keeps_everything(&self) -> bool {
        self.payloads.is_none()
            && self.index.is_none()
            && self.rules.iter().all(|r| r.payloads.is_none() && r.index.is_none())
    }

    /// A message's (payload, index) windows: the first matching rule's, else the interface's.
    pub fn class(&self, message_type: Option<&str>, status: i16) -> (Option<i32>, Option<i32>) {
        match self.rules.iter().find(|r| r.matches(message_type, status)) {
            Some(r) => (r.payloads, r.index),
            None => (self.payloads, self.index),
        }
    }

    /// Each class's (payload, index) windows: the rules' in order, then the interface's.
    fn classes(&self) -> Vec<(Option<i32>, Option<i32>)> {
        self.rules.iter().map(|r| (r.payloads, r.index)).chain([(self.payloads, self.index)]).collect()
    }

    /// The longest index window of any class (`None`: some are kept forever).
    pub fn longest_index(&self) -> Option<i32> {
        self.classes().into_iter().map(|(_, i)| i).try_fold(0, |m, i| Some(m.max(i?)))
    }

    /// How long a segment with these kinds (`ADT^A08|1`) is kept: its longest message's payload
    /// window. A segment without kinds (written by 1.3.1) gets the longest of any class.
    fn segment_window(&self, kinds: &[String]) -> Option<i32> {
        if kinds.is_empty() {
            return self.classes().into_iter().map(|(p, _)| p).try_fold(0, |m, p| Some(m.max(p?)));
        }
        kinds
            .iter()
            .map(|k| {
                let (t, s) = k.rsplit_once('|').unwrap_or((k, "0"));
                self.class((!t.is_empty()).then_some(t), s.parse().unwrap_or(0)).0
            })
            .try_fold(0, |m, p| Some(m.max(p?)))
    }

    /// Whether these windows keep every message at least as long as `old` does: always when
    /// they have the same rules (by what they match, in order) and each window is at least as
    /// long; with other rules, when each of these classes keeps at least `old`'s longest.
    pub fn keeps_at_least(&self, old: &Self) -> bool {
        let same_rules = self.rules.len() == old.rules.len()
            && self.rules.iter().zip(&old.rules).all(|(a, b)| a.message_type == b.message_type && a.status == b.status);
        if same_rules {
            return self.classes().iter().zip(old.classes()).all(|(n, o)| at_least(n.0, o.0) && at_least(n.1, o.1));
        }
        let longest = old.classes().into_iter().fold((Some(0), Some(0)), |m, c| (later(m.0, c.0), later(m.1, c.1)));
        self.classes().iter().all(|n| at_least(n.0, longest.0) && at_least(n.1, longest.1))
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "payloads": self.payloads,
            "index": self.index,
            "rules": self.rules.iter().map(|r| serde_json::json!({
                "type": r.message_type, "status": r.status, "payloads": r.payloads, "index": r.index,
            })).collect::<Vec<_>>(),
        })
    }

    /// From `to_json`'s (`None`: forever).
    pub fn from_json(value: Option<&serde_json::Value>) -> Self {
        let Some(v) = value else { return Self::forever() };
        let days = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_i64).map(|d| d as i32);
        Self {
            payloads: days(v, "payloads"),
            index: days(v, "index"),
            rules: v
                .get("rules")
                .and_then(serde_json::Value::as_array)
                .map(|rules| {
                    rules
                        .iter()
                        .map(|r| ArchiveRule {
                            message_type: r.get("type").and_then(serde_json::Value::as_str).map(str::to_string),
                            status: r.get("status").and_then(serde_json::Value::as_i64).map(|s| s as i16),
                            payloads: days(r, "payloads"),
                            index: days(r, "index"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// SQL true for rows of class `c` (a rule's index, or `None` for the interface's own: no
    /// rule matches), with the rules' patterns bound as `$<types>::text[]` and statuses as
    /// `$<statuses>::smallint[]` (`like_patterns`, `statuses`).
    fn class_sql(&self, c: Option<usize>, types: u8, statuses: u8) -> String {
        let rule = |i: usize| {
            let n = i + 1;
            format!(
                "(coalesce(i.message_type LIKE (${types}::text[])[{n}], ({types_null})) AND \
                 ((${statuses}::smallint[])[{n}] IS NULL OR i.status = (${statuses}::smallint[])[{n}]))",
                types_null = format_args!("(${types}::text[])[{n}] IS NULL"),
            )
        };
        let earlier = |upto: usize| (0..upto).map(rule).collect::<Vec<_>>();
        match c {
            Some(c) => {
                let before = earlier(c);
                if before.is_empty() { rule(c) } else { format!("{} AND NOT ({})", rule(c), before.join(" OR ")) }
            }
            None => {
                let all = earlier(self.rules.len());
                if all.is_empty() { "true".into() } else { format!("NOT ({})", all.join(" OR ")) }
            }
        }
    }

    fn like_patterns(&self) -> Vec<Option<String>> {
        self.rules.iter().map(|r| r.message_type.as_deref().map(like_pattern)).collect()
    }

    fn statuses(&self) -> Vec<Option<i16>> {
        self.rules.iter().map(|r| r.status).collect()
    }
}

/// Windows applied to an interface (`Store::set_archive_windows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsApplied {
    /// The same as applied: nothing changed.
    Same,
    /// Applied now (they keep everything at least as long, or the archive was empty).
    Applied { from: ArchiveWindows },
    /// They'd delete sooner: they wait for `ductus retention confirm` (nothing is deleted from
    /// the interface's archive meanwhile).
    Waiting { applied: ArchiveWindows },
}

/// What a purge did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchivePurged {
    /// Archive months dropped whole (`archive_index_202401`, and its segments' month).
    pub months: Vec<String>,
    /// Index rows and segments deleted on their own, and the bytes the segments took.
    pub index_rows: u64,
    pub segments: u64,
    pub stored_bytes: u64,
}

/// An interface's windows and where its last purge got to (`archive_purge`).
#[derive(sqlx::FromRow)]
struct PurgeState {
    policy: Option<serde_json::Value>,
    waiting: bool,
    purged_at: Option<DateTime<Utc>>,
    /// Its first month in the archive: where a purge with no `purged_at` starts.
    first_month: Option<chrono::NaiveDate>,
}

/// A segment the purge looks at: its window is read from `kinds`.
#[derive(sqlx::FromRow)]
struct PurgeSegment {
    id: i64,
    received_from: DateTime<Utc>,
    received_to: DateTime<Utc>,
    kinds: Vec<String>,
}

/// Where a purge's look at the index starts, and what it leaves.
struct IndexBand {
    purged_at: Option<DateTime<Utc>>,
    /// The interface's first archived month, a day before.
    first: DateTime<Utc>,
    /// It has locked segments (1.3.8): their rows stay.
    locks: bool,
    /// The oldest message of the segments whose lock just ended, purged now.
    released: Option<DateTime<Utc>>,
}

/// Which segments a purge looks at.
#[derive(Clone, Copy)]
enum Due {
    /// Those that came past a window since the last purge.
    Window,
    /// Those whose lock (1.3.8) ended since the last purge: it had passed over them.
    Released,
}

/// One day of index rows per statement: a few hundred thousand rows at most for a busy feed.
const SLICE: TimeDelta = TimeDelta::days(1);

impl Store {
    /// Apply each interface's configured archive windows: at once when they keep everything at
    /// least as long as the applied ones (or nothing is archived yet), else they wait for a
    /// confirmation. Configured the same as applied clears any waiting ones.
    pub async fn set_archive_windows(&self, interface: &str, windows: &ArchiveWindows) -> Result<WindowsApplied> {
        let row: Option<(Option<serde_json::Value>, Option<serde_json::Value>, i64)> =
            sqlx::query_as("SELECT policy, policy_waiting, messages FROM archive_progress WHERE interface = $1")
                .bind(interface)
                .fetch_optional(&self.pool)
                .await
                .context("reading the archive's windows")?;
        let Some((policy, waiting, messages)) = row else { return Ok(WindowsApplied::Same) };
        let applied = ArchiveWindows::from_json(policy.as_ref());
        let as_stored = |w: &ArchiveWindows| (!w.keeps_everything()).then(|| w.to_json());
        if applied == *windows {
            if waiting.is_some() {
                sqlx::query("UPDATE archive_progress SET policy_waiting = NULL WHERE interface = $1")
                    .bind(interface)
                    .execute(&self.pool)
                    .await
                    .context("clearing the archive's waiting windows")?;
            }
            return Ok(WindowsApplied::Same);
        }
        if messages == 0 || windows.keeps_at_least(&applied) {
            sqlx::query(
                "UPDATE archive_progress SET policy = $2, policy_waiting = NULL, policy_changed_at = now(), purged_at = NULL
                 WHERE interface = $1",
            )
            .bind(interface)
            .bind(as_stored(windows))
            .execute(&self.pool)
            .await
            .context("applying the archive's windows")?;
            return Ok(WindowsApplied::Applied { from: applied });
        }
        let waiting_now = ArchiveWindows::from_json(waiting.as_ref());
        if waiting.is_none() || waiting_now != *windows {
            sqlx::query(
                "UPDATE archive_progress SET policy_waiting = $2, policy_changed_at = now() WHERE interface = $1",
            )
            .bind(interface)
            .bind(windows.to_json())
            .execute(&self.pool)
            .await
            .context("saving the archive's waiting windows")?;
        }
        Ok(WindowsApplied::Waiting { applied })
    }

    /// Confirm an interface's waiting archive windows: applied now, and the next purge deletes
    /// what's past them. The windows they replaced, or `None` if none were waiting.
    pub async fn confirm_archive_windows(&self, interface: &str) -> Result<Option<ArchiveWindows>> {
        let replaced: Option<Option<serde_json::Value>> = sqlx::query_scalar(
            "UPDATE archive_progress a SET policy = a.policy_waiting, policy_waiting = NULL, policy_changed_at = now(),
                 purged_at = NULL
             FROM (SELECT interface, policy FROM archive_progress WHERE interface = $1 FOR UPDATE) old
             WHERE a.interface = old.interface AND a.policy_waiting IS NOT NULL
             RETURNING old.policy",
        )
        .bind(interface)
        .fetch_optional(&self.pool)
        .await
        .context("confirming the archive's windows")?;
        Ok(replaced.map(|p| ArchiveWindows::from_json(p.as_ref())))
    }

    /// Interfaces whose archive has windows to purge by and hasn't been purged for a day (or
    /// since its windows changed).
    pub async fn archive_purge_due(&self) -> Result<Vec<String>> {
        sqlx::query_scalar(
            "SELECT interface FROM archive_progress
             WHERE policy IS NOT NULL AND policy_waiting IS NULL
               AND (purged_at IS NULL OR purged_at < now() - interval '23 hours')
             ORDER BY interface",
        )
        .fetch_all(&self.pool)
        .await
        .context("reading which archives are due a purge")
    }

    /// Drop each archive month whose every interface is past its index windows there (its
    /// month's end plus its longest), then delete `interface`'s segments and index rows past
    /// theirs. Each statement is followed by a pause as long as it took. Nothing is deleted from
    /// an interface whose windows wait for a confirmation.
    pub async fn archive_purge(&self, interface: &str, now: DateTime<Utc>) -> Result<ArchivePurged> {
        let mut out = ArchivePurged { months: self.archive_drop_months(now).await?, ..Default::default() };
        let row: Option<PurgeState> = sqlx::query_as(
            "SELECT policy, policy_waiting IS NOT NULL AS waiting, purged_at,
                    (SELECT min(month) FROM archive_months m WHERE m.interface = a.interface) AS first_month
             FROM archive_progress a WHERE interface = $1",
        )
        .bind(interface)
        .fetch_optional(&self.pool)
        .await
        .context("reading the archive's windows")?;
        let Some(PurgeState { policy, waiting, purged_at, first_month }) = row else { return Ok(out) };
        let windows = ArchiveWindows::from_json(policy.as_ref());
        if waiting || windows.keeps_everything() {
            return Ok(out);
        }
        let first = first_month.map(|m| m.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()).unwrap_or(now)
            - TimeDelta::days(1);
        // Locked segments (1.3.8) stay until their dates, their index rows with them. The purge only
        // looks at what came due since the last one, so what a lock held is looked at again on its
        // release.
        let locks: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM archive_segments WHERE interface = $1 AND lock_until IS NOT NULL)",
        )
        .bind(interface)
        .fetch_one(&self.pool)
        .await
        .context("looking for locked segments")?;
        self.purge_segments(interface, &windows, now, purged_at, Due::Window, &mut out).await?;
        let mut released = None;
        if locks && purged_at.is_some() {
            released = self.purge_segments(interface, &windows, now, purged_at, Due::Released, &mut out).await?;
        }
        self.purge_index(interface, &windows, now, IndexBand { purged_at, first, locks, released }, &mut out).await?;
        sqlx::query("UPDATE archive_progress SET purged_at = $2 WHERE interface = $1")
            .bind(interface)
            .bind(now)
            .execute(&self.pool)
            .await
            .context("saving the archive's purge")?;
        Ok(out)
    }

    /// Segments whose longest message is past its payload window, read a thousand at a time from
    /// those old enough for the shortest (and new enough not to have been looked at before), or
    /// from those whose lock ended since the last purge. Answers the oldest deleted segment's first
    /// message.
    async fn purge_segments(
        &self,
        interface: &str,
        w: &ArchiveWindows,
        now: DateTime<Utc>,
        purged_at: Option<DateTime<Utc>>,
        due: Due,
        out: &mut ArchivePurged,
    ) -> Result<Option<DateTime<Utc>>> {
        let payloads: Vec<i32> = w.classes().into_iter().filter_map(|(p, _)| p).collect();
        let (Some(shortest), Some(longest)) = (payloads.iter().min(), payloads.iter().max()) else { return Ok(None) };
        let upto = now - TimeDelta::days(*shortest as i64);
        let (since, from) = match due {
            Due::Window => ("received_to", purged_at.map(|p| p - TimeDelta::days(*longest as i64 + 1))),
            Due::Released => ("lock_until", purged_at.map(|p| p - TimeDelta::days(1))),
        };
        let sql = format!(
            "SELECT id, received_from, received_to, kinds FROM archive_segments
             WHERE interface = $1 AND received_to <= $2 AND ($3::timestamptz IS NULL OR {since} > $3) AND id > $4
               AND (lock_until IS NULL OR lock_until <= $5)
             ORDER BY id LIMIT 1000"
        );
        let mut oldest: Option<DateTime<Utc>> = None;
        let mut after = 0i64;
        loop {
            let page: Vec<PurgeSegment> = sqlx::query_as(sqlx::AssertSqlSafe(sql.clone()))
                .bind(interface)
                .bind(upto)
                .bind(from)
                .bind(after)
                .bind(now)
                .fetch_all(&self.pool)
                .await
                .context("reading the archive's segments for the purge")?;
            let Some(last) = page.last() else { break };
            after = last.id;
            let gone: Vec<&PurgeSegment> = page
                .iter()
                .filter(|s| {
                    w.segment_window(&s.kinds).is_some_and(|d| s.received_to + TimeDelta::days(d as i64) <= now)
                })
                .collect();
            if gone.is_empty() {
                continue;
            }
            oldest = oldest.into_iter().chain(gone.iter().map(|s| s.received_from)).min();
            let started = Instant::now();
            let ids: Vec<i64> = gone.iter().map(|s| s.id).collect();
            let froms: Vec<DateTime<Utc>> = gone.iter().map(|s| s.received_from).collect();
            let mut tx = self.pool.begin().await?;
            // A segment in the cold tier (1.3.6) leaves its object queued for deletion, in this
            // transaction: none is forgotten if the engine stops before the object goes.
            let deleted: Vec<(chrono::NaiveDate, i64, i64, i64, i64, i64)> = sqlx::query_as(
                "WITH d AS (DELETE FROM archive_segments s USING unnest($2::bigint[], $3::timestamptz[]) AS g(id, f)
                            WHERE s.interface = $1 AND s.id = g.id AND s.received_from = g.f
                            RETURNING date_trunc('month', s.received_from AT TIME ZONE 'UTC')::date AS m, s.raw_bytes,
                                      octet_length(s.data) + coalesce(s.cold_bytes, 0) AS stored,
                                      s.cold_store, s.cold_key, s.cold_version, s.cold_bytes),
                      q AS (INSERT INTO archive_cold_deletes (cold_store, cold_key, cold_version)
                            SELECT cold_store, cold_key, cold_version FROM d WHERE cold_key IS NOT NULL ON CONFLICT DO NOTHING)
                 SELECT m, count(*), sum(raw_bytes)::bigint, sum(stored)::bigint, count(cold_key),
                        coalesce(sum(cold_bytes), 0)::bigint
                 FROM d GROUP BY m",
            )
            .bind(interface)
            .bind(&ids)
            .bind(&froms)
            .fetch_all(&mut *tx)
            .await
            .context("deleting archive segments past their window")?;
            // The progress row before the months' (the order a step takes them in: no deadlock).
            let (n, raw, stored, cold, cold_bytes) =
                deleted.iter().fold((0, 0, 0, 0, 0), |(n, r, s, c, cb), (_, dn, dr, ds, dc, dcb)| {
                    (n + dn, r + dr, s + ds, c + dc, cb + dcb)
                });
            sqlx::query(
                "UPDATE archive_progress SET segments = segments - $2, raw_bytes = raw_bytes - $3,
                     stored_bytes = stored_bytes - $4, cold_segments = cold_segments - $5,
                     cold_bytes = cold_bytes - $6, updated_at = now() WHERE interface = $1",
            )
            .bind(interface)
            .bind(n)
            .bind(raw)
            .bind(stored)
            .bind(cold)
            .bind(cold_bytes)
            .execute(&mut *tx)
            .await
            .context("counting the archive's purge")?;
            for (month, n, raw, stored, cold, cold_bytes) in &deleted {
                sqlx::query(
                    "UPDATE archive_months SET segments = segments - $3, raw_bytes = raw_bytes - $4,
                         stored_bytes = stored_bytes - $5, cold_segments = cold_segments - $6,
                         cold_bytes = cold_bytes - $7 WHERE month = $1 AND interface = $2",
                )
                .bind(month)
                .bind(interface)
                .bind(n)
                .bind(raw)
                .bind(stored)
                .bind(cold)
                .bind(cold_bytes)
                .execute(&mut *tx)
                .await
                .context("counting the archive's purge")?;
            }
            let t = Tally {
                segments: n,
                bytes: stored,
                oldest: gone.iter().map(|s| s.received_from).min(),
                newest: gone.iter().map(|s| s.received_to).max(),
                ..Tally::default()
            };
            if n > 0 {
                lifecycle::add(&mut tx, interface, Kind::Windows, "", &t).await?;
            }
            out.segments += n as u64;
            out.stored_bytes += stored as u64;
            tx.commit().await.context("committing the archive's purge")?;
            pause(started).await;
        }
        Ok(oldest)
    }

    /// Index rows past their class's window, a day's slice per statement, from where the last
    /// purge left off (or the interface's first archived month). With `locks`, a locked segment's
    /// rows stay, and the slices start at the oldest one just released (what its lock held back).
    async fn purge_index(
        &self,
        interface: &str,
        w: &ArchiveWindows,
        now: DateTime<Utc>,
        band: IndexBand,
        out: &mut ArchivePurged,
    ) -> Result<()> {
        let classes: Vec<(Option<usize>, i32)> = w
            .rules
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.index.map(|d| (Some(i), d)))
            .chain(w.index.map(|d| (None, d)))
            .collect();
        let IndexBand { purged_at, first, locks, released } = band;
        let (patterns, statuses) = (w.like_patterns(), w.statuses());
        let unlocked = match locks {
            false => "",
            true => {
                "AND NOT EXISTS (SELECT 1 FROM archive_segments g WHERE g.interface = i.interface
                                 AND g.id = i.segment_id AND g.lock_until > $6)"
            }
        };
        for (class, days) in classes {
            let window = TimeDelta::days(days as i64);
            let upto = now - window;
            let mut from = purged_at.map_or(first, |p| p - window - TimeDelta::days(1)).max(first);
            // A slice leaves out its own start: from just before it, or the oldest row would stay.
            from = from.min(released.map_or(from, |r| r - TimeDelta::seconds(1)));
            let sql = format!(
                "WITH d AS (DELETE FROM archive_index i
                            WHERE i.interface = $1 AND i.received_at > $2 AND i.received_at <= $3 AND {} {unlocked}
                            RETURNING date_trunc('month', i.received_at AT TIME ZONE 'UTC')::date AS m, i.received_at)
                 SELECT m, count(*), min(received_at), max(received_at) FROM d GROUP BY m",
                w.class_sql(class, 4, 5)
            );
            while from < upto {
                let to = (from + SLICE).min(upto);
                let started = Instant::now();
                let mut tx = self.pool.begin().await?;
                let mut delete = sqlx::query_as(sqlx::AssertSqlSafe(sql.clone()))
                    .bind(interface)
                    .bind(from)
                    .bind(to)
                    .bind(&patterns)
                    .bind(&statuses);
                if locks {
                    delete = delete.bind(now);
                }
                let deleted: Vec<(chrono::NaiveDate, i64, DateTime<Utc>, DateTime<Utc>)> =
                    delete.fetch_all(&mut *tx).await.context("deleting archive index rows past their window")?;
                let total: i64 = deleted.iter().map(|(_, n, ..)| n).sum();
                if total > 0 {
                    // The progress row before the months' (a step's order).
                    sqlx::query(
                        "UPDATE archive_progress SET messages = messages - $2, updated_at = now() WHERE interface = $1",
                    )
                    .bind(interface)
                    .bind(total)
                    .execute(&mut *tx)
                    .await
                    .context("counting the archive's purge")?;
                }
                for (month, n, ..) in &deleted {
                    sqlx::query(
                        "UPDATE archive_months SET messages = messages - $3 WHERE month = $1 AND interface = $2",
                    )
                    .bind(month)
                    .bind(interface)
                    .bind(n)
                    .execute(&mut *tx)
                    .await
                    .context("counting the archive's purge")?;
                }
                if total > 0 {
                    let t = Tally {
                        messages: total,
                        oldest: deleted.iter().map(|d| d.2).min(),
                        newest: deleted.iter().map(|d| d.3).max(),
                        ..Tally::default()
                    };
                    lifecycle::add(&mut tx, interface, Kind::Windows, "", &t).await?;
                }
                out.index_rows += total as u64;
                tx.commit().await.context("committing the archive's purge")?;
                if !deleted.is_empty() {
                    pause(started).await;
                }
                from = to;
            }
        }
        Ok(())
    }

    /// Archive months whose every interface is past its longest index window there, dropped
    /// whole (`DETACH … CONCURRENTLY`, then `DROP`: nothing reading or writing the archive waits
    /// on it), their counts taken off each interface's.
    async fn archive_drop_months(&self, now: DateTime<Utc>) -> Result<Vec<String>> {
        self.finish_archive_detaches().await?;
        let months: Vec<(chrono::NaiveDate, Vec<String>)> = sqlx::query_as(
            "SELECT month, array_agg(interface ORDER BY interface) FROM archive_months GROUP BY 1 ORDER BY 1",
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the archive's months")?;
        let progress: Vec<(String, Option<serde_json::Value>, bool)> =
            sqlx::query_as("SELECT interface, policy, policy_waiting IS NOT NULL FROM archive_progress")
                .fetch_all(&self.pool)
                .await
                .context("reading the archive's windows")?;
        let mut dropped = Vec::new();
        for (month, interfaces) in months {
            let Some(end) = month.checked_add_months(chrono::Months::new(1)) else { continue };
            let end = end.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc();
            let past = interfaces.iter().all(|i| {
                progress.iter().find(|p| &p.0 == i).is_some_and(|(_, policy, waiting)| {
                    !waiting
                        && ArchiveWindows::from_json(policy.as_ref())
                            .longest_index()
                            .is_some_and(|d| end + TimeDelta::days(d as i64) <= now)
                })
            });
            if !past {
                continue;
            }
            let suffix = month.format("%Y%m").to_string();
            // Its segments in the cold tier (1.3.6) leave their objects queued for deletion first,
            // read from the month's table whether it's still attached or an earlier run detached it.
            let segments = format!("archive_segments_{suffix}");
            let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
                .bind(&segments)
                .fetch_one(&self.pool)
                .await
                .context("reading the catalog")?;
            if exists {
                // A month with a locked segment (1.3.8) waits for its last date.
                let locked: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "SELECT EXISTS (SELECT 1 FROM {segments} WHERE lock_until > $1)"
                )))
                .bind(now)
                .fetch_one(&self.pool)
                .await
                .with_context(|| format!("looking for locked segments in {segments}"))?;
                if locked {
                    continue;
                }
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "INSERT INTO archive_cold_deletes (cold_store, cold_key, cold_version)
                     SELECT cold_store, cold_key, cold_version FROM {segments} WHERE cold_key IS NOT NULL ON CONFLICT DO NOTHING"
                )))
                .execute(&self.pool)
                .await
                .with_context(|| format!("queueing {segments}'s cold objects for deletion"))?;
            }
            for table in ["archive_segments", "archive_index"] {
                let leaf = format!("{table}_{suffix}");
                let attached: bool = sqlx::query_scalar(
                    "SELECT coalesce((SELECT relispartition FROM pg_class WHERE oid = to_regclass($1)), false)",
                )
                .bind(&leaf)
                .fetch_one(&self.pool)
                .await
                .context("reading the catalog")?;
                if attached {
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        "ALTER TABLE {table} DETACH PARTITION {leaf} CONCURRENTLY"
                    )))
                    .execute(&self.pool)
                    .await
                    .with_context(|| format!("detaching {leaf}"))?;
                }
                sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE IF EXISTS {leaf}")))
                    .execute(&self.pool)
                    .await
                    .with_context(|| format!("dropping {leaf}"))?;
            }
            let mut tx = self.pool.begin().await?;
            // The progress rows first, in order (a step's order: progress, then its month).
            sqlx::query(
                "SELECT 1 FROM archive_progress WHERE interface IN (SELECT interface FROM archive_months WHERE month = $1)
                 ORDER BY interface FOR UPDATE",
            )
            .bind(month)
            .execute(&mut *tx)
            .await
            .context("locking the archive's progress")?;
            // The audit log's row, in the transaction that takes the month's counts off: a run cut off
            // before it drops the month's tables again (they're gone) and writes it then.
            let (messages, segments, bytes): (i64, i64, i64) = sqlx::query_as(
                "SELECT coalesce(sum(messages), 0)::bigint, coalesce(sum(segments), 0)::bigint,
                        coalesce(sum(stored_bytes), 0)::bigint FROM archive_months WHERE month = $1",
            )
            .bind(month)
            .fetch_one(&mut *tx)
            .await
            .context("reading the archive's dropped month")?;
            let from = end.checked_sub_months(chrono::Months::new(1)).unwrap_or(end);
            let detail = serde_json::json!({
                "why": "an archive month past every window in it", "interfaces": interfaces,
                "from": from.to_rfc3339(), "to": end.to_rfc3339(),
                "index_rows": messages, "segments": segments, "bytes": bytes,
            });
            let index = format!("archive_index_{suffix}");
            let row = Audit::new(By::engine(), "retention.purge").subject(&index).detail(detail);
            audit::insert(&mut tx, &row).await?;
            sqlx::query(
                "WITH m AS (DELETE FROM archive_months WHERE month = $1 RETURNING *)
                 UPDATE archive_progress a SET messages = a.messages - m.messages, segments = a.segments - m.segments,
                     raw_bytes = a.raw_bytes - m.raw_bytes, stored_bytes = a.stored_bytes - m.stored_bytes,
                     cold_segments = a.cold_segments - m.cold_segments, cold_bytes = a.cold_bytes - m.cold_bytes,
                     updated_at = now()
                 FROM m WHERE a.interface = m.interface",
            )
            .bind(month)
            .execute(&mut *tx)
            .await
            .context("counting the archive's dropped month")?;
            tx.commit().await.context("committing the archive's dropped month")?;
            dropped.push(index);
        }
        Ok(dropped)
    }

    /// Finish what an interrupted drop left: detaches still pending, and months detached but not
    /// dropped (their `archive_months` rows are still there, so the next run drops them again).
    async fn finish_archive_detaches(&self) -> Result<()> {
        let pending: Vec<(String, String)> = sqlx::query_as(
            "SELECT t.relname::text, c.relname::text FROM pg_inherits i
             JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_class t ON t.oid = i.inhparent
             WHERE i.inhdetachpending AND t.relname IN ('archive_index', 'archive_segments')
               AND c.relnamespace = current_schema()::regnamespace",
        )
        .fetch_all(&self.pool)
        .await
        .context("looking for unfinished archive detaches")?;
        for (parent, child) in pending {
            if !is_archive_month(&child) {
                continue;
            }
            sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE {parent} DETACH PARTITION {child} FINALIZE")))
                .execute(&self.pool)
                .await
                .with_context(|| format!("finishing the detach of {child}"))?;
        }
        Ok(())
    }
}

/// `archive_index_202401` or `archive_segments_202401`: safe to name in SQL.
fn is_archive_month(name: &str) -> bool {
    let rest = name.strip_prefix("archive_index_").or_else(|| name.strip_prefix("archive_segments_"));
    rest.is_some_and(|r| r.len() == 6 && r.bytes().all(|b| b.is_ascii_digit()))
}

/// As long as the statement took: the purge is busy at most half the time.
async fn pause(started: Instant) {
    tokio::time::sleep(started.elapsed().max(Duration::from_millis(10))).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(t: Option<&str>, s: Option<i16>, p: Option<i32>, i: Option<i32>) -> ArchiveRule {
        ArchiveRule { message_type: t.map(str::to_string), status: s, payloads: p, index: i }
    }

    #[test]
    fn a_message_s_windows_are_its_first_matching_rule_s() {
        let w = ArchiveWindows {
            payloads: Some(366),
            index: Some(2557),
            rules: vec![rule(Some("ADT^A08"), None, Some(90), Some(2557)), rule(None, Some(2), Some(0), Some(2557))],
        };
        assert_eq!(w.class(Some("ADT^A08"), 2), (Some(90), Some(2557)), "the first rule wins");
        assert_eq!(w.class(Some("ADT^A01"), 2), (Some(0), Some(2557)));
        assert_eq!(w.class(Some("ADT^A01"), 1), (Some(366), Some(2557)));
        assert_eq!(w.class(None, 1), (Some(366), Some(2557)), "no type: only a rule without one matches");
        assert_eq!(w.segment_window(&["ADT^A08|1".into(), "ADT^A01|1".into()]), Some(366), "its longest");
        assert_eq!(w.segment_window(&["ADT^A08|1".into()]), Some(90));
        assert_eq!(w.segment_window(&[]), Some(366), "1.3.1's segments: the longest of any");
        assert_eq!(w.longest_index(), Some(2557));
        assert_eq!(ArchiveWindows::from_json(Some(&w.to_json())), w, "kept as JSON and read back");
        assert_eq!(ArchiveWindows::from_json(None), ArchiveWindows::forever());
        assert!(ArchiveWindows::forever().keeps_everything());
        assert_eq!(ArchiveWindows::forever().longest_index(), None);
    }

    #[test]
    fn types_match_with_a_star_as_like_does() {
        assert!(glob("ADT^*", "ADT^A08"));
        assert!(glob("*^A08", "ADT^A08"));
        assert!(glob("A*T^A*8", "ADT^A08"));
        assert!(!glob("ADT^*", "ORU^R01"));
        assert!(!glob("ADT", "ADT^A08"), "no star: the whole type");
        assert_eq!(like_pattern("ADT^*"), "ADT^%");
        assert_eq!(like_pattern("A_B%*"), "A\\_B\\%%");
    }

    #[test]
    fn shorter_windows_are_told_apart_from_longer_ones() {
        let base = ArchiveWindows {
            payloads: Some(366),
            index: Some(2557),
            rules: vec![rule(None, Some(2), Some(0), Some(2557))],
        };
        let longer = ArchiveWindows { payloads: Some(732), ..base.clone() };
        assert!(longer.keeps_at_least(&base));
        assert!(!base.keeps_at_least(&longer));
        let forever = ArchiveWindows::forever();
        assert!(forever.keeps_at_least(&base), "keeping everything deletes nothing sooner");
        assert!(!base.keeps_at_least(&forever), "windows on an archive that kept everything delete");
        // Other rules: each class must keep the old longest of each (payloads 366, index 2557).
        let other_rules =
            ArchiveWindows { rules: vec![rule(Some("ADT^*"), None, Some(200), Some(2557))], ..longer.clone() };
        assert!(!other_rules.keeps_at_least(&base), "its ADT payloads go after 200 days, before 366");
        let generous = ArchiveWindows {
            payloads: Some(800),
            index: Some(3000),
            rules: vec![rule(Some("ADT^*"), None, Some(800), Some(3000))],
        };
        assert!(generous.keeps_at_least(&base));
    }

    #[test]
    fn a_class_s_rows_are_found_in_sql_as_in_rust() {
        let w = ArchiveWindows {
            payloads: None,
            index: None,
            rules: vec![rule(Some("ADT^*"), None, None, None), rule(None, Some(2), None, None)],
        };
        assert_eq!(w.class_sql(None, 4, 5).matches("LIKE").count(), 2, "{}", w.class_sql(None, 4, 5));
        assert!(w.class_sql(Some(1), 4, 5).contains("AND NOT ("), "rule 2 excludes rule 1's");
        assert!(!w.class_sql(Some(0), 4, 5).contains("NOT"), "rule 1 excludes nothing");
        assert_eq!(ArchiveWindows::forever().class_sql(None, 4, 5), "true");
        assert!(is_archive_month("archive_index_202401"));
        assert!(!is_archive_month("archive_index_2024011"));
        assert!(!is_archive_month("archive_index_x; DROP"));
    }
}
