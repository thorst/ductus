//! The archive (1.3.1, migration 0053): an interface with `archive: true` keeps its messages past
//! their retention, compressed in segments of about 1 MB, with a row each in `archive_index` to
//! find them by. Written beside the hot store a few minutes after a message is finished, never in
//! its path; the hot store's partitions wait for it (`retention.rs`: `archiving` in `Kept`).
//!
//! The walk: per interface, messages after `after_id` in `id` order (`messages_by_interface`),
//! received before the cutoff. A pending one is noted in `archive_skipped` and archived once it's
//! finished, wherever it is then. A message's payload never changes once stored, so archiving it
//! early is safe; only its status could, and only a quarantined message resolved later keeps its
//! archived status (docs/nuances).
//!
//! Format 1 of a segment (docs/reference/archive.md): one zstd frame, with its content checksum,
//! of each message as a `u32` little-endian length then its bytes, in `id` order. An index row's
//! `seg_offset` is where the message's bytes start in the uncompressed segment.

use super::Store;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Utc};

/// `archive_segments.format` for segments written as above.
pub const FORMAT: i16 = 1;
/// zstd's level: level 1 is within ~10% of it, level 9 a sixth as fast for 10–40% less (measured).
const LEVEL: i32 = 3;
/// A segment is cut once this much is in it, as received: reading one message back decompresses
/// its whole segment (~1 ms for 1 MB), and the ratio doesn't improve past ~500 messages.
pub const SEGMENT_BYTES: usize = 1 << 20;
/// At most this many messages read per step (a segment of small messages, or pending ones passed).
pub const STEP_MESSAGES: i64 = 4_000;
/// A segment short of `SEGMENT_BYTES` waits for more messages until its oldest is this old (a quiet
/// interface's segments stay worth compressing; it's archived an hour later at most).
pub const FILL_FOR: chrono::TimeDelta = chrono::TimeDelta::hours(1);

/// Where a step's messages come from.
#[derive(Clone, Copy)]
enum Source {
    /// The next in `id` order, received before `cutoff`.
    Walk { cutoff: DateTime<Utc>, fill_for: chrono::TimeDelta },
    /// Those the walk passed while pending, finished since.
    Late,
}

impl Source {
    fn cutoff(self) -> DateTime<Utc> {
        match self {
            Source::Walk { cutoff, .. } => cutoff,
            Source::Late => Utc::now(),
        }
    }

    fn fill_for(self) -> chrono::TimeDelta {
        match self {
            Source::Walk { fill_for, .. } => fill_for,
            Source::Late => chrono::TimeDelta::zero(),
        }
    }
}

/// A segment's row as the read paths need it.
#[derive(sqlx::FromRow)]
struct Stored {
    id: i64,
    format: i16,
    data: Vec<u8>,
    raw_bytes: i32,
    cold_store: Option<String>,
    cold_key: Option<String>,
    cold_version: Option<String>,
}

/// A message's segment, and where the message is in it.
#[derive(sqlx::FromRow)]
struct Located {
    #[sqlx(flatten)]
    stored: Stored,
    seg_offset: i32,
    length: i32,
}

/// One interface's archive, as `archive_progress` keeps it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ArchiveProgress {
    pub interface: String,
    /// `archive: true` (off: kept as it was, nothing waits for it).
    pub enabled: bool,
    /// Everything received before this is archived (or pending, and archived once it's finished).
    pub through: Option<DateTime<Utc>>,
    /// Index rows held now (counted as written and as purged, never by a scan).
    pub messages: i64,
    /// What the payloads held now took as received, and take in the archive.
    pub raw_bytes: i64,
    pub stored_bytes: i64,
    pub segments: i64,
    /// Of those, in the cold tier (1.3.6): segments, and what they take there (counted in
    /// `stored_bytes` too).
    pub cold_segments: i64,
    pub cold_bytes: i64,
    /// Passed while pending, archived once they're finished.
    pub skipped: i64,
    /// The windows applied (JSON, `ArchiveWindows`; `None`: everything kept forever).
    pub policy: Option<serde_json::Value>,
    /// Shorter windows configured, waiting for a confirmation.
    pub policy_waiting: Option<serde_json::Value>,
    /// The last daily purge.
    pub purged_at: Option<DateTime<Utc>>,
}

impl ArchiveProgress {
    pub fn windows(&self) -> crate::ArchiveWindows {
        crate::ArchiveWindows::from_json(self.policy.as_ref())
    }

