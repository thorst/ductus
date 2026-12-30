//! PostgreSQL storage: the message log and the work queues.
//!
//! A message is inserted (status pending) before the sender is ACKed, together with one
//! delivery row per destination of its interface. Each destination works through its own
//! pending deliveries (its queue) and marks them done; the message stays pending until every
//! destination is done. Anything pending after a crash is simply picked up again:
//! at-least-once delivery.

mod actions;
mod activity;
mod alerts;
mod api;
mod archive;
mod archive_replay;
mod archive_windows;
mod audit;
mod certificates;
mod clusters;
pub mod cold;
mod deployments;
mod directory;
mod docs;
mod engines;
mod export;
pub mod health;
mod history;
mod key_pauses;
mod lanes;
mod licenses;
mod lifecycle;
mod link;
pub mod migrations;
mod releases;
mod replay;
mod resend_period;
mod retention;
mod scheduled;
pub mod scratch;
mod search;
mod second_factor;
mod storage;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tls;
mod traffic;
mod users;

pub use actions::{Action, Actor, Copy, Dismissed, Edited, Quarantined, Resend, Resent};
pub use activity::{BaselineRow, DestinationActivity, InterfaceActivity, Oldest, PauseRow, Received, Seen};
pub use alerts::{AlertChange, AlertEventRow, AlertRow, NewEvent, OutboxCount, OutboxItem};
pub use api::{
    Browse, LaneRow, MessageRow, PERMISSIONS, Principal, QueueCount, Role, SESSION_PREFIX, SessionFor, SessionLimits,
    TOKEN_PREFIX, Token, allowed_for, clean_permissions,
};
pub use archive::{ArchiveProgress, ArchiveStep, FILL_FOR as ARCHIVE_FILL_FOR, message_type};
pub use archive_replay::{
    ArchiveOf, Archived, MAX_REPLAY, ReplayBatch, ReplayCandidate, ReplayCopy, ReplayedFrom, Segments,
};
pub use archive_windows::{ArchivePurged, ArchiveRule, ArchiveWindows, WindowsApplied};
pub use audit::{ACTIONS as AUDIT_ACTIONS, Audit, AuditFilter, AuditRow, By, PreviousRun};
pub use certificates::{CertificateRow, DOCTOR_RUNS_KEPT, DoctorRunRow};
pub use clusters::{ClusterPlan, ClusterState, DELIVER, INTAKE, Lease, Member, cluster_channel, coordinator_key};
pub use deployments::{
    Brought, Changed, Current, Deployed, NewDeployment, NewVariables, NewVersion, Running, Since, VersionIds,
};
pub use directory::{DirectoryAccount, DirectoryPerson, DirectoryUpdate};
pub use docs::DocsRow;
pub use engines::{EngineLock, EngineRow, NewEngine, Owned};
pub use export::{Import, MOVED, NOT_MOVED, Snapshot, Waiting, latest_schema};
pub use health::{
    IndexHealth, MaintenanceLock, MaintenanceTask, MissingIndex, Needed, Ours, StatementHealth, Survey, TableHealth,
    ident,
};
pub use history::{AuditEntry, DeploymentEntry, DocsEntry, Page as HistoryPage, Part, VersionFiles};
pub use key_pauses::{KeyPause, Resumed};
pub use lanes::{LaneGeneration, LaneWrites, NewGeneration, lane_of};
pub use licenses::InstalledLicense;
pub use lifecycle::Kind as LifecycleKind;
pub use link::{LinkFirst, LinkId, LinkOrigin, LinkPauseRow, LinkStored};
pub use releases::{
    CheckRow, LastDeployed, NewCheck, NewRelease, Place, ProjectRunning, ReleaseContents, ReleaseFile, ReleaseRow,
    ReleaseStored, Run, folder_of,
};
pub use replay::{Original, Recorded};
pub use resend_period::{Counts, MAX_PERIOD_RESEND, PeriodResend, PeriodResent, Which};
pub use retention::{Expired, HELD, HeldArea, HeldInterface, HeldMonth, Kept, RetentionState, Step, TIERS, Tier};
pub use scheduled::{NewScheduled, Scheduled};
pub use search::{Found, Page, SCAN_DAYS, SEARCH_LIMIT, Search, Searched};
pub use second_factor::SecondFactorState;
pub use storage::{ArchiveDay, ArchivePreview, MESSAGE_DAYS_KEPT, MessageDay, Tallied, UpcomingDrop};
pub use traffic::{Arrival, Reader};
pub use users::{
    Accounts, Candidate, FormerName, Lockout, NewUser, SessionRow, User, UserChange, UserName, UserSettings,
};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::postgres::{PgPool, PgPoolOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i16)]
pub enum Status {
    Pending = 0,
    Sent = 1,
    Filtered = 2,
    Quarantined = 3,
    /// A repeat of a message received within the dedupe window. Stored for audit, never delivered.
    Duplicate = 4,
    /// Held by a pause of its message's key for this destination (migration 0044): waits, like
    /// pending, until the key is resumed; the destination's other keys go on.
    Paused = 5,
}

impl Status {
    pub fn from_i16(v: i16) -> Option<Self> {
        Some(match v {
            0 => Status::Pending,
            1 => Status::Sent,
            2 => Status::Filtered,
            3 => Status::Quarantined,
            4 => Status::Duplicate,
            5 => Status::Paused,
            _ => return None,
        })
    }

    pub const ALL: [Status; 6] =
        [Status::Pending, Status::Sent, Status::Filtered, Status::Quarantined, Status::Duplicate, Status::Paused];

    /// From its label (`pending`, `sent`, ...), ignoring case.
    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.label().eq_ignore_ascii_case(label.trim()))
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Sent => "sent",
            Status::Filtered => "filtered",
            Status::Quarantined => "quarantined",
            Status::Duplicate => "duplicate",
            Status::Paused => "paused",
        }
    }
}

impl TryFrom<i16> for Status {
    type Error = String;
    fn try_from(v: i16) -> std::result::Result<Self, String> {
        Status::from_i16(v).ok_or_else(|| format!("unknown status {v}"))
    }
}

pub struct NewMessage<'a> {
    pub interface: &'a str,
    pub partition_key: i32,
    pub ordering_key: Option<&'a str>,
    pub control_id: Option<&'a str>,
    pub payload: &'a [u8],
    /// Don't wait for the disk flush before returning (see `durability: relaxed`).
    pub relaxed: bool,
    /// The interface's destinations (`Store::destination_ids`): each gets a pending delivery.
    pub destinations: &'a [DestinationId],
    /// The retention tier to store it in (the interface's retention, in days).
    pub tier: Tier,
}

/// Duplicate detection for one insert: the message's identifying key and how long keys are remembered.
#[derive(Debug, Clone, Copy)]
pub struct DedupeKey<'a> {
    pub key: &'a str,
    pub window: std::time::Duration,
}

/// Result of an insert with duplicate detection.
#[derive(Debug, Clone, Copy)]
pub struct Stored {
    pub message: MessageRef,
    /// True when the key was seen within the window: stored with status `Duplicate`.
    pub duplicate: bool,
}

/// Many messages from one source, stored in one transaction (one commit) together with the
/// source's progress, e.g. the byte offset reached in a file.
pub struct Batch<'a> {
    pub interface: &'a str,
    pub messages: Vec<BatchMessage<'a>>,
    /// How long dedupe keys are remembered (when messages carry them).
    pub dedupe_window: std::time::Duration,
    pub relaxed: bool,
    /// Saved in the same transaction: `(key, JSON value)`.
    pub state: Option<(&'a str, &'a str)>,
    /// The interface's destinations: each gets a pending delivery of every message queued.
    pub destinations: &'a [DestinationId],
    /// The retention tier to store them in.
    pub tier: Tier,
}

#[derive(Clone)]
pub struct BatchMessage<'a> {
    pub partition_key: i32,
    pub ordering_key: Option<&'a str>,
    pub control_id: Option<&'a str>,
    pub payload: &'a [u8],
    pub dedupe_key: Option<&'a str>,
    /// Routed from another interface: the id of the message there.
    pub origin: Option<i64>,
    /// Stored quarantined at every destination with this reason, never queued: its key couldn't be
    /// read (a key function threw), or its file couldn't be opened (OpenPGP). Not checked for
    /// duplicates.
    pub quarantined: Option<&'a str>,
}

