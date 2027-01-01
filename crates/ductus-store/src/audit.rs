//! The audit log: who did what, to what, from where, and how it ended (`audit_log`, migration
//! 0019). Rows about changes are written in the transaction of the change itself (`insert`), so
//! there is no change without its row; for actions that have no transaction (pausing a
//! destination, a drain) the row is written first, and the action refused if it can't be. The log
//! is kept `audit.keep` (six years unless the project says otherwise) and trimmed in batches.

use crate::Store;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use std::net::IpAddr;
use std::time::Duration;

/// Every action the audit log records, with what it means, for the reference page (`ductus
/// reference`). A new action goes here, in `docs/schema.md` (`audit_log.action`) and in the web
/// UI's `ACTIONS` map (`ui/src/components/audit-table.tsx`); a test holds the three together.
pub const ACTIONS: &[(&str, &str)] = &[
    ("session.sign_in", "Someone signed in to the web UI, with a password or a token."),
    (
        "session.failed",
        "A sign-in was refused: a wrong password, a locked or disabled account, or a name nobody has (recorded as `anonymous`: what was typed isn't kept, it may be a password).",
    ),
    (
        "session.sign_out",
        "Someone signed out, ended one of their other sessions, or all of them (`sessions`: how many, when not the one signing out).",
    ),
    ("password.change", "Someone changed their own password."),
    ("password.reset", "An admin set another person's password (they must change it at their next sign-in)."),
    (
        "second_factor.enrol",
        "Someone set up a second factor for their account (an authenticator app's codes, and ten recovery codes).",
    ),
    (
        "second_factor.remove",
        "Someone removed their own second factor (allowed while `auth.second_factor` is `optional`).",
    ),
    ("second_factor.recovery_codes", "Someone made new recovery codes: the ones they had stop working."),
    (
        "license.install",
        "Someone installed a license file (`ductus license install`, the console's License page): its id is the subject, what it grants the detail.",
    ),
    (
        "user.reset_second_factor",
        "An admin (on the Users page, or `ductus user reset-second-factor` on the server) removed someone's second factor: their next sign-in asks for the password only.",
    ),
    (
        "user.create",
        "An account was made: by an admin, at the command line, at a directory person's first sign-in, or by the engine for a directory person who owns something (`\"reason\": \"owner\"`).",
    ),
    ("user.update", "An admin changed an account's role, permissions, name or email."),
    (
        "user.disable",
        "An admin disabled or enabled an account (a disabled account's sessions and tokens stop at once).",
    ),
    ("user.unlock", "An admin unlocked an account locked by wrong passwords."),
    (
        "user.sign_out",
        "An admin signed a person out everywhere: all their sessions ended (`sessions`: how many; their tokens are untouched).",
    ),
    (
        "user.directory_change",
        "The directory changed an account: its role, permissions, name or email, a rename, a sign-in name moved aside for someone new, or let it back in.",
    ),
    (
        "user.directory_refused",
        "The directory said no to an account (removed from the groups, disabled or deleted): its sessions and tokens stopped.",
    ),
    ("token.create", "An API token was made (by an admin, at the command line, or by a person for themselves)."),
    ("token.revoke", "An API token was revoked."),
    (
        "message.payload.read",
        "Someone read a message's payload (what it contains), written before it was shown; one row per person and message per `audit.payload_read_window`.",
    ),
    (
        "message.search",
        "Someone searched messages by key or control id (1.3.4), across the hot store and the archive, written before the results were shown: the terms in `detail` (`key`, `control_id`, `interface`, `status`, `from`, `to`).",
    ),
    ("message.resend", "Someone resent a message's quarantined deliveries."),
    (
        "message.try",
        "Someone tried a message through an interface's code from the console or the API (`POST /interfaces/{name}/try`), sending nothing: `detail.source` `pasted` or `stored` (then `message_id` is the stored message, whose payload was read), `detail.destination` when only one destination's code ran.",
    ),
    ("message.replay", "Someone sent a message again to a destination that had already had it (sent or filtered)."),
    ("message.edit", "Someone corrected a message and sent the corrected copy in its place."),
    (
        "archive.replay",
        "Someone queued archived messages again as new messages (the official build, 1.3.7): what was asked, where they went and how many.",
    ),
    ("message.dismiss", "Someone closed a quarantined delivery without sending it, with a reason."),
    (
        "destination.pause",
        "Someone paused a destination (with a reason, or added one later), or the engine did for its `hold_after`.",
    ),
    ("destination.resume", "Someone resumed a paused destination."),
    (
        "destination.pause_key",
        "Someone paused one ordering key for a destination: its messages held (or quarantined), the rest sent (`detail.key`, `detail.reason`, `detail.until`, `detail.quarantine`).",
    ),
    (
        "destination.resume_key",
        "Someone resumed a paused key, or the engine did at its `until` (`detail.key`): what it held is sent first, in order.",
    ),
    (
        "destination.resend",
        "Someone sent a period's messages again to one destination (`ductus resend`): `detail.which` (`quarantined`, `missing` or `all`), `detail.since`, `detail.until`, `detail.key` (one ordering key, or none), `detail.messages` (chosen), `detail.done` (sent again, by what each delivery was: `none` had no delivery), `detail.stopped` (why it stopped early, if it did).",
    ),
    (
        "interface.link_pause",
        "Someone paused a `source: link` interface's links: its sending engines hold their messages (with a reason and an end, or added later).",
    ),
    ("interface.link_resume", "Someone resumed a `source: link` interface's links: its sending engines send again."),
    (
        "interface.console",
        "Someone gave an interface a `console` level of its own for a while (`ductus console`): at `debug`, its code's lines and errors go to the engine's log in full, patient data included.",
    ),
    ("interface.console_end", "Someone ended an interface's own `console` level before its time."),
    ("engine.drain", "Someone started a drain: the engine stopped taking messages to deliver what it has."),
    ("engine.resume", "Someone ended a drain: the engine takes messages again."),
    (
        "lookups.clear",
        "Someone emptied the shared lookup cache: every answer is asked for again (`answers`: how many it held).",
    ),
    (
        "retention.change",
        "The engine started applying a new retention to an interface's stored messages, or new windows to its archive (`detail.archive`: `from`, `to`, and `waiting` when they wait for a confirmation). Also (1.3.9) a setting that decides what is kept changed: `detail.archiving` (the archive turned on or off), `detail.cold` (`archive.cold`: the store, `after` and `lock`; null: none) or `detail.quarantined` (`keep` or `purge`), each with `from` and `to`.",
    ),
    (
        "retention.purge",
        "The engine deleted messages past what they're kept for (1.3.9). A partition or an archive month dropped whole (`subject`: its table) names every interface with messages in it (`detail.interfaces`, which filtering by interface finds), its period (`detail.from`, `detail.to`), the interfaces of them that archive (`detail.archived`) and how many messages (`detail.messages_estimate`, Postgres's own estimate; a month's `detail.index_rows` is exact). An interface's archive purge or shortened retention says what was deleted from it, with the oldest and newest message. `detail.why`: which rule.",
    ),
    (
        "archive.move",
        "The engine moved archived segments to the cold tier (`subject`: the store; the official build, 1.3.9): `detail.segments`, `detail.bytes`, how many are locked and until when (`detail.locked`, `detail.locked_until`). At most one row a day per interface and store, for everything since `detail.since`.",
    ),
    (
        "archive.lock",
        "The engine locked segments that had moved before their interface asked for a lock (`archive.cold.lock`; `subject`: the store): `detail.segments`, and the last date, `detail.locked_until`.",
    ),
    (
        "archive.object_delete",
        "The engine deleted purged segments' objects from their cold store (`subject`): `detail.objects`. What the purge deleted is in its own `retention.purge` row.",
    ),
    (
        "retention.confirm",
        "Someone confirmed a shorter retention or shorter archive windows, which delete messages past the new window.",
    ),
    (
        "database.maintenance",
        "The engine maintained its own tables (`database: { maintenance: auto }`): a vacuum, an analyze, a compaction or a reindex, with the table, how long it took and its size before and after, or why it failed.",
    ),
    ("doctor.run", "Someone ran the connection checks from the web UI or the API."),
    ("audit.export", "Someone exported the audit log."),
    (
        "engine.export",
        "Someone exported the engine's database without its messages (`ductus export`), for a new database: the file's name, whether it's sealed, and how many messages it left unsent.",
    ),
    (
        "engine.import",
        "A `ductus export` file was imported into this database (`ductus import`), with where it came from: written first in the new database.",
    ),
    ("alert.ack", "Someone acknowledged an alert: they're on it, and reminders stop."),
    ("alert.silence", "Someone silenced an alert (or a destination before planned work), with a reason and an end."),
    ("alert.unsilence", "Someone ended an alert's silence early."),
    ("alert.test", "Someone sent a test notification to a channel."),
    (
        "engine.start",
        "The engine started, with its version and how the previous run on this host ended (a start without a stop before it is a crash).",
    ),
    ("engine.stop", "The engine stopped cleanly (or handed over to a new engine)."),
    (
        "engine.handover",
        "A new engine took over from the running one (`ductus handover`, an upgrade, a deploy or reload that needed it), with both versions and how long sending paused.",
    ),
    (
        "engine.reload",
        "The engine applied its project folder as it is now (`ductus reload`, `systemctl reload`): in place, nothing to apply, or refused, with who asked, the interfaces it changed and the deployment it recorded.",
    ),
    (
        "engine.refused",
        "A start was refused: another live engine runs some of its interfaces, or (a cluster's member, 1.2.3) its `ordering` differs from the running members' (before 0.7.4.4.4 also: its lanes would strand waiting messages, or a handover would lower lanes).",
    ),
    ("interface.stopped", "An interface's code was stopped (it ran away or ran out of memory): its messages wait."),
    (
        "interface.partitions_raised",
        "Before 0.7.4.4.4: an interface started with more lanes while messages waited, so a key's new messages could pass its older ones until those were sent.",
    ),
    (
        "interface.lanes_changed",
        "An interface's `ordering` changed (its lane count or key): new messages go to new lanes, the waiting ones (`detail.waiting`) are sent first and a key's new messages wait behind them. `detail.adopted`: an older version ran it since.",
    ),
    (
        "interface.lanes_settled",
        "Nothing waits in an interface's old lanes any more: they were deleted, and how long that took since the engine started (`detail.seconds`).",
    ),
    (
        "release.store",
        "Someone stored a release on this database (`POST /releases`), with its project, commit and why it was made.",
    ),
    (
        "release.check",
        "Someone checked a stored release against this engine's environment (`POST /releases/{id}/check`): its code was validated and tested with that environment's settings and secrets.",
    ),
    (
        "release.deploy",
        "Someone deployed a release to this engine (`POST /deployments`, `ductus deploy`), or tried: `detail.ok`, `detail.outcome` (why it was refused, or the handover's result), the reason, the check it ran or reused.",
    ),
    (
        "release.force",
        "Someone deployed a release over someone else's work the \"replaces\" check named (`force`): `detail.replaces` names each interface and whose work it undid, `detail.reason` why.",
    ),
    (
        "release.rollback",
        "Someone rolled this engine back to a release it ran before (`ductus deploy --rollback`), or tried: `detail.ok`, `detail.outcome`, `detail.reason`, `detail.from` (the release it left), `detail.undoes` (each interface whose newer work it undid, and whose).",
    ),
    (
        "release.schedule",
        "Someone scheduled a deploy for a time (`ductus deploy --at`, `POST /deployments` with `at`): `detail.at`, `detail.release`, `detail.rollback`, `detail.interfaces`, `detail.reason`, `detail.check` (the gate run then). At the time, the deploy itself is recorded as `release.deploy` (or `release.rollback`) by them, via `schedule`.",
    ),
    (
        "release.unschedule",
        "Someone cancelled a scheduled deploy that still waited (`ductus deploy --cancel`, `DELETE /deployments/scheduled/{id}`): `detail.scheduled` is its id.",
    ),
    (
        "release.schedule_missed",
        "The engine found a scheduled deploy more than 15 minutes past its time (no engine ran in the environment then) and didn't deploy it: `detail.at`, `detail.by` (who scheduled it), `detail.outcome`.",
    ),
    (
        "release.download",
        "Someone downloaded a stored release's file (`GET /releases/{id}/file`, `ductus deploy --from`): its code and every environment's encrypted secrets.",
    ),
    (
        "release.pull",
        "Someone brought a release here from the engine this one pulls from (`DUCTUS_PROMOTE_FROM`, the Releases page's Bring here): stored new, with `detail.from` (that engine) and `detail.environment` (its environment), besides what `release.store` says.",
    ),
];