    pub fn waiting(&self) -> Option<crate::ArchiveWindows> {
        self.policy_waiting.as_ref().map(|w| crate::ArchiveWindows::from_json(Some(w)))
    }
}

/// What one step did (`Store::archive_step`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchiveStep {
    /// Messages written to the archive, in one segment (0: none).
    pub archived: u64,
    /// Pending messages passed (archived later).
    pub skipped: u64,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    /// Segments written (one per payload window among the messages).
    pub segments: u64,
    /// Passed without archiving: already past their index window (history archived after the
    /// windows were set, or a message finished that late).
    pub too_old: u64,
    /// Nothing more to do now: everything before the cutoff is archived, or waits to fill a
    /// segment (`FILL_FOR`), or another engine holds the interface's archive.
    pub caught_up: bool,
}

/// A message passed while pending, with what's in `messages` of it now (none: gone).
#[derive(sqlx::FromRow)]
struct Late {
    message_id: i64,
    skipped_at: DateTime<Utc>,
    id: Option<i64>,
    status: Option<i16>,
    ordering_key: Option<String>,
    control_id: Option<String>,
    payload: Option<Vec<u8>>,
}

/// A message as the walk reads it.
#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    received_at: DateTime<Utc>,
    status: i16,
    ordering_key: Option<String>,
    control_id: Option<String>,
    payload: Option<Vec<u8>>,
}

impl Store {
    /// Which of these interfaces archive (`archive:` in interface.yaml). One that never did and
    /// doesn't now gets no row; one that stops keeps its row, off (where it was, should it start
    /// again: what came meanwhile is after `after_id`, so the walk archives what's still in the
    /// hot store of it then).
    pub async fn set_archiving(&self, interfaces: &[(String, bool)]) -> Result<()> {
        let (names, on): (Vec<&str>, Vec<bool>) = interfaces.iter().map(|(n, b)| (n.as_str(), *b)).unzip();
        let mut tx = self.pool.begin().await?;
        let started: Vec<String> = sqlx::query_scalar(
            "INSERT INTO archive_progress (interface, enabled)
             SELECT n, o FROM unnest($1::text[], $2::boolean[]) AS t(n, o) WHERE o
             ON CONFLICT (interface) DO UPDATE SET enabled = true,
                 enabled_at = CASE WHEN archive_progress.enabled THEN archive_progress.enabled_at ELSE now() END,
                 updated_at = now()
             WHERE NOT archive_progress.enabled
             RETURNING interface",
        )
        .bind(&names)
        .bind(&on)
        .fetch_all(&mut *tx)
        .await
        .context("turning the archive on")?;
        let stopped: Vec<String> = sqlx::query_scalar(
            "UPDATE archive_progress a SET enabled = false, updated_at = now()
             FROM unnest($1::text[], $2::boolean[]) AS t(n, o) WHERE a.interface = t.n AND NOT t.o AND a.enabled
             RETURNING a.interface",
        )
        .bind(&names)
        .bind(&on)
        .fetch_all(&mut *tx)
        .await
        .context("turning the archive off")?;
        for (interfaces, to) in [(&started, true), (&stopped, false)] {
            for interface in interfaces {
                let change = serde_json::json!({ "from": !to, "to": to });
                super::lifecycle::changed_setting(&mut tx, interface, "archiving", change).await?;
            }
        }
        tx.commit().await.context("saving which interfaces archive")?;
        Ok(())
    }