/// Identifies a stored message. `received_at` lets Postgres go straight to the right partition.
#[derive(Debug, Clone, Copy)]
pub struct MessageRef {
    pub id: i64,
    pub received_at: DateTime<Utc>,
}

/// A destination of an interface, as stored (see `Store::destination_ids`).
pub type DestinationId = i32;

#[derive(Debug, sqlx::FromRow)]
pub struct Pending {
    pub id: i64,
    pub received_at: DateTime<Utc>,
    pub payload: Vec<u8>,
    pub attempts: i32,
    /// Routed from another interface: the id of the message there.
    pub origin: Option<i64>,
    /// Its lane (`partition_key`): a read shorter than its limit tells which of the lanes read
    /// have nothing waiting (the runtime's `lanes`).
    pub lane: i32,
    /// How many times a person resent this delivery (migration 0038): part of a Ductus link's
    /// message id, so a resend is a new message to the receiver.
    pub resends: i32,
    /// Its ordering key's value (none: the interface has no `ordering`): what a key pause matches.
    pub ordering_key: Option<String>,
}

impl Pending {
    pub fn reference(&self) -> MessageRef {
        MessageRef { id: self.id, received_at: self.received_at }
    }
}

/// What a destination did with a message: its final status and why, and what was sent if
/// the destination keeps it.
#[derive(Debug, Clone)]
pub struct Done {
    pub message: MessageRef,
    pub status: Status,
    pub reason: Option<String>,
    pub output: Option<Vec<u8>>,
    /// The code version that decided it (`code_versions.id`; `Store::save_versions`), None when
    /// it isn't known.
    pub code_version: Option<i32>,
    /// Sent to the destination's `fallback:` receiver, not its own (1.2.8; `deliveries.fallback`).
    pub fallback: bool,
}

impl Done {
    pub fn sent(message: MessageRef, output: Option<Vec<u8>>) -> Self {
        Self { message, status: Status::Sent, reason: None, output, code_version: None, fallback: false }
    }

    pub fn with(message: MessageRef, status: Status, reason: Option<&str>) -> Self {
        Self { message, status, reason: reason.map(str::to_string), output: None, code_version: None, fallback: false }
    }

    /// Sent to the destination's fallback (1.2.8).
    pub fn to_fallback(self) -> Self {
        Self { fallback: true, ..self }
    }

    /// Decided by code version `id`.
    pub fn by(self, code_version: Option<i32>) -> Self {
        Self { code_version, ..self }
    }
}

/// One destination's record of one message.
#[derive(Debug, sqlx::FromRow)]
pub struct Delivery {
    pub destination: String,
    #[sqlx(try_from = "i16")]
    pub status: Status,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub output: Option<Vec<u8>>,
    /// The code version that decided it (its hash); None while pending, when a person or no code
    /// decided it, or decided by an engine before 0.7.3.2.
    pub code_version: Option<Vec<u8>>,
    /// The deployment that brought that version to the interface (the last one before the
    /// delivery was decided, or the first after when the start's record landed after its first
    /// decisions): when, by whom, why.
    pub deployed_at: Option<DateTime<Utc>>,
    pub deployed_by: Option<String>,
    pub deployed_reason: Option<String>,
    /// Sent to the destination's `fallback:` receiver (1.2.8); false otherwise.
    pub fallback: bool,
}

/// What `Store::reconcile` changed to make stored deliveries match the configured destinations.
#[derive(Debug, Default, PartialEq)]
pub struct Reconciled {
    /// Deliveries created, per interface: messages in flight with no row for a destination
    /// (the destination was added).
    pub added: Vec<(String, i64)>,
    /// Pending deliveries to destinations no longer configured, now filtered:
    /// `(interface, destination, count)`.
    pub removed: Vec<(String, String, i64)>,
}

/// How long partition maintenance waits for a table lock before giving up (see
/// `Store::ensure_partitions`).
const PARTITION_LOCK_TIMEOUT: &str = "SET LOCAL lock_timeout = '2s'";

/// A `WHERE` condition, true either way, that turns this transaction's `synchronous_commit` off
/// when the bool parameter `$n` is true: `durability: relaxed` inside the statement itself, so a
/// relaxed message costs the round trips a strict one does (0.8.5: a `BEGIN` / `SET LOCAL` /
/// `COMMIT` around it cost three more, and made relaxed slower than strict once the database was
/// a millisecond away). `set_config(…, true)` is local to the transaction: alone on the
/// connection, the statement is its own transaction, committed when it ends, and that commit
/// reads the setting; the next statement has the session's again. `CASE` evaluates its branch
/// only when the condition holds, so a strict statement never runs `set_config`; a condition in
/// `WHERE` is evaluated where an unreferenced subquery would be optimised away. (A macro, not a
/// const, so `concat!` can build whole statements with it; defined before its first use.)
macro_rules! relaxed_when {
    ($n:literal) => {
        concat!("CASE WHEN ", $n, "::bool THEN set_config('synchronous_commit', 'off', true) = 'off' ELSE true END")
    };
}

/// The `BEGIN` of a transaction whose commit doesn't wait for the disk: one round trip, where
/// `BEGIN` and then `SET LOCAL` took two.
const BEGIN_RELAXED: &str = "BEGIN; SET LOCAL synchronous_commit = off";

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    /// The engine this store records deliveries for (`for_engine`): each delivery's status passes
    /// the fence (`ductus_fence`, migration 0048). None: tools and tests, unfenced.
    engine: Option<std::sync::Arc<str>>,
    /// The engine is a member of a cluster (1.2.3): each delivery's status also passes its lane's
    /// fence (`ductus_lane_fence`, migration 0049), so a member whose lane moved stops sending it.
    clustered: bool,
    /// The cold tier's objects (1.3.6, the official build's), shared by every clone of this store:
    /// set once at the engine's start (`set_cold`). Unset: a cold segment is refused, saying so.
    cold: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<dyn cold::ColdStore>>>,
}

/// The fence's error (SQLSTATE DU001, `ductus_fence`): another engine took this one's interface
/// over while it was cut off; it must stop sending (1.2.2).
pub const FENCED: &str = "DU001";

/// Whether `e` is the fence's: this engine no longer runs the interface (`FENCED`).
pub fn fenced(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        cause
            .downcast_ref::<sqlx::Error>()
            .and_then(|e| e.as_database_error())
            .is_some_and(|e| e.code().as_deref() == Some(FENCED))
    })
}

impl Store {
    /// What `update_deliveries` checks: this store's engine, and whether it's a cluster member.
    fn fence(&self) -> (Option<&str>, bool) {
        (self.engine.as_deref(), self.clustered)
    }

    /// This store, recording deliveries for engine `instance`: a status is saved only while the
    /// engine still owns the destination's interface (no owner passes too), else the save fails
    /// with the fence's error (`fenced`). One check per flush, in the same statement.
    pub fn for_engine(&self, instance: &str) -> Self {
        Self {
            pool: self.pool.clone(),
            engine: Some(instance.into()),
            clustered: self.clustered,
            cold: self.cold.clone(),
        }
    }

    /// This store as a cluster member's (1.2.3): each saved status also passes its lane's fence,
    /// one lookup per row (a clustered engine's only: others skip it).
    pub fn in_cluster(&self) -> Self {
        Self { clustered: true, ..self.clone() }
    }

