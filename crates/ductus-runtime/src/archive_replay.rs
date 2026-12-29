//! Replay from the archive (1.3.7): archived messages, found by a search's filters, queued again
//! as new messages into their interface (or another one named), for its destinations (or the ones
//! named), through their code as deployed now. For a receiver that lost a month past the hot
//! window, a destination added that needs the history, a fix that should reach what came before
//! it. The official build's `POST /archive/replay` calls `replay`; the rows are
//! `ductus_store::archive_replay`'s.
//!
//! It counts first (`dry_run` stops there), then queues in batches of `BATCH`, each its own
//! transaction, in arrival order: a request cut off leaves whole batches, and the answer says how
//! many went. Skipped and counted, never queued: messages still in the hot store (resend those),
//! messages whose payload is past its window, messages a key function can't read, and with
//! `skip_replayed` the ones a replay queued before.

use crate::control::Engine;
use chrono::{DateTime, Utc};
use ductus_store::{Audit, DestinationId, MAX_REPLAY, ReplayCandidate, Search};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// Messages queued per transaction.
const BATCH: usize = 1_000;

/// What to replay, and where.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The archived messages' interface.
    pub interface: String,
    /// Received at or after (a time, `2026-03-01T00:00:00Z`).
    pub from: DateTime<Utc>,
    /// Received before.
    pub to: DateTime<Utc>,
    /// Only this ordering key (the MRN, for HL7 by default), exactly.
    #[serde(default)]
    pub key: Option<String>,
    /// Only this control id (MSH-10), exactly.
    #[serde(default)]
    pub control_id: Option<String>,
    /// Only this MSH-9 type (`ADT^A08`; `*` matches any run of characters: `ADT^*`).
    #[serde(default, rename = "type")]
    pub message_type: Option<String>,
    /// Only messages archived with this status (`sent`, `filtered`, `quarantined`).
    #[serde(default)]
    pub status: Option<String>,
    /// The interface the copies go to. Default: `interface`.
    #[serde(default)]
    pub to_interface: Option<String>,
    /// Its destinations the copies go to. Default: all of them.
    #[serde(default)]
    pub destinations: Option<Vec<String>>,
    /// Leave out messages a replay queued before (`archive_replays`). Default: false (they go
    /// again, and the dry run counts them).
    #[serde(default)]
    pub skip_replayed: bool,
    /// Count only: nothing is queued.
    #[serde(default)]
    pub dry_run: bool,
    /// Why. Required to queue (kept in the audit log); not for a dry run.
    #[serde(default)]
    pub reason: Option<String>,
}

/// What a replay found, and did.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Replayed {
    /// The interface the copies go to, and its destinations they go to.
    pub to_interface: String,
    pub destinations: Vec<String>,
    /// Archived messages the filters found.
    pub found: u64,
    /// Of those, the ones to queue (found less skipped).
    pub messages: u64,
    /// Found and not queued, by why.
    pub skipped: Skipped,
    /// Found and replayed before (queued again unless `skip_replayed`).
    pub replayed_before: u64,
    /// The ones to queue by month received (`2026-03`).
    pub months: BTreeMap<String, u64>,
    /// The first and last to queue, by when they were received.
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
    /// Queued (0 for a dry run), and the new messages' ids, first and last.
    pub queued: u64,
    pub first_id: Option<i64>,
    pub last_id: Option<i64>,
    /// The request's audit row (none for a dry run).
    pub audit_id: Option<i64>,
}

/// Found and not queued, by why.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Skipped {
    /// Still in the hot store: resend it instead (`ductus resend`, or the message's page).
    pub hot: u64,
    /// Its payload is past its archive window (only its index row is kept).
    pub no_payload: u64,
    /// Replayed before, and `skip_replayed` asked to leave them out.
    pub replayed: u64,
    /// A key function of the interface it goes to failed on it (the log has why, by message id).
    pub key_unreadable: u64,
}