    /// Every interface's archive (counted as written and purged: no scan of the archive).
    pub async fn archive_progress(&self) -> Result<Vec<ArchiveProgress>> {
        sqlx::query_as(
            "SELECT a.interface, a.enabled, a.through, a.messages, a.raw_bytes, a.stored_bytes, a.segments,
                    a.cold_segments, a.cold_bytes, (SELECT count(*) FROM archive_skipped s WHERE s.interface = a.interface) AS skipped,
                    a.policy, a.policy_waiting, a.purged_at
             FROM archive_progress a ORDER BY a.interface",
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the archive's progress")
    }

    /// Archive the next of `interface`'s messages received before `cutoff`, in `id` order; at most
    /// one segment, in one transaction with its index rows and the interface's progress. Holds the
    /// interface's progress row (`SKIP LOCKED`): another engine archiving it meanwhile makes this a
    /// no-op. `fill_for`: how long a short segment at the end waits for more (`FILL_FOR`).
    pub async fn archive_step(
        &self,
        interface: &str,
        cutoff: DateTime<Utc>,
        fill_for: chrono::TimeDelta,
    ) -> Result<ArchiveStep> {
        self.step_from(interface, Source::Walk { cutoff, fill_for }).await
    }

    /// Archive messages of `interface` the walk passed while they were pending and that finished
    /// since: at most one segment, as `archive_step`. `caught_up`: none is left. Each call reads
    /// the whole list of those passed, and writes a segment however few finished: called too
    /// often while a long backlog drains, it makes many tiny segments (`LATE_EVERY` in the runtime).
    pub async fn archive_late_step(&self, interface: &str) -> Result<ArchiveStep> {
        self.step_from(interface, Source::Late).await
    }

    async fn step_from(&self, interface: &str, from: Source) -> Result<ArchiveStep> {
        // At most twice: a month's tables are made outside the step's transaction.
        for _ in 0..2 {
            match self.try_archive_step(interface, from).await? {
                Attempt::Done(step) => return Ok(step),
                Attempt::NeedsMonth(month) => self.ensure_archive_month(month).await?,
            }
        }
        bail!("the archive's tables for {interface}'s month couldn't be made")
    }

    async fn try_archive_step(&self, interface: &str, from: Source) -> Result<Attempt> {
        let mut tx = self.pool.begin().await?;
        let progress: Option<(i64, Option<DateTime<Utc>>, Option<serde_json::Value>)> = sqlx::query_as(
            "SELECT after_id, through, policy FROM archive_progress WHERE interface = $1 AND enabled FOR UPDATE SKIP LOCKED",
        )
        .bind(interface)
        .fetch_optional(&mut *tx)
        .await
        .context("reading the archive's progress")?;
        let Some((after_id, through, policy)) = progress else {
            return Ok(Attempt::Done(ArchiveStep { caught_up: true, ..ArchiveStep::default() }));
        };
        let windows = crate::ArchiveWindows::from_json(policy.as_ref());

        // Passed while pending, finished since (a message gone altogether, which can't happen to
        // one still pending, is let go).
        let from_walk = matches!(from, Source::Walk { .. });
        let mut forgot = false;
        let rows = if let Source::Late = from {
            let rows: Vec<Late> = sqlx::query_as(
                "SELECT s.message_id, s.received_at AS skipped_at, m.id, m.status, m.ordering_key, m.control_id,
                        m.payload
                 FROM archive_skipped s
                 LEFT JOIN messages m ON m.id = s.message_id AND m.received_at = s.received_at
                 WHERE s.interface = $1 AND (m.id IS NULL OR m.status <> 0)
                 ORDER BY s.received_at, s.message_id LIMIT $2",
            )
            .bind(interface)
            .bind(STEP_MESSAGES)
            .fetch_all(&mut *tx)
            .await
            .context("reading the messages the archive passed while pending")?;
            let late: Vec<(i64, DateTime<Utc>, Option<Row>)> = rows
                .into_iter()
                .map(|l| {
                    let row = l.id.map(|id| Row {
                        id,
                        received_at: l.skipped_at,
                        status: l.status.unwrap_or_default(),
                        ordering_key: l.ordering_key,
                        control_id: l.control_id,
                        payload: l.payload,
                    });
                    (l.message_id, l.skipped_at, row)
                })
                .collect();
            let gone: Vec<(i64, DateTime<Utc>)> =
                late.iter().filter(|(_, _, row)| row.is_none()).map(|(id, at, _)| (*id, *at)).collect();
            forget_skipped(&mut tx, interface, &gone).await?;
            forgot = !gone.is_empty();
            late.into_iter().filter_map(|(_, _, row)| row).collect()
        } else {
            // In `id` order up to the first message received at or after the cutoff, not past it:
            // ids and `received_at` (its transaction's start) aren't in the same order, and a walk
            // that only filtered on `received_at` would move `after_id` past a newer message with
            // a lower id, which it would then never come back to. (One still uncommitted is
            // missed only if some inserting transaction stays open longer than the cutoff's age:
            // the engine's are short.)
            sqlx::query_as::<_, Row>(
                "SELECT id, received_at, status, ordering_key, control_id, payload FROM messages
                 WHERE interface = $1 AND id > $2
                   AND id < coalesce((SELECT min(id) FROM messages
                                      WHERE interface = $1 AND id > $2 AND received_at >= $3), 9223372036854775807)
                 ORDER BY id LIMIT $4",
            )
            .bind(interface)
            .bind(after_id)
            .bind(from.cutoff())
            .bind(STEP_MESSAGES)
            .fetch_all(&mut *tx)
            .await
            .context("reading the next messages to archive")?
        };
        let read = rows.len() as i64;

        // The segments: one month, one per payload window (so each goes whole when its window
        // passes), up to SEGMENT_BYTES each; messages whose payloads aren't kept (window 0) only get
        // index rows; pending ones (only on the walk) passed.
        let mut batch = Batch::default();
        let now = Utc::now();
        let mut step = ArchiveStep::default();
        let mut too_old: Vec<(i64, DateTime<Utc>)> = Vec::new();
        let mut passed: Vec<(i64, DateTime<Utc>)> = Vec::new();
        let mut last: Option<(i64, DateTime<Utc>)> = None;
        let mut cut = false;
        for row in rows {
            if batch.full() || batch.month.is_some_and(|m| m != month_of(row.received_at)) {
                cut = true;
                break;
            }
            if row.status == 0 {
                passed.push((row.id, row.received_at));
            } else {
                let kind = message_type(row.payload.as_deref().unwrap_or_default());
                let (payloads, index) = windows.class(kind.as_deref(), row.status);
                // Already past a window (history archived after the windows were set, a message
                // finished late): what's past isn't written, so nothing written is past already
                // and the daily purge only looks at what passed its window since the last one.
                let past = |days: Option<i32>| {
                    days.is_some_and(|d| row.received_at + chrono::TimeDelta::days(d.into()) <= now)
                };
                if past(index) {
                    step.too_old += 1;
                    too_old.push((row.id, row.received_at));
                } else {
                    batch.add(&row, kind, if past(payloads) { Some(0) } else { payloads });
                }
            }
            last = Some((row.id, row.received_at));
        }
        let read_all = !cut && read < STEP_MESSAGES;
        let walked_all = from_walk && read_all;
        let (cutoff, fill_for) = (from.cutoff(), from.fill_for());
        // Nothing read at all: `through` moves on to the cutoff, but at most hourly (an idle
        // interface's archive writes nothing in between; drops go by `after_id`, not by it).
        let idle = from_walk && read == 0 && through.is_some_and(|t| cutoff - t < chrono::TimeDelta::hours(1));
        if batch.count() == 0 && step.too_old == 0 && passed.is_empty() && !forgot && (!walked_all || idle) {
            tx.rollback().await?;
            return Ok(Attempt::Done(ArchiveStep { caught_up: true, ..ArchiveStep::default() }));
        }
        // Short segments at the end of the walk wait to fill (FILL_FOR), unless it's late ones.
        if from_walk
            && walked_all
            && !batch.full()
            && batch.first_at().is_some_and(|first| Utc::now() - first < fill_for)
        {
            tx.rollback().await?;
            return Ok(Attempt::Done(ArchiveStep { caught_up: true, ..ArchiveStep::default() }));
        }

        step.caught_up = read_all;
        if let Some(month) = batch.month {
            if !self.archive_month_exists(&mut tx, month).await? {
                tx.rollback().await?;
                return Ok(Attempt::NeedsMonth(month));
            }
            let mut written = 0i64;
            for segment in batch.segments.iter().filter(|s| s.count() > 0) {
                let stored = segment.compress().with_context(|| format!("compressing {interface}'s segment"))?;
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO archive_segments (interface, received_from, received_to, messages, raw_bytes, format, data, kinds)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
                )
                .bind(interface)
                .bind(segment.first_at)
                .bind(segment.last_at)
                .bind(segment.count() as i32)
                .bind(segment.raw.len() as i32)
                .bind(FORMAT)
                .bind(&stored)
                .bind(segment.kinds())
                .fetch_one(&mut *tx)
                .await
                .context("writing an archive segment")?;
                insert_index(&mut tx, interface, Some(id), &segment.index).await?;
                step.raw_bytes += segment.raw.len() as u64;
                step.stored_bytes += stored.len() as u64;
                written += 1;
            }
            insert_index(&mut tx, interface, None, &batch.bare).await?;
            if !from_walk {
                let done: Vec<(i64, DateTime<Utc>)> = batch.ids();
                forget_skipped(&mut tx, interface, &done).await?;
            }
            step.archived = batch.count() as u64;
            sqlx::query(
                "INSERT INTO archive_months AS a (month, interface, messages, segments, raw_bytes, stored_bytes)
                 VALUES (make_date($1, $2, 1), $3, $4, $5, $6, $7)
                 ON CONFLICT (month, interface) DO UPDATE SET messages = a.messages + excluded.messages,
                     segments = a.segments + excluded.segments, raw_bytes = a.raw_bytes + excluded.raw_bytes,
                     stored_bytes = a.stored_bytes + excluded.stored_bytes",
            )
            .bind(month.0)
            .bind(month.1 as i32)
            .bind(interface)
            .bind(step.archived as i64)
            .bind(written)
            .bind(step.raw_bytes as i64)
            .bind(step.stored_bytes as i64)
            .execute(&mut *tx)
            .await
            .context("counting the archive's month")?;
            step.segments = written as u64;
        }
        if !from_walk {
            forget_skipped(&mut tx, interface, &too_old).await?;
        }
        if !passed.is_empty() {
            let (ids, ats): (Vec<i64>, Vec<DateTime<Utc>>) = passed.iter().copied().unzip();
            sqlx::query(
                "INSERT INTO archive_skipped (interface, received_at, message_id)
                 SELECT $1, a, i FROM unnest($2::timestamptz[], $3::bigint[]) AS t(a, i) ON CONFLICT DO NOTHING",
            )
            .bind(interface)
            .bind(&ats)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .context("noting pending messages for the archive")?;
            step.skipped = passed.len() as u64;
        }
        // The walk's place: past what it read; through the cutoff once it read everything.
        let (new_after, new_through) = if from_walk {
            let after = last.map_or(after_id, |(id, _)| id);
            let through = if walked_all { Some(cutoff) } else { last.map(|(_, at)| at).or(through) };
            (after, through)
        } else {
            (after_id, through)
        };
        sqlx::query(
            "UPDATE archive_progress SET after_id = $2, through = $3, messages = messages + $4,
                 raw_bytes = raw_bytes + $5, stored_bytes = stored_bytes + $6, segments = segments + $7, updated_at = now()
             WHERE interface = $1",
        )
        .bind(interface)
        .bind(new_after)
        .bind(new_through)
        .bind(step.archived as i64)
        .bind(step.raw_bytes as i64)
        .bind(step.stored_bytes as i64)
        .bind(step.segments as i64)
        .execute(&mut *tx)
        .await
        .context("saving the archive's progress")?;
        tx.commit().await.context("committing an archive segment")?;
        Ok(Attempt::Done(step))
    }