    /// Connect, apply migrations, and make sure upcoming partitions exist. The URL's TLS is
    /// libpq's (`sslmode`, `sslrootcert`, `sslcert`, `sslkey`; `prefer` by default), trusting the
    /// system's certificates plus `sslrootcert`; a refusal says why in words.
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self> {
        let pool = tls::connect_pool(url, tls::pool_options().max_connections(max_connections)).await?;
        let mut migrator = migrations::migrator();
        // A newer engine may have applied migrations this binary doesn't know. Migrations are
        // expand-only, so older binaries keep working: that's what makes rollback safe.
        migrator.set_ignore_missing(true);
        migrations::run(&pool, &migrator).await?;
        let store = Self { pool, engine: None, clustered: false, cold: Default::default() };
        // Today's partition must exist before anything is received, so keep trying for a while
        // if a long query holds the tables (each try gives up quickly; see ensure_partitions).
        let mut tries = 0;
        while let Err(e) = store.ensure_partitions(3).await {
            tries += 1;
            if tries == 20 {
                return Err(e);
            }
            tracing::warn!(error = %format!("{e:#}"), "creating partitions; trying again");
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
        Ok(store)
    }

    /// Connect without changing anything: no migrations, no partitions. For commands that only
    /// read (`ductus validate`, `ductus owners`), which may run with a newer binary than the
    /// engines on that database, before it is deployed.
    pub async fn connect_read_only(url: &str) -> Result<Self> {
        let pool = tls::connect_pool(url, tls::pool_options().max_connections(2)).await?;
        Ok(Self { pool, engine: None, clustered: false, cold: Default::default() })
    }

    /// A store that connects on its first query, with nothing checked, migrated or made: for
    /// tests of code that holds a store but doesn't reach the database.
    pub fn lazy(url: &str) -> Result<Self> {
        Ok(Self {
            pool: PgPoolOptions::new().max_connections(1).connect_lazy(url)?,
            engine: None,
            clustered: false,
            cold: Default::default(),
        })
    }

    /// The pool's connections: `(open, idle)` (the stall detector's report, `ductus_runtime::stall`).
    pub fn connections(&self) -> (u32, usize) {
        (self.pool.size(), self.pool.num_idle())
    }

    /// The TLS version of a connection to this database as the server reports it (`TLSv1.3`),
    /// None when plain. Every pool connection is made the same way, so one tells for all.
    pub async fn tls_version(&self) -> Result<Option<String>> {
        tls::version(&self.pool).await
    }

    /// Day partitions from yesterday to `days_ahead` days ahead, for `messages` and then
    /// `deliveries`.
    ///
    /// - Two transactions, so the two tables are never locked together: settling a status
    ///   locks them in the other order, and the two could deadlock (migration 0006).
    /// - Each waits at most `PARTITION_LOCK_TIMEOUT` for its table lock, then fails. Creating a
    ///   partition must wait for every open query on the table (a long report, say), and while
    ///   it waits, every later statement on the table queues behind it: inserts, so ACKs, would
    ///   stall for as long as the report runs. Partitions are made days ahead, so failing now
    ///   and trying again in an hour costs nothing.
    /// - The last resort: when tomorrow's partitions are still missing (every try for days was
    ///   blocked), it waits for the locks however long it takes. New messages then wait behind
    ///   it for as long as the blocking query runs, which beats having no partition to store
    ///   them in at midnight.
    /// - Nothing to create: no statement takes a lock at all.
    pub async fn ensure_partitions(&self, days_ahead: i32) -> Result<()> {
        self.ensure_partitions_urgent_within(days_ahead, 1).await
    }

    /// `ensure_partitions`, waiting without limit when a missing day is `urgent_within` days
    /// ahead or nearer. Separate for tests, which can't drop tomorrow's partitions.
    #[doc(hidden)]
    pub async fn ensure_partitions_urgent_within(&self, days_ahead: i32, urgent_within: i32) -> Result<()> {
        let missing = self.first_missing_partition_day(days_ahead).await?;
        if missing > days_ahead {
            return Ok(());
        }
        let urgent = missing <= urgent_within;
        if urgent && missing > 0 {
            tracing::warn!(
                days_ahead = missing,
                "a partition needed soon is missing (earlier tries were blocked by a long-held lock): waiting for the lock; new messages wait until it's created"
            );
        }
        let lock = if urgent { "SET LOCAL lock_timeout = 0" } else { PARTITION_LOCK_TIMEOUT };
        // One tier per transaction: each locks only its own tier's table, briefly (holding two
        // at once can deadlock with queries, which lock them all: migration 0010).
        for tier in TIERS {
            let mut tx = self.pool.begin().await?;
            sqlx::query(lock).execute(&mut *tx).await?;
            sqlx::query("SELECT ductus_ensure_tier_partitions('messages', $1, $2)")
                .bind(i32::from(tier))
                .bind(days_ahead)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("creating message partitions ({tier}d tier)"))?;
            tx.commit().await?;
        }
        for tier in TIERS {
            let mut tx = self.pool.begin().await?;
            sqlx::query(lock).execute(&mut *tx).await?;
            sqlx::query("SELECT ductus_ensure_delivery_partitions($1)")
                .bind(i32::from(tier))
                .execute(&mut *tx)
                .await
                .with_context(|| format!("creating delivery partitions ({tier}d tier)"))?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// The first day from today (0) to `days_ahead` without its `messages` and `deliveries`
    /// partitions in every tier; `days_ahead + 1` if none is missing. Reads the catalog only.
    pub async fn first_missing_partition_day(&self, days_ahead: i32) -> Result<i32> {
        let day = sqlx::query_scalar(
            "SELECT coalesce(min(i), $1 + 1) FROM generate_series(0, $1) i, unnest(ductus_tiers()) t,
                 LATERAL (SELECT format('_t%s_%s', t, to_char(date_trunc(ductus_tier_unit(t), (current_date + i)::timestamp), 'YYYYMMDD')) AS leaf) l
             WHERE to_regclass('messages' || l.leaf) IS NULL OR to_regclass('deliveries' || l.leaf) IS NULL",
        )
        .bind(days_ahead)
        .fetch_one(&self.pool)
        .await
        .context("checking partitions")?;
        Ok(day)
    }

    pub async fn insert(&self, m: NewMessage<'_>) -> Result<MessageRef> {
        let query = sqlx::query_as::<_, (i64, DateTime<Utc>)>(INSERT_ONE)
            .bind(m.interface)
            .bind(m.partition_key)
            .bind(m.ordering_key)
            .bind(m.control_id)
            .bind(m.payload)
            .bind(Status::Pending as i16)
            .bind(m.destinations)
            .bind(m.tier)
            .bind(m.relaxed);
        let (id, received_at) = query.fetch_one(&self.pool).await.context("inserting message")?;
        Ok(MessageRef { id, received_at })
    }

    /// Store a message quarantined at every destination with `reason`, never queued: its key
    /// couldn't be read (a key function threw or ran away). Someone looks, and resends it or
    /// dismisses it, as any quarantined message.
    pub async fn insert_quarantined(&self, m: NewMessage<'_>, reason: &str) -> Result<MessageRef> {
        let (id, received_at) = sqlx::query_as::<_, (i64, DateTime<Utc>)>(concat!(
            "WITH m AS (
                 INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, tier, last_error)
                 VALUES ($1, $2, $3, $4, $5, 3, $7, $8) RETURNING id, received_at
             ), quarantined AS (
                 INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier, status, last_error)
                 SELECT m.id, m.received_at, d, $2, $7, 3, $8 FROM m, unnest($6::int[]) d
             )
             SELECT id, received_at FROM m WHERE ",
            relaxed_when!("$9")
        ))
        .bind(m.interface)
        .bind(m.partition_key)
        .bind(m.ordering_key)
        .bind(m.control_id)
        .bind(m.payload)
        .bind(m.destinations)
        .bind(m.tier)
        .bind(reason)
        .bind(m.relaxed)
        .fetch_one(&self.pool)
        .await
        .context("inserting a quarantined message")?;
        Ok(MessageRef { id, received_at })
    }

    /// Insert with duplicate detection, in one transaction (one commit, same durability cost
    /// as a plain insert). Duplicates are stored with status `Duplicate` for audit.
    pub async fn insert_deduped(&self, m: NewMessage<'_>, dedupe: DedupeKey<'_>) -> Result<Stored> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        // New key, or an old one outside the window: claim it. Otherwise nothing is returned.
        let claimed = sqlx::query(
            "INSERT INTO dedupe_keys (interface, key) VALUES ($1, $2)
             ON CONFLICT (interface, key) DO UPDATE SET seen_at = now()
                 WHERE dedupe_keys.seen_at < now() - make_interval(secs => $3)
             RETURNING 1",
        )
        .bind(m.interface)
        .bind(dedupe.key)
        .bind(dedupe.window.as_secs_f64())
        .fetch_optional(&mut *tx)
        .await
        .context("checking for duplicate")?;
        let duplicate = claimed.is_none();

        let (id, received_at) = sqlx::query_as::<_, (i64, DateTime<Utc>)>(INSERT_ONE)
            .bind(m.interface)
            .bind(m.partition_key)
            .bind(m.ordering_key)
            .bind(m.control_id)
            .bind(m.payload)
            .bind(if duplicate { Status::Duplicate } else { Status::Pending } as i16)
            .bind(if duplicate { &[][..] } else { m.destinations }) // duplicates aren't delivered
            .bind(m.tier)
            .bind(m.relaxed) // the transaction's commit, as `SET LOCAL` would, without its round trip
            .fetch_one(&mut *tx)
            .await
            .context("inserting message")?;
        tx.commit().await.context("committing message")?;
        Ok(Stored { message: MessageRef { id, received_at }, duplicate })
    }

    /// Store a batch in one transaction. Returns, per message, whether it was a duplicate
    /// (stored with status `Duplicate`, not queued). A key repeated within the batch counts
    /// as a duplicate after its first occurrence.
    pub async fn insert_batch(&self, batch: &Batch<'_>) -> Result<Vec<bool>> {
        Ok(self.insert_batch_stored(batch).await?.into_iter().map(|(duplicate, _)| duplicate).collect())
    }

    /// `insert_batch`, saying also where each message was stored.
    pub async fn insert_batch_stored(&self, batch: &Batch<'_>) -> Result<Vec<(bool, MessageRef)>> {
        let mut tx = if batch.relaxed { self.pool.begin_with(BEGIN_RELAXED).await } else { self.pool.begin().await }
            .context("starting transaction")?;
        let stored = insert_batch_stored_in(&mut tx, batch).await?;
        tx.commit().await.context("committing messages")?;
        Ok(stored)
    }

    /// A destination that routes to another interface: store `done` (its statuses) and `routed`
    /// (the messages it sent, as the target interface's batch; each `origin` is the id of a
    /// message in `done`) in one transaction, so each routed message is queued in the target
    /// exactly once. Returns, per routed message, whether it was queued there: not if it was a
    /// duplicate (the target's dedupe), or if its delivery here wasn't pending any more (a retry
    /// of a call that committed: then it was routed the first time).
    ///
    /// The commit doesn't wait for the disk flush: nothing outside the database has been told
    /// anything, so if the database loses the commit, it loses all of it, and the deliveries
    /// are simply still pending and routed again. (Later durable commits flush it anyway.)
    pub async fn finish_routed(
        &self,
        destination: DestinationId,
        done: &[Done],
        routed: &Batch<'_>,
    ) -> Result<Vec<bool>> {
        Ok(self.finish_routed_stored(destination, done, routed).await?.iter().map(Option::is_some).collect())
    }

    /// `finish_routed`, saying where each message queued in the target was stored.
    pub async fn finish_routed_stored(
        &self,
        destination: DestinationId,
        done: &[Done],
        routed: &Batch<'_>,
    ) -> Result<Vec<Option<MessageRef>>> {
        let fresh = |finished: &std::collections::HashSet<i64>, m: &BatchMessage| {
            m.origin.is_some_and(|o| finished.contains(&o))
        };
        // The whole transaction runs again if a delivery moved under it (`retrying`).
        let (finished, stored) = retrying(|| async {
            let mut tx = self.pool.begin_with(BEGIN_RELAXED).await.context("starting transaction")?;
            let finished: std::collections::HashSet<i64> =
                update_deliveries(&mut tx, destination, done, self.fence()).await?.into_iter().collect();
            let messages = routed.messages.iter().filter(|m| fresh(&finished, m)).cloned().collect();
            let stored = insert_batch_stored_in(&mut tx, &Batch { messages, ..*routed }).await.context("routing")?;
            tx.commit().await.context("committing routed messages")?;
            anyhow::Ok((finished, stored))
        })
        .await?;
        let mut stored = stored.into_iter();
        let mut next = || stored.next().filter(|(duplicate, _)| !duplicate).map(|(_, message)| message);
        let queued = routed.messages.iter().map(|m| if fresh(&finished, m) { next() } else { None }).collect();
        let messages: Vec<MessageRef> = done.iter().map(|d| d.message).collect();
        self.settle_saved(&messages).await?;
        Ok(queued)
    }

    /// Store a scheduled run's message and the schedule's `state` (JSON, under `key`) together,
    /// unless the previous run is still pending (runs are one at a time): then `skipped_state`
    /// is saved instead and `None` is returned.
    pub async fn insert_scheduled(
        &self,
        m: NewMessage<'_>,
        key: &str,
        state: &str,
        skipped_state: &str,
    ) -> Result<Option<MessageRef>> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        let busy: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages WHERE interface = $1 AND status = 0)")
                .bind(m.interface)
                .fetch_one(&mut *tx)
                .await
                .context("checking for a pending run")?;
        let stored = if busy {
            None
        } else {
            let (id, received_at) = sqlx::query_as::<_, (i64, DateTime<Utc>)>(INSERT_ONE)
                .bind(m.interface)
                .bind(m.partition_key)
                .bind(m.ordering_key)
                .bind(m.control_id)
                .bind(m.payload)
                .bind(Status::Pending as i16)
                .bind(m.destinations)
                .bind(m.tier)
                .bind(false) // a schedule's run and its state are stored durably
                .fetch_one(&mut *tx)
                .await
                .context("inserting message")?;
            Some(MessageRef { id, received_at })
        };
        save_state(&mut tx, m.interface, key, if stored.is_some() { state } else { skipped_state }).await?;
        tx.commit().await.context("committing scheduled run")?;
        Ok(stored)
    }

    /// When this database's first migration ran, in microseconds: a number of its own that never
    /// changes (a restored copy keeps it). Traces' ids start from it.
    pub async fn birthday(&self) -> Result<i64> {
        sqlx::query_scalar("SELECT (extract(epoch FROM min(installed_on)) * 1000000)::int8 FROM _sqlx_migrations")
            .fetch_one(&self.pool)
            .await
            .context("reading when the database was made")
    }

    /// A source's saved state (JSON), if any.
    pub async fn source_state(&self, interface: &str, key: &str) -> Result<Option<String>> {
        sqlx::query_scalar("SELECT value::text FROM source_state WHERE interface = $1 AND key = $2")
            .bind(interface)
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .context("reading source state")
    }

    pub async fn delete_source_state(&self, interface: &str, key: &str) -> Result<()> {
        sqlx::query("DELETE FROM source_state WHERE interface = $1 AND key = $2")
            .bind(interface)
            .bind(key)
            .execute(&self.pool)
            .await
            .context("deleting source state")?;
        Ok(())
    }

    /// Forget dedupe keys older than `age` (keeps the table small).
    pub async fn purge_dedupe_keys(&self, age: std::time::Duration) -> Result<u64> {
        let result = sqlx::query("DELETE FROM dedupe_keys WHERE seen_at < now() - make_interval(secs => $1)")
            .bind(age.as_secs_f64())
            .execute(&self.pool)
            .await
            .context("purging dedupe keys")?;
        Ok(result.rows_affected())
    }

    /// A destination's oldest pending messages in the given lanes. The caller must be the only
    /// owner of these lanes for this destination; that's what makes per-key ordering hold
    /// without row locks.
    ///
    /// The queue rows come first, then each message is looked up by its key (`LATERAL ... LIMIT
    /// 1`, which Postgres can't turn into a join). As a join, Postgres priced looking a message up
    /// in ~100 partitions above scanning them, and hashed every message stored (it grows with
    /// the day's volume: one destination drained at 429/s instead of ~1,500/s).
    ///
    /// The deliveries come from `deliveries_queue` in message order (migration 0011), which stops
    /// after `limit` rows however many are waiting or were delivered before them.
    pub async fn pending(&self, destination: DestinationId, partitions: &[i32], limit: i64) -> Result<Vec<Pending>> {
        sqlx::query_as::<_, Pending>(QUEUE_READ)
            .bind(destination)
            .bind(partitions)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .context("reading pending messages")
    }

    /// Of `destinations`, those with a pending delivery in any lane: what the engine's queue check
    /// wakes (the runtime's `queue_check.rs`). One statement for all of them, one probe of
    /// `deliveries_queue` each, however long the queues are.
    pub async fn destinations_waiting(&self, destinations: &[DestinationId]) -> Result<Vec<DestinationId>> {
        sqlx::query_scalar(
            "SELECT d FROM unnest($1::int[]) d
             WHERE EXISTS (SELECT 1 FROM deliveries WHERE destination_id = d AND status = 0)",
        )
        .bind(destinations)
        .fetch_all(&self.pool)
        .await
        .context("checking which destinations have messages waiting")
    }

    /// Record what a destination did with messages (sent, filtered, quarantined), in one
    /// statement, then their overall status.
    pub async fn finish(&self, destination: DestinationId, done: &[Done]) -> Result<()> {
        if done.is_empty() {
            return Ok(());
        }
        retrying(|| async {
            let mut connection = self.pool.acquire().await.context("connecting")?;
            update_deliveries(&mut connection, destination, done, self.fence()).await
        })
        .await?;
        let messages: Vec<MessageRef> = done.iter().map(|d| d.message).collect();
        self.settle_saved(&messages).await
    }

    /// Bring the overall status of `messages` up to date with their deliveries: still pending
    /// while any destination is; then quarantined if any destination quarantined it (someone
    /// must look), else sent if any destination got it, else filtered.
    ///
    /// Must run after the delivery updates are committed, as a statement of its own: then of
    /// two destinations finishing the same message at once, the later one always sees both done.
    /// (In one statement or transaction, each could see the other still pending, and the
    /// message would stay pending forever.)
    ///
    /// The pending messages are locked first, in id order, in a statement of their own; the
    /// deliveries are read after, by a second statement (a fresh snapshot). Both matter:
    /// - Several destinations settle overlapping sets of messages at once: left to the plan, the
    ///   lock order followed a hash join or a scan, and two settles could lock the same rows in
    ///   opposite orders (a deadlock, seen with routes, which settle the same messages within
    ///   milliseconds of each other).
    /// - A resend puts a finished delivery back to pending (`Store::resend`, holding the
    ///   message's lock). A statement reads as of when it started, so one that read the
    ///   deliveries and then waited for the lock would settle from the delivery as it was before
    ///   the resend: the message quarantined with a delivery pending again, and startup's
    ///   `reconcile` would then undo the resend. Reading after the lock sees it.
    ///
    /// A retention change (or the held area) can move a message another destination just
    /// finished to another tier while this statement has it in view. Postgres then can't
    /// re-check the row (as it does after an ordinary update) and fails the statement ("already
    /// moved to another partition", a serialization failure). Settling again is safe and finds
    /// that message done (`retrying`).
    async fn settle(&self, messages: &[MessageRef]) -> Result<()> {
        retrying(|| self.settle_once(messages)).await
    }

    /// `settle` for statuses a destination has just saved, trying until it works. They're
    /// committed: returning an error would make the worker save them again, and by then an
    /// operator may have resent one of those deliveries (pending again), which saving again
    /// would mark done without sending it. Until the database answers, the worker waits here
    /// instead of in its own retry loop.
    async fn settle_saved(&self, messages: &[MessageRef]) -> Result<()> {
        let mut wait = std::time::Duration::from_millis(100);
        loop {
            match self.settle(messages).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "statuses saved, settling their messages failed; trying again");
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(std::time::Duration::from_secs(5));
                }
            }
        }
    }

    async fn settle_once(&self, messages: &[MessageRef]) -> Result<()> {
        let ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
        let times: Vec<DateTime<Utc>> = messages.iter().map(|m| m.received_at).collect();
        let Some((first, last)) = span(&times) else { return Ok(()) };
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        sqlx::query(SETTLE_LOCK)
            .bind(&ids)
            .bind(&times)
            .bind(first)
            .bind(last)
            .execute(&mut *tx)
            .await
            .context("locking messages to settle")?;
        sqlx::query(SETTLE)
            .bind(&ids)
            .bind(&times)
            .bind(first)
            .bind(last)
            .execute(&mut *tx)
            .await
            .context("updating message status")?;
        tx.commit().await.context("committing message status")?;
        Ok(())
    }

    /// Record a failed attempt to deliver to a destination; returns its new attempt count.
    pub async fn record_failure(&self, m: MessageRef, destination: DestinationId, error: &str) -> Result<i32> {
        let (attempts,) = retrying(|| {
            sqlx::query_as::<_, (i32,)>(
                "UPDATE deliveries SET attempts = attempts + 1, last_error = $4, updated_at = now()
                 WHERE message_id = $1 AND received_at = $2 AND destination_id = $3 RETURNING attempts",
            )
            .bind(m.id)
            .bind(m.received_at)
            .bind(destination)
            .bind(error)
            .fetch_one(&self.pool)
        })
        .await
        .context("recording failure")?;
        Ok(attempts)
    }

    /// Make the stored deliveries of the interfaces in `destinations` (pairs of interface and
    /// destination name: every destination of every queued interface) match them, before any
    /// worker starts. All interfaces at once, so startup costs the same few queries for 1,000
    /// interfaces as for one. For each interface:
    /// - a pending delivery whose message isn't pending any more takes the message's status
    ///   (an older version, which knows only `messages.status`, finished it);
    /// - messages in flight (a delivery pending) get a delivery for every destination they lack
    ///   one for (the destination was added: messages still in flight go to it too);
    /// - pending deliveries to destinations no longer configured are filtered (renaming a
    ///   destination moves its backlog to the new name, through the step above).
    ///
    /// `ids`: the destinations' ids (`destination_ids`). Then `settle_finished`, which workers
    /// don't wait for.
    pub async fn reconcile(&self, destinations: &[(String, String)], ids: &[DestinationId]) -> Result<Reconciled> {
        let interfaces: Vec<&str> = destinations.iter().map(|(i, _)| i.as_str()).collect();
        sqlx::query(
            "UPDATE deliveries d SET status = m.status, updated_at = now()
             FROM messages m
             WHERE d.destination_id = ANY(ARRAY(SELECT id FROM destinations WHERE interface = ANY($1))) AND d.status = 0
               AND m.id = d.message_id AND m.received_at = d.received_at AND m.status <> 0",
        )
        .bind(&interfaces)
        .execute(&self.pool)
        .await
        .context("syncing deliveries finished elsewhere")?;
        // Only the missing ones are inserted: letting every pending message's insert run into its
        // existing row (ON CONFLICT) took 0.9 s with 300,000 waiting; looking first is cheaper.
        // The messages in flight are found from their pending deliveries (to any destination the
        // interface ever had), not from `messages_pending`: nothing reads that index while the
        // engine runs, so it fills with entries of messages already sent until the next vacuum,
        // and the first scan after a day's traffic visited each of them in the table (1.0 soak:
        // 103 s at 10 M rows). Workers read `deliveries_queue` from its head all day, which marks
        // its dead entries as they pass. Every version 1.0 runs beside (0.9 on) stores a message
        // with its deliveries, so a message in flight always has one pending.
        let added: Vec<(String, i64)> = sqlx::query_as(RECONCILE_ADD)
            .bind(&interfaces)
            .bind(ids)
            .fetch_all(&self.pool)
            .await
            .context("adding deliveries")?;
        let removed: Vec<(String, String, i64)> = sqlx::query_as(
            "WITH removed AS (
                 UPDATE deliveries d
                 SET status = 2, updated_at = now(),
                     last_error = 'destination `' || t.name || '` was removed from interface.yaml'
                 FROM destinations t
                 WHERE d.destination_id = ANY(ARRAY(SELECT id FROM destinations WHERE interface = ANY($1) AND id <> ALL($2)))
                   AND t.id = d.destination_id AND d.status = 0
                 RETURNING t.interface, t.name
             ), unpaused AS (
                 -- Held by a key pause (found through what the pause recorded: no index on
                 -- `deliveries` finds status 5), and the pauses with them.
                 DELETE FROM paused_deliveries p USING destinations t
                 WHERE t.id = p.destination_id AND t.interface = ANY($1) AND p.destination_id <> ALL($2)
                 RETURNING p.destination_id, p.message_id, p.received_at
             ), pauses_gone AS (
                 DELETE FROM key_pauses k USING destinations t
                 WHERE t.id = k.destination_id AND t.interface = ANY($1) AND k.destination_id <> ALL($2)
             ), removed_paused AS (
                 UPDATE deliveries d
                 SET status = 2, updated_at = now(),
                     last_error = 'destination `' || t.name || '` was removed from interface.yaml'
                 FROM unpaused p JOIN destinations t ON t.id = p.destination_id
                 WHERE d.message_id = p.message_id AND d.received_at = p.received_at
                   AND d.destination_id = p.destination_id AND d.status = 5
                 RETURNING t.interface, t.name
             )
             SELECT interface, name, count(*) FROM (SELECT * FROM removed UNION ALL SELECT * FROM removed_paused) r
             GROUP BY 1, 2 ORDER BY 1, 2",
        )
        .bind(&interfaces)
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .context("filtering deliveries to removed destinations")?;
        Ok(Reconciled { added, removed })
    }

    /// Which of `interfaces` have anything waiting: a pending delivery to any destination they
    /// ever had (removed ones too). The others have nothing for `reconcile` to change, and their
    /// workers nothing to read at start. A message pending with none of its deliveries pending
    /// (a crash between the last delivery's update and its settle) needs no worker:
    /// `settle_finished` gives it its status beside the start.
    ///
    /// A loose index scan of `deliveries_queue` (the next destination after the last), so the cost
    /// is the number of destinations with a backlog, not the backlog: ~20 ms for 1,001 interfaces
    /// whether one has 300,000 waiting or none has any. Reading every queue at start instead kept
    /// a 32-connection pool busy for ~0.6 s at 1,001 interfaces. Not `messages_pending`: nothing
    /// reads it while the engine runs, so after a day's traffic its first scan visited every
    /// entry of a message sent since the last vacuum in the table (1.0 soak: 103 s of a start
    /// after `kill -9`, 10 M rows); workers keep `deliveries_queue`'s dead entries marked.
    pub async fn with_waiting(&self, interfaces: &[String]) -> Result<std::collections::HashSet<String>> {
        let destinations: Vec<(DestinationId, String)> =
            sqlx::query_as("SELECT id, interface FROM destinations WHERE interface = ANY($1)")
                .bind(interfaces)
                .fetch_all(&self.pool)
                .await
                .context("reading destinations")?;
        let ids: Vec<DestinationId> = destinations.iter().map(|(id, _)| *id).collect();
        let delivering: Vec<DestinationId> = sqlx::query_scalar(
            "WITH RECURSIVE w AS (
                 SELECT (SELECT min(destination_id) FROM deliveries WHERE status = 0 AND destination_id = ANY($1)) AS id
                 UNION ALL
                 SELECT (SELECT min(destination_id) FROM deliveries
                         WHERE status = 0 AND destination_id = ANY($1) AND destination_id > w.id)
                 FROM w WHERE w.id IS NOT NULL)
             SELECT id FROM w WHERE id IS NOT NULL",
        )
        .bind(&ids)
        .fetch_all(&self.pool)
        .await
        .context("finding destinations with pending deliveries")?;
        let by_id: std::collections::HashMap<DestinationId, String> = destinations.into_iter().collect();
        Ok(delivering.into_iter().filter_map(|id| by_id.get(&id).cloned()).collect())
    }

    /// Messages of `interfaces` still pending though none of their deliveries is (a crash
    /// between a delivery's update and the settle after it; `reconcile`'s changes) get their
    /// overall status. Returns how many. Workers don't read `messages.status`, so this can run
    /// after they start (it locks like any settle).
    ///
    /// It reads `messages_pending`, the only thing that does: the start runs it beside itself, for
    /// every queued interface. After a day's traffic its first scan visits, in the table, every
    /// message sent since the last vacuum (up to ~100 s of reads on a SATA SSD at 10 M rows: the
    /// soak's start after `kill -9`, when the start itself waited for it); the scan marks those
    /// entries, so the next start before a vacuum finds them cheap.
    pub async fn settle_finished(&self, interfaces: &[String]) -> Result<u64> {
        let done: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
            "SELECT id, received_at FROM messages m
             WHERE interface = ANY($1) AND status = 0 AND NOT EXISTS (
                 SELECT 1 FROM deliveries d
                 WHERE d.message_id = m.id AND d.received_at = m.received_at AND d.status IN (0, 5))",
        )
        .bind(interfaces)
        .fetch_all(&self.pool)
        .await
        .context("finding finished messages")?;
        let done: Vec<MessageRef> = done.into_iter().map(|(id, received_at)| MessageRef { id, received_at }).collect();
        self.settle(&done).await?;
        Ok(done.len() as u64)
    }

    /// The ids of destinations (pairs of interface and destination name), in the same order,
    /// registering the ones not seen before.
    pub async fn destination_ids(&self, destinations: &[(String, String)]) -> Result<Vec<DestinationId>> {
        let (interfaces, names): (Vec<&str>, Vec<&str>) =
            destinations.iter().map(|(i, d)| (i.as_str(), d.as_str())).unzip();
        let read = async || -> Result<Vec<DestinationId>> {
            sqlx::query_scalar(
                "SELECT t.id FROM unnest($1::text[], $2::text[]) WITH ORDINALITY AS c(interface, name, n)
                 JOIN destinations t ON t.interface = c.interface AND t.name = c.name ORDER BY c.n",
            )
            .bind(&interfaces)
            .bind(&names)
            .fetch_all(&self.pool)
            .await
            .context("reading destination ids")
        };
        // Usually all are known: inserting them anyway costs a conflict check each.
        let ids = read().await?;
        if ids.len() == destinations.len() {
            return Ok(ids);
        }
        sqlx::query(
            "INSERT INTO destinations (interface, name) SELECT * FROM unnest($1::text[], $2::text[])
             ON CONFLICT DO NOTHING",
        )
        .bind(&interfaces)
        .bind(&names)
        .execute(&self.pool)
        .await
        .context("registering destinations")?;
        read().await
    }

    /// Every destination's record of a message, by destination name.
    pub async fn deliveries(&self, m: MessageRef) -> Result<Vec<Delivery>> {
        sqlx::query_as::<_, Delivery>(
            "SELECT t.name AS destination, d.status, d.attempts, d.last_error, d.output,
                    v.hash AS code_version, dep.at AS deployed_at, dep.by_name AS deployed_by,
                    dep.reason AS deployed_reason, coalesce(d.fallback, false) AS fallback
             FROM deliveries d JOIN destinations t ON t.id = d.destination_id
             LEFT JOIN code_versions v ON v.id = d.code_version
             LEFT JOIN LATERAL (
                 -- The last deployment of that version before the decision; else the first after
                 -- it: a start records its deployment beside it, so its first decisions can come
                 -- milliseconds before the row does.
                 SELECT p.at, p.by_name, p.reason FROM deployment_changes c JOIN deployments p ON p.id = c.deployment_id
                 WHERE c.interface = t.interface AND c.to_version = d.code_version
                 ORDER BY p.at <= d.updated_at DESC,
                          CASE WHEN p.at <= d.updated_at THEN -c.deployment_id ELSE c.deployment_id END
                 LIMIT 1
             ) dep ON true
             WHERE d.message_id = $1 AND d.received_at = $2 ORDER BY t.name",
        )
        .bind(m.id)
        .bind(m.received_at)
        .fetch_all(&self.pool)
        .await
        .context("reading deliveries")
    }

    /// Payloads of an interface's messages with a status, oldest first (for tests and tools).
    pub async fn payloads(&self, interface: &str, status: Status) -> Result<Vec<Vec<u8>>> {
        sqlx::query_scalar("SELECT payload FROM messages WHERE interface = $1 AND status = $2 ORDER BY id")
            .bind(interface)
            .bind(status as i16)
            .fetch_all(&self.pool)
            .await
            .context("reading messages")
    }

    /// Message counts by interface and status.
    pub async fn counts(&self) -> Result<Vec<(String, Status, i64)>> {
        let rows = sqlx::query_as::<_, (String, i16, i64)>(
            "SELECT interface, status, count(*) FROM messages GROUP BY 1, 2 ORDER BY 1, 2",
        )
        .fetch_all(&self.pool)
        .await
        .context("counting messages")?;
        Ok(rows.into_iter().filter_map(|(i, s, n)| Status::from_i16(s).map(|s| (i, s, n))).collect())
    }

    /// Delivery counts by interface, destination and status.
    pub async fn delivery_counts(&self) -> Result<Vec<(String, String, Status, i64)>> {
        let rows = sqlx::query_as::<_, (String, String, i16, i64)>(
            "SELECT t.interface, t.name, d.status, count(*)
             FROM deliveries d JOIN destinations t ON t.id = d.destination_id
             GROUP BY 1, 2, 3 ORDER BY 1, 2, 3",
        )
        .fetch_all(&self.pool)
        .await
        .context("counting deliveries")?;
        Ok(rows.into_iter().filter_map(|(i, d, s, n)| Status::from_i16(s).map(|s| (i, d, s, n))).collect())
    }
}