/// Who did it, and how they came.
#[derive(Debug, Clone, Copy)]
pub struct By<'a> {
    /// `user`, `token`, `system` or `anonymous`.
    pub kind: &'static str,
    /// `users.id` or `api_tokens.id`, by `kind`.
    pub id: Option<i32>,
    /// The person: the user, or the owner of a user's token.
    pub user_id: Option<i32>,
    /// A snapshot: names can be reused, and accounts removed.
    pub name: &'a str,
    /// `session` (the web UI), `token`, `cli` or `engine`.
    pub via: &'static str,
    pub ip: Option<IpAddr>,
}

impl<'a> By<'a> {
    pub fn user(id: i32, name: &'a str, via: &'static str, ip: Option<IpAddr>) -> Self {
        Self { kind: "user", id: Some(id), user_id: Some(id), name, via, ip }
    }

    pub fn token(id: i32, owner: Option<i32>, name: &'a str, via: &'static str, ip: Option<IpAddr>) -> Self {
        Self { kind: "token", id: Some(id), user_id: owner, name, via, ip }
    }

    /// Someone at the server's command line (`name` is their operating-system user).
    pub fn cli(name: &'a str) -> Self {
        Self { kind: "system", id: None, user_id: None, name, via: "cli", ip: None }
    }

    /// The engine itself.
    pub fn engine() -> By<'static> {
        By { kind: "system", id: None, user_id: None, name: "engine", via: "engine", ip: None }
    }

    /// Someone who tried a name nobody has (what they typed isn't kept: it may be a password).
    pub fn anonymous(ip: Option<IpAddr>) -> By<'static> {
        By { kind: "anonymous", id: None, user_id: None, name: "(unknown username)", via: "session", ip }
    }

    /// The API token used, when it was one.
    pub fn token_id(&self) -> Option<i32> {
        if self.kind == "token" { self.id } else { None }
    }
}