    async fn archive_month_exists(&self, tx: &mut sqlx::PgConnection, month: (i32, u32)) -> Result<bool> {
        let suffix = format!("{:04}{:02}", month.0, month.1);
        sqlx::query_scalar(
            "SELECT to_regclass('archive_segments_' || $1) IS NOT NULL AND to_regclass('archive_index_' || $1) IS NOT NULL",
        )
        .bind(suffix)
        .fetch_one(tx)
        .await
        .context("looking for the archive's month")
    }

    /// The archive's tables for `month`, one table per transaction, with the usual lock timeout.
    async fn ensure_archive_month(&self, month: (i32, u32)) -> Result<()> {
        let first = chrono::NaiveDate::from_ymd_opt(month.0, month.1, 1).context("a month")?;
        for table in ["archive_segments", "archive_index"] {
            let mut tx = self.pool.begin().await?;
            sqlx::query(super::PARTITION_LOCK_TIMEOUT).execute(&mut *tx).await?;
            sqlx::query("SELECT ductus_create_archive_partition($1, $2)")
                .bind(table)
                .bind(first)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("making {table}'s partition for {first}"))?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// A message from the archive, as received: its segment read and decompressed. `None`: not
    /// archived (or not this interface's).
    pub async fn read_archived(&self, interface: &str, id: i64, received_at: DateTime<Utc>) -> Result<Option<Vec<u8>>> {
        let found: Option<Located> = sqlx::query_as(
            "SELECT s.id, s.format, s.data, s.raw_bytes, s.cold_store, s.cold_key, s.cold_version, i.seg_offset, i.length
             FROM archive_index i JOIN archive_segments s ON s.id = i.segment_id
             WHERE i.interface = $1 AND i.message_id = $2 AND i.received_at = $3
               AND s.received_from <= $3 AND s.received_from > $3 - interval '32 days'",
        )
        .bind(interface)
        .bind(id)
        .bind(received_at)
        .fetch_optional(&self.pool)
        .await
        .context("reading the archive")?;
        let Some(Located { stored, seg_offset: offset, length }) = found else { return Ok(None) };
        let raw = self.decompress(stored).await?;
        let (from, to) = (offset as usize, offset as usize + length as usize);
        raw.get(from..to).map(|b| Some(b.to_vec())).context("an archive index row points past its segment")
    }

    /// A segment, decompressed (`received_from` finds its month). `None`: gone (its payload
    /// window passed).
    pub(crate) async fn segment_bytes(&self, id: i64, received_from: DateTime<Utc>) -> Result<Option<Vec<u8>>> {
        let found: Option<Stored> = sqlx::query_as(
            "SELECT id, format, data, raw_bytes, cold_store, cold_key, cold_version FROM archive_segments
             WHERE id = $1 AND received_from = $2",
        )
        .bind(id)
        .bind(received_from)
        .fetch_optional(&self.pool)
        .await
        .context("reading an archive segment")?;
        let Some(stored) = found else { return Ok(None) };
        self.decompress(stored).await.map(Some)
    }

    /// A segment's bytes as received: from its row (format 1), or from the cold tier (format 2,
    /// 1.3.6: the same bytes in an object store).
    async fn decompress(&self, s: Stored) -> Result<Vec<u8>> {
        let data = match s.format {
            FORMAT => s.data,
            crate::cold::FORMAT => {
                let (Some(store), Some(key)) = (s.cold_store.as_deref(), s.cold_key.as_deref()) else {
                    bail!("archive segment {} is in the cold tier but its row names no store or key", s.id);
                };
                let unreadable = |store_failed| crate::cold::Unreadable {
                    segment: s.id,
                    store: store.to_owned(),
                    key: key.to_owned(),
                    store_failed,
                };
                let Some(cold) = self.cold() else {
                    return Err(unreadable(false).into());
                };
                cold.get(store, key, s.cold_version.as_deref()).await.context(unreadable(true))?
            }
            f => bail!("archive segment format {f} is newer than this engine reads (1, 2)"),
        };
        zstd::bulk::decompress(&data, s.raw_bytes as usize).context("decompressing an archive segment")
    }

    /// Archiving interfaces with messages in partition `leaf` (`[from, until)`) not all archived
    /// yet: one after the walk's place (`after_id`: the walk goes in `id` order), or one passed
    /// while pending that's finished now (archived within a minute). Those still pending don't
    /// count: they go to the held area with the rest, and are archived from there.
    pub(crate) async fn archive_behind(
        &self,
        leaf: &str,
        from: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<String>> {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT a.interface FROM archive_progress a
             WHERE a.enabled
               AND (EXISTS (SELECT 1 FROM {leaf} x WHERE x.interface = a.interface AND x.id > a.after_id)
                    OR EXISTS (SELECT 1 FROM archive_skipped s JOIN messages m
                                 ON m.id = s.message_id AND m.received_at = s.received_at
                               WHERE s.interface = a.interface AND s.received_at >= $1 AND s.received_at < $2
                                 AND m.status <> 0))
             ORDER BY 1"
        )))
        .bind(from)
        .bind(until)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("checking {leaf} for messages not archived yet"))
    }

    /// Messages in `[from, until)` the archive passed while pending and hasn't archived yet (a held
    /// month waits for them).
    pub(crate) async fn archive_waits_in(&self, from: DateTime<Utc>, until: DateTime<Utc>) -> Result<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM archive_skipped s JOIN archive_progress a ON a.interface = s.interface
                            WHERE a.enabled AND s.received_at >= $1 AND s.received_at < $2)",
        )
        .bind(from)
        .bind(until)
        .fetch_one(&self.pool)
        .await
        .context("checking the held area for messages not archived yet")
    }
}