/// The earliest and latest of some messages' `received_at`, for statements that find messages by
/// `(id, received_at)` pairs. With the range written out, Postgres leaves out the partitions
/// outside it when it plans; without it, it priced looking each message up in all ~100
/// partitions above scanning them, and settling 50 messages read every `messages` partition
/// (84 ms instead of 1.8 ms on 375k rows, and growing with the table).
fn span(times: &[DateTime<Utc>]) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    Some((*times.iter().min()?, *times.iter().max()?))
}

/// Run a statement (or transaction) again, up to 5 times, when Postgres failed it in a way that
/// running it again fixes: a serialization failure (40001) or a deadlock (40P01). Every
/// statement that updates messages or deliveries goes through it.
///
/// Rows move between partitions: retention changes move finished messages to another tier, and
/// expired partitions' unfinished messages move to the held area while their destinations'
/// workers are updating them. A statement that saw a row before it moved can't re-check it (as
/// it would after an ordinary update) and fails with 40001; run again, it finds the row where it
/// is now (nothing reads or writes by tier). Moving locks rows in id order, as every statement
/// that locks many does; a deadlock with a statement that doesn't is broken by Postgres, and the
/// loser runs again here.
pub(crate) async fn retrying<T, E, F, Fut>(mut statement: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<T, E>>,
    E: Into<anyhow::Error>,
{
    let mut tries = 0;
    loop {
        match statement().await.map_err(Into::into) {
            Err(e) if tries < 5 && can_run_again(&e) => tries += 1,
            result => return result,
        }
    }
}

/// Postgres's serialization failure (40001) or deadlock (40P01): the transaction was rolled
/// back and can simply run again.
fn can_run_again(e: &anyhow::Error) -> bool {
    e.downcast_ref::<sqlx::Error>()
        .and_then(|e| e.as_database_error())
        .is_some_and(|e| matches!(e.code().as_deref(), Some("40001" | "40P01")))
}

/// `Store::settle`'s first statement: lock the messages `$1`/`$2` (received between `$3` and
/// `$4`) that are still pending, in id order. Public so a test can check its plan.
///
/// Pending is tested as `status + 0 = 0`, here and in `SETTLE`: written `status = 0`, it matches
/// the pending index's predicate (`messages_pending (interface, partition_key, id) WHERE status =
/// 0`), and with statistics taken while little was pending that index looks tiny, so the planner
/// read it whole (by `id`, not its leading column) once per message. A 50,000-message backlog's
/// settle took 1.4 s instead of 4 ms (0.8.10.4): a destination drained a backlog slower the
/// bigger it was. `+ 0` hides the predicate, which leaves the primary key.
/// `settling_doesnt_scan_the_pending_index` checks the plan.
#[doc(hidden)]
pub const SETTLE_LOCK: &str = "SELECT 1 FROM messages
     WHERE (id, received_at) IN (SELECT * FROM unnest($1::bigint[], $2::timestamptz[]))
       AND received_at BETWEEN $3 AND $4 AND status + 0 = 0
     ORDER BY id FOR UPDATE";

/// `Store::settle`'s second statement: give the messages locked by `SETTLE_LOCK` whose deliveries
/// are all done their overall status (pending tested as there, `status + 0 = 0`). Public so a
/// test can check its plan.
#[doc(hidden)]
pub const SETTLE: &str = "WITH done AS (
         SELECT message_id, received_at, count(*) AS n,
                CASE WHEN bool_or(status = 3) THEN 3 WHEN bool_or(status = 1) THEN 1 ELSE 2 END AS status
         FROM deliveries
         WHERE (message_id, received_at) IN (SELECT * FROM unnest($1::bigint[], $2::timestamptz[]))
           AND received_at BETWEEN $3 AND $4
         GROUP BY message_id, received_at
         HAVING NOT bool_or(status IN (0, 5))
     )
     UPDATE messages m
     SET status = done.status, updated_at = now(),
         -- why it was quarantined or filtered (per destination, when there are several)
         last_error = COALESCE((
             SELECT CASE WHEN done.n = 1 THEN max(d.last_error)
                         ELSE string_agg(t.name || ': ' || d.last_error, '; ' ORDER BY t.name) END
             FROM deliveries d JOIN destinations t ON t.id = d.destination_id
             WHERE d.message_id = done.message_id AND d.received_at = done.received_at
               AND d.status = done.status AND done.status <> 1
         ), m.last_error)
     FROM done
     WHERE m.id = done.message_id AND m.received_at = done.received_at AND m.status + 0 = 0
       AND m.received_at BETWEEN $3 AND $4";