/// One thing that happened.
#[derive(Debug, Clone)]
pub struct Audit<'a> {
    pub by: By<'a>,
    /// `message.payload.read`, `user.create`, ... (see `docs/nuances/people.md`).
    pub action: &'a str,
    pub subject: Option<&'a str>,
    pub interface: Option<&'a str>,
    pub message_id: Option<i64>,
    /// `ok`, `denied` or `failed`.
    pub outcome: &'static str,
    pub detail: Option<serde_json::Value>,
}

impl<'a> Audit<'a> {
    pub fn new(by: By<'a>, action: &'a str) -> Self {
        Self { by, action, subject: None, interface: None, message_id: None, outcome: "ok", detail: None }
    }

    pub fn subject(mut self, subject: &'a str) -> Self {
        self.subject = Some(subject);
        self
    }

    pub fn interface(mut self, interface: &'a str) -> Self {
        self.interface = Some(interface);
        self
    }

    pub fn message(mut self, id: i64) -> Self {
        self.message_id = Some(id);
        self
    }

    pub fn failed(mut self) -> Self {
        self.outcome = "failed";
        self
    }

    pub fn detail(mut self, detail: serde_json::Value) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// One row of the log.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AuditRow {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub actor_kind: String,
    pub actor_id: Option<i32>,
    pub user_id: Option<i32>,
    pub actor_name: String,
    pub via: Option<String>,
    pub ip: Option<String>,
    pub action: String,
    pub subject: Option<String>,
    pub interface: Option<String>,
    pub message_id: Option<i64>,
    pub outcome: String,
    /// JSON text.
    pub detail: Option<String>,
}