enum Attempt {
    Done(ArchiveStep),
    NeedsMonth((i32, u32)),
}

async fn forget_skipped(tx: &mut sqlx::PgConnection, interface: &str, which: &[(i64, DateTime<Utc>)]) -> Result<()> {
    if which.is_empty() {
        return Ok(());
    }
    let (ids, ats): (Vec<i64>, Vec<DateTime<Utc>>) = which.iter().copied().unzip();
    sqlx::query(
        "DELETE FROM archive_skipped s USING unnest($2::timestamptz[], $3::bigint[]) AS t(a, i)
         WHERE s.interface = $1 AND s.received_at = t.a AND s.message_id = t.i",
    )
    .bind(interface)
    .bind(&ats)
    .bind(&ids)
    .execute(tx)
    .await
    .context("clearing archived messages from the pending list")?;
    Ok(())
}

fn month_of(at: DateTime<Utc>) -> (i32, u32) {
    (at.year(), at.month())
}

/// What one step writes: one month's messages, a segment per payload window, and the index rows
/// of those whose payloads aren't kept.
#[derive(Default)]
struct Batch {
    month: Option<(i32, u32)>,
    /// Payload window (days; `None` forever) and its segment.
    windows: Vec<Option<i32>>,
    segments: Vec<Segment>,
    /// Index rows without a payload (window 0).
    bare: Columns,
    bare_first: Option<DateTime<Utc>>,
}