/// `Store::reconcile`'s inserts: deliveries for messages in flight (a delivery pending, to any
/// destination interfaces `$1` ever had) that lack one for a destination `$2` (by position);
/// returns how many per interface. `m.status + 0 = 0`, not `m.status = 0`: checked on the message
/// found by its key, never through `messages_pending` (see `reconcile`). The destinations as an
/// array (`= ANY(ARRAY(…))`, as each statement of `reconcile`): an index condition on
/// `deliveries_queue`, where `IN (SELECT …)` was planned as a scan of all of `deliveries` (0.8 s
/// for 2 M rows cold, seconds for a day of 10 M). Public so a test can check its plan.
#[doc(hidden)]
pub const RECONCILE_ADD: &str = "WITH flight AS (
         SELECT DISTINCT d.message_id, d.received_at FROM deliveries d
         WHERE d.destination_id = ANY(ARRAY(SELECT id FROM destinations WHERE interface = ANY($1))) AND d.status = 0
     ), added AS (
         INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier)
         SELECT m.id, m.received_at, c.id, m.partition_key, m.tier
         FROM flight f
         JOIN messages m ON m.id = f.message_id AND m.received_at = f.received_at
         JOIN unnest($1::text[], $2::int[]) AS c(interface, id) ON m.interface = c.interface
         WHERE m.status + 0 = 0
           AND NOT EXISTS (SELECT 1 FROM deliveries d
                           WHERE d.message_id = m.id AND d.received_at = m.received_at AND d.destination_id = c.id)
         ON CONFLICT DO NOTHING
         RETURNING destination_id
     )
     SELECT t.interface, count(*) FROM added JOIN destinations t ON t.id = added.destination_id
     GROUP BY 1 ORDER BY 1";