/// Which rows to read.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter<'a> {
    /// A user's or token's name (a user's tokens, listed as `name/token`, count as theirs).
    pub actor: Option<&'a str>,
    /// The person: their own and their tokens' rows.
    pub user_id: Option<i32>,
    /// Actions (`message.dismiss`) and groups of them (`message`), by commas.
    pub action: Option<&'a str>,
    /// What concerns it, partitions dropped with its messages in them too (`retention.purge`'s
    /// `detail.interfaces`).
    pub interface: Option<&'a str>,
    pub message_id: Option<i64>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Older than this id (newest first).
    pub before: Option<i64>,
    /// Newer than this id (oldest first: what an export follows).
    pub after: Option<i64>,
    pub limit: i64,
}

pub(crate) const COLUMNS: &str =
    "id, at, actor_kind, actor_id, user_id, actor_name, via, host(ip) AS ip, action, subject,
    interface, message_id, outcome, detail::text AS detail";

/// Write a row inside the caller's transaction.
pub(crate) async fn insert(conn: &mut PgConnection, a: &Audit<'_>) -> Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO audit_log (actor_kind, actor_id, user_id, actor_name, via, ip, action, subject, interface,
                                message_id, outcome, detail)
         VALUES ($1, $2, $3, $4, $5, $6::text::inet, $7, $8, $9, $10, $11, $12::text::jsonb) RETURNING id",
    )
    .bind(a.by.kind)
    .bind(a.by.id)
    .bind(a.by.user_id)
    .bind(a.by.name)
    .bind(a.by.via)
    .bind(a.by.ip.map(|ip| ip.to_string()))
    .bind(a.action)
    .bind(a.subject)
    .bind(a.interface)
    .bind(a.message_id)
    .bind(a.outcome)
    .bind(a.detail.as_ref().map(|d| d.to_string()))
    .fetch_one(conn)
    .await
    .with_context(|| format!("writing the audit log ({})", a.action))
}