impl Batch {
    fn add(&mut self, row: &Row, kind: Option<String>, payloads: Option<i32>) {
        self.month.get_or_insert(month_of(row.received_at));
        if payloads == Some(0) {
            self.bare_first = Some(self.bare_first.map_or(row.received_at, |f| f.min(row.received_at)));
            self.bare.push(row, kind, 0, row.payload.as_deref().map_or(0, <[u8]>::len) as i32);
            return;
        }
        let at = match self.windows.iter().position(|w| *w == payloads) {
            Some(at) => at,
            None => {
                self.windows.push(payloads);
                self.segments.push(Segment::default());
                self.segments.len() - 1
            }
        };
        self.segments[at].add_kind(row, kind);
    }

    fn count(&self) -> usize {
        self.segments.iter().map(Segment::count).sum::<usize>() + self.bare.id.len()
    }

    fn full(&self) -> bool {
        self.segments.iter().any(|s| s.raw.len() >= SEGMENT_BYTES)
    }

    fn first_at(&self) -> Option<DateTime<Utc>> {
        self.segments.iter().filter_map(|s| s.first_at).chain(self.bare_first).min()
    }

    fn ids(&self) -> Vec<(i64, DateTime<Utc>)> {
        let mut all: Vec<(i64, DateTime<Utc>)> = Vec::new();
        for c in self.segments.iter().map(|s| &s.index).chain([&self.bare]) {
            all.extend(c.id.iter().copied().zip(c.received_at.iter().copied()));
        }
        all
    }
}