/// `Store::pending`: destination `$1`'s oldest `$3` pending deliveries in lanes `$2`, with their
/// messages. Public so a test can check its plan.
#[doc(hidden)]
pub const QUEUE_READ: &str = "SELECT d.message_id AS id, d.received_at, m.payload, d.attempts, m.origin_id AS origin,
            d.partition_key AS lane, d.resends, m.ordering_key
     FROM (SELECT message_id, received_at, attempts, partition_key, resends FROM deliveries
           WHERE destination_id = $1 AND status = 0 AND partition_key = ANY($2)
           ORDER BY message_id LIMIT $3) d
     CROSS JOIN LATERAL (SELECT payload, origin_id, ordering_key FROM messages m
                         WHERE m.id = d.message_id AND m.received_at = d.received_at LIMIT 1) m
     ORDER BY d.message_id";

/// Insert one message (`$6` its status, `$8` its tier) and a pending delivery for each
/// destination in `$7` (none for a duplicate), in one statement; `$9` true: its commit doesn't
/// wait for the disk (`relaxed_when`).
const INSERT_ONE: &str = concat!(
    "
    WITH m AS (
        INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, tier)
        VALUES ($1, $2, $3, $4, $5, $6, $8) RETURNING id, received_at
    ), queued AS (
        INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier)
        SELECT m.id, m.received_at, d, $2, $8 FROM m, unnest($7::int[]) d
    )
    SELECT id, received_at FROM m WHERE ",
    relaxed_when!("$9")
);