/// Count `r`'s messages, then (unless `dry_run`) queue them. The inner `Err` is the caller's
/// mistake, in words (400): an interface this engine doesn't run, a destination it doesn't have,
/// a period too long, no reason.
pub async fn replay(engine: &Engine, r: &Request, audit: Audit<'_>) -> anyhow::Result<Result<Replayed, String>> {
    if r.to <= r.from {
        return Ok(Err(format!("`to` ({}) must be after `from` ({})", r.to, r.from)));
    }
    let to_interface = r.to_interface.clone().unwrap_or_else(|| r.interface.clone());
    let Some(target) = engine.interface(&to_interface) else {
        return Ok(Err(format!("this engine doesn't run `{to_interface}`: replay on the engine that does")));
    };
    let Some(intake) = target.intake.clone() else {
        return Ok(Err(format!("`{to_interface}` has no destinations (respond mode): nothing to replay to")));
    };
    let names: Vec<String> = match r.destinations.as_ref().filter(|d| !d.is_empty()) {
        Some(names) => names.clone(),
        None => target.destinations.iter().map(|d| d.name.clone()).collect(),
    };
    let mut destinations: Vec<DestinationId> = Vec::new();
    for name in &names {
        match engine.destination(&to_interface, name) {
            Ok((_, id)) => destinations.push(id),
            Err(e) => return Ok(Err(e)),
        }
    }
    let status = match r.status.as_deref() {
        None | Some("") => None,
        Some(s) => match ductus_store::Status::parse(s) {
            Some(status) => Some(status),
            None => return Ok(Err(format!("`status` is `sent`, `filtered` or `quarantined`, not `{s}`"))),
        },
    };
    let search = Search {
        interface: Some(r.interface.clone()),
        from: Some(r.from),
        to: Some(r.to),
        key: r.key.clone(),
        control_id: r.control_id.clone(),
        message_type: r.message_type.clone(),
        status,
        ..Default::default()
    };
    let found = engine.store.replay_candidates(&search, MAX_REPLAY + 1).await?;
    if found.len() as i64 > MAX_REPLAY {
        return Ok(Err(format!(
            "more than {MAX_REPLAY} archived messages match: replay a shorter period (split it with `from` and `to`)"
        )));
    }
    let mut out = Replayed { to_interface: to_interface.clone(), destinations: names.clone(), ..Default::default() };
    out.found = found.len() as u64;
    let mut go: Vec<ReplayCandidate> = Vec::new();
    for c in found {
        out.replayed_before += u64::from(c.replayed > 0);
        if c.hot {
            out.skipped.hot += 1;
        } else if !c.payload_kept() {
            out.skipped.no_payload += 1;
        } else if r.skip_replayed && c.replayed > 0 {
            out.skipped.replayed += 1;
        } else {
            *out.months.entry(c.received_at.format("%Y-%m").to_string()).or_default() += 1;
            go.push(c);
        }
    }
    out.messages = go.len() as u64;
    out.first = go.first().map(|c| c.received_at);
    out.last = go.last().map(|c| c.received_at);
    if r.dry_run || go.is_empty() {
        return Ok(Ok(out));
    }
    let Some(reason) = r.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) else {
        return Ok(Err("say why (`reason`): a replay is kept in the audit log".into()));
    };
    let detail = serde_json::json!({
        "source": r.interface, "from": r.from, "to": r.to, "key": r.key, "control_id": r.control_id,
        "type": r.message_type, "status": r.status, "destinations": names, "skip_replayed": r.skip_replayed,
        "messages": out.messages, "reason": reason,
        "skipped": { "hot": out.skipped.hot, "no_payload": out.skipped.no_payload, "replayed": out.skipped.replayed },
    });
    let audit_id = engine.store.record(&audit.interface(&to_interface).detail(detail)).await?;
    out.audit_id = Some(audit_id);
    let mut segments = ductus_store::Segments::default();
    for batch in go.chunks(BATCH) {
        let payloads = engine.store.replay_payloads(batch, &mut segments).await?;
        // A segment purged since the count: its messages are past their payload window now.
        let (kept, payloads): (Vec<ReplayCandidate>, Vec<Vec<u8>>) =
            batch.iter().cloned().zip(payloads).filter_map(|(c, p)| p.map(|p| (c, p))).unzip();
        out.skipped.no_payload += (batch.len() - kept.len()) as u64;
        let (queued, unreadable) = intake.queue_replays(&kept, &payloads, &destinations, Some(audit_id)).await?;
        for (id, why) in &unreadable {
            tracing::warn!(interface = %r.interface, id, to = %to_interface, %why, "replay from the archive: a key couldn't be read; not queued");
        }
        out.skipped.key_unreadable += unreadable.len() as u64;
        out.queued += queued.len() as u64;
        out.first_id = out.first_id.or(queued.first().map(|m| m.id));
        out.last_id = queued.last().map(|m| m.id).or(out.last_id);
    }
    tracing::warn!(
        interface = %r.interface, to = %to_interface, queued = out.queued, audit_id, reason,
        "archived messages replayed"
    );
    Ok(Ok(out))
}