/// A segment being filled: the uncompressed bytes and its index rows' columns.
#[derive(Default)]
struct Segment {
    raw: Vec<u8>,
    month: Option<(i32, u32)>,
    first_at: Option<DateTime<Utc>>,
    last_at: Option<DateTime<Utc>>,
    index: Columns,
}

#[derive(Default)]
struct Columns {
    received_at: Vec<DateTime<Utc>>,
    id: Vec<i64>,
    ordering_key: Vec<Option<String>>,
    control_id: Vec<Option<String>>,
    status: Vec<i16>,
    message_type: Vec<Option<String>>,
    offset: Vec<i32>,
    length: Vec<i32>,
}

impl Columns {
    fn push(&mut self, row: &Row, kind: Option<String>, offset: i32, length: i32) {
        self.received_at.push(row.received_at);
        self.id.push(row.id);
        self.ordering_key.push(row.ordering_key.clone());
        self.control_id.push(row.control_id.clone());
        self.status.push(row.status);
        self.message_type.push(kind);
        self.offset.push(offset);
        self.length.push(length);
    }
}

impl Segment {
    fn count(&self) -> usize {
        self.index.id.len()
    }

    #[cfg(test)]
    fn add(&mut self, row: &Row) {
        let kind = message_type(row.payload.as_deref().unwrap_or_default());
        self.add_kind(row, kind);
    }

    fn add_kind(&mut self, row: &Row, kind: Option<String>) {
        let payload = row.payload.as_deref().unwrap_or_default();
        self.month.get_or_insert(month_of(row.received_at));
        self.first_at = Some(self.first_at.map_or(row.received_at, |f| f.min(row.received_at)));
        self.last_at = Some(self.last_at.map_or(row.received_at, |l| l.max(row.received_at)));
        self.raw.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        let offset = self.raw.len() as i32;
        self.raw.extend_from_slice(payload);
        self.index.push(row, kind, offset, payload.len() as i32);
    }

    /// Each message type and status in it once (`ADT^A08|1`), for `archive_segments.kinds`.
    fn kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = self
            .index
            .message_type
            .iter()
            .zip(&self.index.status)
            .map(|(t, s)| format!("{}|{s}", t.as_deref().unwrap_or("")))
            .collect();
        kinds.sort();
        kinds.dedup();
        kinds
    }

    /// Compressed with its content checksum, and decompressed again to check before it's written.
    fn compress(&self) -> Result<Vec<u8>> {
        let mut compressor = zstd::bulk::Compressor::new(LEVEL)?;
        compressor.include_checksum(true)?;
        let stored = compressor.compress(&self.raw)?;
        let back = zstd::bulk::decompress(&stored, self.raw.len())?;
        if back != self.raw {
            bail!("a segment didn't decompress to what was compressed");
        }
        Ok(stored)
    }
}