/// `Store::insert_batch` inside a transaction the caller commits.
/// For each message of the batch, in its order: whether it was a duplicate, and where it was stored
/// (a duplicate is stored too, never queued).
pub(crate) async fn insert_batch_stored_in(
    tx: &mut sqlx::PgConnection,
    batch: &Batch<'_>,
) -> Result<Vec<(bool, MessageRef)>> {
    let mut duplicate = vec![false; batch.messages.len()];
    let mut first_seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, m) in batch.messages.iter().enumerate() {
        if let Some(key) = m.dedupe_key {
            if first_seen.contains_key(key) {
                duplicate[i] = true;
            } else {
                first_seen.insert(key, i);
            }
        }
    }
    if !first_seen.is_empty() {
        // Sorted: several batches can claim overlapping keys at once (routes from several
        // interfaces into one), and must take them in the same order.
        let mut keys: Vec<&str> = first_seen.keys().copied().collect();
        keys.sort_unstable();
        // Claims keys that are new or outside the window; the rest are duplicates.
        let claimed: Vec<String> = sqlx::query_scalar(
            "INSERT INTO dedupe_keys (interface, key) SELECT $1, unnest($2::text[])
             ON CONFLICT (interface, key) DO UPDATE SET seen_at = now()
                 WHERE dedupe_keys.seen_at < now() - make_interval(secs => $3)
             RETURNING key",
        )
        .bind(batch.interface)
        .bind(&keys)
        .bind(batch.dedupe_window.as_secs_f64())
        .fetch_all(&mut *tx)
        .await
        .context("checking for duplicates")?;
        let claimed: std::collections::HashSet<&str> = claimed.iter().map(String::as_str).collect();
        for (key, i) in &first_seen {
            duplicate[*i] = !claimed.contains(key);
        }
    }

    let mut stored = Vec::new();
    if !batch.messages.is_empty() {
        let m = &batch.messages;
        let statuses: Vec<i16> = duplicate
            .iter()
            .zip(m)
            .map(|(&d, m)| match (d, m.quarantined) {
                (true, _) => Status::Duplicate,
                (false, Some(_)) => Status::Quarantined,
                (false, None) => Status::Pending,
            } as i16)
            .collect();
        // ORDER BY ordinality: ids follow the order of the batch, which is the lanes' order (so
        // the ids sorted are the batch's messages in order). A quarantined message gets its
        // deliveries quarantined too, with the same reason.
        stored = sqlx::query_as::<_, (i64, DateTime<Utc>)>(
            "WITH m AS (
                 INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, origin_id, tier, last_error)
                 SELECT $1, p, o, c, b, s, r, $9, q
                 FROM unnest($2::int[], $3::text[], $4::text[], $5::bytea[], $6::smallint[], $8::bigint[], $10::text[])
                      WITH ORDINALITY AS t(p, o, c, b, s, r, q, n)
                 ORDER BY n
                 RETURNING id, received_at, partition_key, status, last_error
             ), queued AS (
                 INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier, status, last_error)
                 SELECT m.id, m.received_at, d, m.partition_key, $9, m.status, m.last_error
                 FROM m, unnest($7::int[]) d WHERE m.status IN (0, 3)
             )
             SELECT id, received_at FROM m ORDER BY id",
        )
        .bind(batch.interface)
        .bind(m.iter().map(|m| m.partition_key).collect::<Vec<_>>())
        .bind(m.iter().map(|m| m.ordering_key).collect::<Vec<_>>())
        .bind(m.iter().map(|m| m.control_id).collect::<Vec<_>>())
        .bind(m.iter().map(|m| m.payload.to_vec()).collect::<Vec<_>>())
        .bind(statuses)
        .bind(batch.destinations)
        .bind(m.iter().map(|m| m.origin).collect::<Vec<_>>())
        .bind(batch.tier)
        .bind(m.iter().map(|m| m.quarantined).collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await
        .context("inserting messages")?;
        anyhow::ensure!(stored.len() == m.len(), "{} messages stored of {}", stored.len(), m.len());
    }
    if let Some((key, value)) = batch.state {
        save_state(tx, batch.interface, key, value).await?;
    }
    Ok(duplicate
        .into_iter()
        .zip(stored)
        .map(|(duplicate, (id, received_at))| (duplicate, MessageRef { id, received_at }))
        .collect())
}