/// What a previous run of the engine on a host left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviousRun {
    /// No earlier start on record.
    First,
    /// The last start has a stop with its instance.
    Stopped(DateTime<Utc>),
    /// The last start has no stop: the engine was killed, crashed, or its host lost power.
    Unclean(DateTime<Utc>),
}

impl Store {
    /// Write a row of its own.
    pub async fn record(&self, a: &Audit<'_>) -> Result<i64> {
        let mut conn = self.pool.acquire().await.context("writing the audit log")?;
        insert(&mut conn, a).await
    }

    /// Log a payload read, unless the same actor read the same message within `window`: a screen
    /// that reloads itself would otherwise write a row every time. Returns whether a row was
    /// written; either way a row covering this read exists when it returns.
    pub async fn record_payload_read(&self, a: &Audit<'_>, window: Duration) -> Result<bool> {
        if window.is_zero() {
            self.record(a).await?;
            return Ok(true);
        }
        let written: Option<i64> = sqlx::query_scalar(
            "INSERT INTO audit_log (actor_kind, actor_id, user_id, actor_name, via, ip, action, subject, interface,
                                    message_id, outcome, detail)
             SELECT $1, $2, $3, $4, $5, $6::text::inet, $7, $8, $9, $10, $11, $12::text::jsonb
             WHERE NOT EXISTS (
                 SELECT 1 FROM audit_log
                 WHERE message_id = $10 AND action = $7 AND actor_kind = $1 AND actor_id IS NOT DISTINCT FROM $2
                   AND at > now() - make_interval(secs => $13))
             RETURNING id",
        )
        .bind(a.by.kind)
        .bind(a.by.id)
        .bind(a.by.user_id)
        .bind(a.by.name)
        .bind(a.by.via)
        .bind(a.by.ip.map(|ip| ip.to_string()))
        .bind(a.action)
        .bind(a.subject)
        .bind(a.interface)
        .bind(a.message_id)
        .bind(a.outcome)
        .bind(a.detail.as_ref().map(|d| d.to_string()))
        .bind(window.as_secs_f64())
        .fetch_optional(&self.pool)
        .await
        .context("writing the audit log (payload read)")?;
        Ok(written.is_some())
    }

    /// A page of the log: newest first (`before`), or oldest first from `after`.
    pub async fn audit_log(&self, f: &AuditFilter<'_>) -> Result<Vec<AuditRow>> {
        let order = if f.after.is_some() { "ASC" } else { "DESC" };
        let actions: Option<Vec<&str>> =
            f.action.map(|a| a.split(',').map(str::trim).filter(|a| !a.is_empty()).collect());
        let sql = format!(
            "SELECT {COLUMNS} FROM audit_log
             WHERE ($1::text IS NULL OR lower(actor_name) = lower($1)
                    OR left(lower(actor_name), length($1) + 1) = lower($1) || '/')
               AND ($2::int IS NULL OR user_id = $2)
               AND ($3::text[] IS NULL OR EXISTS (SELECT 1 FROM unnest($3) a
                                                  WHERE action = a OR left(action, length(a) + 1) = a || '.'))
               AND ($4::text IS NULL OR interface = $4 OR (action = 'retention.purge' AND detail->'interfaces' ? $4))
               AND ($5::bigint IS NULL OR message_id = $5)
               AND ($6::timestamptz IS NULL OR at >= $6) AND ($7::timestamptz IS NULL OR at < $7)
               AND ($8::bigint IS NULL OR id < $8) AND ($9::bigint IS NULL OR id > $9)
             ORDER BY id {order} LIMIT $10"
        );
        sqlx::query_as::<_, AuditRow>(sqlx::AssertSqlSafe(sql))
            .bind(f.actor)
            .bind(f.user_id)
            .bind(actions.filter(|a| !a.is_empty()))
            .bind(f.interface)
            .bind(f.message_id)
            .bind(f.from)
            .bind(f.to)
            .bind(f.before)
            .bind(f.after)
            .bind(f.limit)
            .fetch_all(&self.pool)
            .await
            .context("reading the audit log")
    }

    /// Delete what is older than `keep`: `message_actions`, `archive_replays` (1.3.7: where a
    /// replay's copies came from) and `audit_log` rows, in batches, at most `max_batches` of each
    /// per call (an hourly job: the next call continues). Returns (actions and replays, audit rows)
    /// deleted.
    pub async fn trim_audit(&self, keep: Duration, batch: i64, max_batches: u32) -> Result<(u64, u64)> {
        let mut deleted = [0u64; 2];
        for (n, table) in [(0, "message_actions"), (0, "archive_replays"), (1, "audit_log")] {
            let sql = format!(
                "DELETE FROM {table} WHERE id IN (
                     SELECT id FROM {table} WHERE at < now() - make_interval(secs => $1) ORDER BY id LIMIT $2)"
            );
            for _ in 0..max_batches {
                let done = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
                    .bind(keep.as_secs_f64())
                    .bind(batch)
                    .execute(&self.pool)
                    .await
                    .with_context(|| format!("trimming {table}"))?
                    .rows_affected();
                deleted[n] += done;
                if (done as i64) < batch {
                    break;
                }
            }
        }
        Ok((deleted[0], deleted[1]))
    }

    /// Clear `previous_output` (a copy of a payload) from actions older than their interface's
    /// message retention: `windows` has each interface's retention in days, `other_days` is for
    /// interfaces not in it (removed ones: the longest window). The rows stay. Returns how many
    /// were cleared.
    pub async fn clear_action_outputs(
        &self,
        windows: &[(String, i32)],
        other_days: i32,
        batch: i64,
        max_batches: u32,
    ) -> Result<u64> {
        let (interfaces, days): (Vec<&str>, Vec<i32>) = windows.iter().map(|(i, d)| (i.as_str(), *d)).unzip();
        let mut cleared = 0;
        for _ in 0..max_batches {
            let done = sqlx::query(
                "UPDATE message_actions SET previous_output = NULL
                 WHERE id IN (
                     SELECT a.id FROM message_actions a
                     WHERE a.previous_output IS NOT NULL
                       AND a.at < now() - make_interval(days => COALESCE(
                             (SELECT w.days FROM unnest($1::text[], $2::int[]) AS w(interface, days)
                              WHERE w.interface = a.interface), $3))
                     ORDER BY a.id LIMIT $4)",
            )
            .bind(&interfaces)
            .bind(&days)
            .bind(other_days)
            .bind(batch)
            .execute(&self.pool)
            .await
            .context("clearing copies of payloads from message actions")?
            .rows_affected();
            cleared += done;
            if (done as i64) < batch {
                break;
            }
        }
        Ok(cleared)
    }

    /// How the engine that ran last on `host` ended (its `engine.start` with no `engine.stop` of
    /// the same instance is a crash, a kill or a power cut).
    pub async fn previous_run(&self, host: &str) -> Result<PreviousRun> {
        let last: Option<(DateTime<Utc>, Option<String>)> = sqlx::query_as(
            "SELECT at, detail->>'instance' FROM audit_log
             WHERE action = 'engine.start' AND detail->>'host' = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(host)
        .fetch_optional(&self.pool)
        .await
        .context("reading the previous start")?;
        let Some((at, instance)) = last else { return Ok(PreviousRun::First) };
        let stopped: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM audit_log WHERE action = 'engine.stop' AND detail->>'instance' = $1
                              AND at >= $2)",
        )
        .bind(instance)
        .bind(at)
        .fetch_one(&self.pool)
        .await
        .context("reading the previous stop")?;
        Ok(if stopped { PreviousRun::Stopped(at) } else { PreviousRun::Unclean(at) })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// The actions are listed in three places people read: this table (the reference page), the
    /// database's description (`docs/schema.md`) and the web UI's labels. They must agree.
    #[test]
    fn every_action_is_in_the_reference_the_schema_and_the_ui() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ours: BTreeSet<&str> = super::ACTIONS.iter().map(|(a, _)| *a).collect();
        assert_eq!(ours.len(), super::ACTIONS.len(), "an action is listed twice");

        let ui = std::fs::read_to_string(root.join("ui/src/components/audit-table.tsx")).unwrap();
        let map = ui.split("export const ACTIONS").nth(1).unwrap().split("};").next().unwrap();
        let labelled: BTreeSet<&str> =
            map.lines().filter_map(|l| l.trim().strip_prefix('"')?.split('"').next()).collect();
        assert_eq!(ours, labelled, "ACTIONS here and in ui/src/components/audit-table.tsx differ");

        let schema = std::fs::read_to_string(root.join("docs/schema.md")).unwrap();
        let section = schema.split("## `audit_log`").nth(1).unwrap();
        let row = section.lines().find(|l| l.starts_with("| `action` |")).unwrap();
        let missing: Vec<&&str> = ours.iter().filter(|a| !row.contains(&format!("`{a}`"))).collect();
        assert!(missing.is_empty(), "docs/schema.md (audit_log.action) doesn't list {missing:?}");
    }
}