async fn insert_index(tx: &mut sqlx::PgConnection, interface: &str, segment: Option<i64>, c: &Columns) -> Result<()> {
    if c.id.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO archive_index (received_at, interface, message_id, ordering_key, control_id, status,
                                    message_type, segment_id, seg_offset, length)
         SELECT r, $1, i, k, c, s, t, $2, o, l
         FROM unnest($3::timestamptz[], $4::bigint[], $5::text[], $6::text[], $7::smallint[], $8::text[],
                     $9::integer[], $10::integer[]) AS u(r, i, k, c, s, t, o, l)",
    )
    .bind(interface)
    .bind(segment)
    .bind(&c.received_at)
    .bind(&c.id)
    .bind(&c.ordering_key)
    .bind(&c.control_id)
    .bind(&c.status)
    .bind(&c.message_type)
    .bind(&c.offset)
    .bind(&c.length)
    .execute(tx)
    .await
    .context("writing the archive's index")?;
    Ok(())
}

/// MSH-9's message code and trigger event (`ADT^A08`) of an HL7 v2 message; `None` for anything
/// else.
pub fn message_type(payload: &[u8]) -> Option<String> {
    if payload.len() < 8 || !payload.starts_with(b"MSH") {
        return None;
    }
    let (field, component) = (payload[3], payload[4]);
    let msh = payload.split(|b| *b == b'\r' || *b == b'\n').next()?;
    let nine = msh.split(|b| *b == field).nth(8)?;
    let text: Vec<&[u8]> = nine.split(|b| *b == component).take(2).filter(|c| !c.is_empty()).collect();
    if text.is_empty() {
        return None;
    }
    let joined = text.join(&b'^');
    String::from_utf8(joined).ok().map(|s| s.chars().take(40).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hl7_message_s_type_is_read_from_msh_9() {
        assert_eq!(message_type(b"MSH|^~\\&|A|B|C|D|20261225||ADT^A08^ADT_A01|1|P|2.5\rPID|1"), Some("ADT^A08".into()));
        assert_eq!(message_type(b"MSH|^~\\&|A|B|C|D|20261225||ORU|1|P|2.5\n"), Some("ORU".into()));
        assert_eq!(message_type(b"MSH#^~\\&#A#B#C#D#1##MDM^T02#1"), Some("MDM^T02".into()));
        assert_eq!(message_type(b"MSH|^~\\&|A|B|C|D|1||"), None);
        assert_eq!(message_type(b"{\"resourceType\":\"Patient\"}"), None);
        assert_eq!(message_type(b"MSH|"), None);
    }

    #[test]
    fn a_segment_reads_back_each_message_where_its_index_row_says() {
        let rows: Vec<Row> = ["MSH|^~\\&|A|B|C|D|1||ADT^A01|1|P|2.5\r", "", "MSH|^~\\&|A|B|C|D|1||ORU^R01|2|P|2.5\r"]
            .iter()
            .enumerate()
            .map(|(i, p)| Row {
                id: i as i64 + 1,
                received_at: DateTime::from_timestamp(1_766_600_000 + i as i64, 0).unwrap(),
                status: 1,
                ordering_key: Some("123".into()),
                control_id: None,
                payload: Some(p.as_bytes().to_vec()),
            })
            .collect();
        let mut segment = Segment::default();
        rows.iter().for_each(|r| segment.add(r));
        let stored = segment.compress().unwrap();
        let raw = zstd::bulk::decompress(&stored, segment.raw.len()).unwrap();
        for (i, row) in rows.iter().enumerate() {
            let (o, l) = (segment.index.offset[i] as usize, segment.index.length[i] as usize);
            assert_eq!(&raw[o..o + l], row.payload.as_deref().unwrap());
            let prefix = u32::from_le_bytes(raw[o - 4..o].try_into().unwrap()) as usize;
            assert_eq!(prefix, l, "the length before each message, as the format says");
        }
        assert_eq!(segment.index.message_type[1], None);
        assert_eq!(segment.month, Some((2025, 12)));
        // The frame carries its checksum: a site's `zstd -t` checks it.
        let frame = zstd::zstd_safe::get_frame_content_size(&stored).unwrap();
        assert_eq!(frame, Some(segment.raw.len() as u64));
    }
}