/// Record a destination's statuses for messages (not their overall status: see `Store::settle`).
/// Only deliveries still pending change (a final status is never overwritten, so a retried call
/// changes nothing twice); returns the ids of their messages. With an engine, the fence first
/// (`ductus_fence`, once per statement: a materialized CTE); a cluster member's, each row's lane's
/// too (`ductus_lane_fence`).
async fn update_deliveries(
    tx: &mut sqlx::PgConnection,
    destination: DestinationId,
    done: &[Done],
    (engine, clustered): (Option<&str>, bool),
) -> Result<Vec<i64>> {
    let ids: Vec<i64> = done.iter().map(|d| d.message.id).collect();
    let times: Vec<DateTime<Utc>> = done.iter().map(|d| d.message.received_at).collect();
    let statuses: Vec<i16> = done.iter().map(|d| d.status as i16).collect();
    let reasons: Vec<Option<&str>> = done.iter().map(|d| d.reason.as_deref()).collect();
    let outputs: Vec<Option<&[u8]>> = done.iter().map(|d| d.output.as_deref()).collect();
    let versions: Vec<Option<i32>> = done.iter().map(|d| d.code_version).collect();
    // Null unless sent to the fallback: the column stays empty on almost every row.
    let fallbacks: Vec<Option<bool>> = done.iter().map(|d| d.fallback.then_some(true)).collect();
    let Some((first, last)) = span(&times) else { return Ok(Vec::new()) };
    const UPDATE: &str = "WITH fence AS MATERIALIZED (SELECT ductus_fence($1, $10) AS ok)
         UPDATE deliveries d
         SET status = u.status, last_error = COALESCE(u.reason, d.last_error), output = u.output,
             code_version = u.code_version, fallback = u.fallback, updated_at = now()
         FROM unnest($2::bigint[], $3::timestamptz[], $4::smallint[], $5::text[], $6::bytea[], $9::int[], $11::bool[])
              AS u(id, received_at, status, reason, output, code_version, fallback), fence
         WHERE fence.ok AND d.message_id = u.id AND d.received_at = u.received_at AND d.destination_id = $1 AND d.status = 0
           AND d.received_at BETWEEN $7 AND $8";
    // The lane fence in RETURNING, not WHERE: a condition on `d` alone is pushed down to the scan
    // of `deliveries` and evaluated for every pending row of the destination (raising for other
    // members' lanes); RETURNING runs only for the rows updated, and its error undoes the update.
    let sql = if clustered && engine.is_some() {
        format!("{UPDATE} RETURNING CASE WHEN ductus_lane_fence($1, d.partition_key, $10) THEN d.message_id END")
    } else {
        format!("{UPDATE} RETURNING d.message_id")
    };
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(destination)
        .bind(&ids)
        .bind(&times)
        .bind(&statuses)
        .bind(&reasons)
        .bind(&outputs)
        .bind(first)
        .bind(last)
        .bind(&versions)
        .bind(engine)
        .bind(&fallbacks)
        .fetch_all(tx)
        .await
        .context("updating delivery statuses")
}

async fn save_state(tx: &mut sqlx::PgConnection, interface: &str, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO source_state (interface, key, value) VALUES ($1, $2, $3::jsonb)
         ON CONFLICT (interface, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(interface)
    .bind(key)
    .bind(value)
    .execute(tx)
    .await
    .context("saving source state")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `durability: relaxed` turns `synchronous_commit` off for its own statement's transaction
    /// and for nothing after it on the same connection (a leak would make every later strict ACK
    /// on that connection relaxed without a word); a strict statement never touches it; inside a
    /// transaction it lasts to the commit, as `BEGIN_RELAXED` does.
    #[tokio::test]
    async fn relaxed_turns_the_commit_off_for_its_own_transaction_only() {
        let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        let pool = PgPoolOptions::new().max_connections(1).connect(&tls::connect_url(&url)).await.unwrap();
        let during = |relaxed: bool| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, String>(concat!(
                    "SELECT current_setting('synchronous_commit') FROM (VALUES (1)) v WHERE ",
                    relaxed_when!("$1")
                ))
                .bind(relaxed)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let session =
            || async { sqlx::query_scalar::<_, String>("SHOW synchronous_commit").fetch_one(&pool).await.unwrap() };
        let before = session().await;
        assert_ne!(before, "off", "the test database's own setting must differ from relaxed's");

        assert_eq!(during(true).await, "off");
        assert_eq!(session().await, before, "the next statement on the connection has the session's setting");
        assert_eq!(during(false).await, before, "strict leaves it alone");

        let mut tx = pool.begin_with(BEGIN_RELAXED).await.unwrap();
        let inside: String = sqlx::query_scalar("SHOW synchronous_commit").fetch_one(&mut *tx).await.unwrap();
        assert_eq!(inside, "off");
        tx.commit().await.unwrap();
        assert_eq!(session().await, before);
    }
}
