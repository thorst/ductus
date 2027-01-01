//! The message browser: an interface's messages page by page, and one message with its
//! payload and what each destination did with it.

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use axum::Json;
use axum::extract::{Path, Query};
use chrono::{DateTime, Utc};
use ductus_store::{Browse, MessageRef, MessageRow, Status};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(list)).routes(routes!(message))
}

const MAX_PAGE: i64 = 500;

#[derive(Serialize, ToSchema)]
pub struct MessageSummary {
    id: i64,
    received_at: DateTime<Utc>,
    interface: String,
    /// `pending`, `sent`, `filtered`, `quarantined` or `duplicate`: the overall status (pending
    /// until every destination is done).
    status: &'static str,
    /// Absent for callers without the `payloads` permission (keys are usually patient
    /// identifiers): the answer's `keys_hidden` (`payload_hidden` for one message) is then true.
    ordering_key: Option<String>,
    /// MSH-10 for HL7.
    control_id: Option<String>,
    /// Payload size in bytes.
    size: i32,
    /// Why it was quarantined or filtered (per destination when there are several). `hidden (needs the payloads
    /// permission)` for callers without it: the text can quote the message.
    last_error: Option<String>,
    updated_at: DateTime<Utc>,
    /// Routed from another interface: the id of the message there (`GET /messages/{origin}`).
    origin: Option<i64>,
}

impl From<MessageRow> for MessageSummary {
    fn from(r: MessageRow) -> Self {
        Self {
            id: r.id,
            received_at: r.received_at,
            interface: r.interface,
            status: r.status.label(),
            ordering_key: r.ordering_key,
            control_id: r.control_id,
            size: r.size,
            last_error: r.last_error,
            updated_at: r.updated_at,
            origin: r.origin_id,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct MessagePage {
    /// Newest first.
    messages: Vec<MessageSummary>,
    /// Pass as `before` for the next (older) page; absent on the last page.
    next_before: Option<i64>,
    /// The caller may not read payloads, so `ordering_key` is left out of every message.
    keys_hidden: bool,
}

impl MessageSummary {
    fn for_caller(row: MessageRow, caller: &Caller) -> Self {
        let mut summary = Self::from(row);
        summary.ordering_key = caller.key(summary.ordering_key);
        summary.last_error = caller.error(summary.last_error);
        summary
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// Only messages with this overall status.
    status: Option<String>,
    /// Only messages older than this id (the previous page's `next_before`).
    before: Option<i64>,
    /// Page size, at most 500 (default 50).
    limit: Option<i64>,
}

/// An interface's messages, newest first, a page at a time.
#[utoipa::path(
    get, path = "/interfaces/{name}/messages", operation_id = "list_messages", tag = "messages",
    params(("name" = String, Path, description = "Interface name"), ListQuery),
    responses((status = 200, body = MessagePage), (status = 400, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn list(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<MessagePage> {
    if engine.interface(&name).is_none() {
        return Err(ApiError::not_found(format!("no interface named `{name}`")));
    }
    let status = match q.status.as_deref() {
        None | Some("") => None,
        Some(s) => Some(Status::parse(s).ok_or_else(|| {
            let known: Vec<_> = Status::ALL.iter().map(|s| s.label()).collect();
            ApiError::bad_request(format!("unknown status `{s}` (one of {})", known.join(", ")))
        })?),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, MAX_PAGE);
    let rows = engine.store.browse(&Browse { interface: &name, status, before: q.before, limit }).await?;
    let next_before = (rows.len() as i64 == limit).then(|| rows.last().map(|r| r.id)).flatten();
    let messages = rows.into_iter().map(|r| MessageSummary::for_caller(r, &caller)).collect();
    Ok(Json(MessagePage { messages, next_before, keys_hidden: caller.keys_hidden() }))
}

#[derive(Serialize, ToSchema)]
pub struct DeliveryInfo {
    destination: String,
    /// `pending`, `sent`, `filtered` or `quarantined`.
    status: &'static str,
    attempts: i32,
    /// The last failure, or why it was filtered or quarantined. `hidden (needs the payloads
    /// permission)` for callers without it: the text can quote the message.
    last_error: Option<String>,
    /// What was sent, for destinations with `save_output: true`.
    output: Option<String>,
    /// Sent to the destination's `fallback:` receiver while its own was down (1.2.8): the
    /// destination's receiver never got it.
    fallback: bool,
    /// The code that decided it (0.7.3.2). None while pending, when a person decided it (dismissed,
    /// replaced by an edited copy), when the engine did without code (a destination removed), or
    /// when an engine before 0.7.3.2 did.
    decided_by: Option<DecidedBy>,
}

/// The code version that decided a delivery, and the deployment that brought it.
#[derive(Serialize, ToSchema)]
pub struct DecidedBy {
    /// Its first 12 hex characters, as everywhere else.
    version: String,
    /// All 64.
    hash: String,
    /// The last deployment that brought this version to the interface before the delivery was
    /// decided; None when none is recorded (its deployment rows were deleted by hand, say).
    deployed: Option<Deployed>,
}

/// When a version was deployed, by whom and why.
#[derive(Serialize, ToSchema)]
pub struct Deployed {
    at: DateTime<Utc>,
    by: String,
    reason: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MessageDetail {
    #[serde(flatten)]
    message: MessageSummary,
    /// The message as received (bytes that aren't UTF-8 are replaced). Absent when the caller
    /// doesn't have the `payloads` permission (`payload_hidden` is then true), and so are the
    /// deliveries' `output`s and the `ordering_key`.
    payload: Option<String>,
    /// The payload, saved outputs and ordering key were left out: the caller may not read them.
    payload_hidden: bool,
    deliveries: Vec<DeliveryInfo>,
    /// What people did to it (resends, edits), oldest first.
    actions: Vec<ActionInfo>,
    /// An edited copy: the message it corrects.
    copy_of: Option<i64>,
    /// Brought by a Ductus link: where it came from, and where its journey began.
    link: Option<LinkFrom>,
    /// Queued by a replay from the archive (1.3.7, the official build): the archived message it
    /// was replayed from. Read it with `GET /archive/{interface}/{id}?received_at=...`.
    replayed_from: Option<ReplayedFrom>,
}

/// The archived message a replay copied.
#[derive(Serialize, ToSchema)]
pub struct ReplayedFrom {
    /// The archived message's interface, id and when it was received.
    interface: String,
    id: i64,
    received_at: DateTime<Utc>,
    /// When the replay queued this copy.
    at: DateTime<Utc>,
    /// The replay's audit row (`archive.replay`: who, why, what it asked for).
    audit_id: Option<i64>,
}

/// Where a message a Ductus link brought came from.
#[derive(Serialize, ToSchema)]
pub struct LinkFrom {
    /// The sending engine (its certificate's name).
    engine: String,
    /// The sending interface, when its messages named it.
    interface: Option<String>,
    /// The message's id on the sending engine.
    id: i64,
    /// When the sending engine received it: with this message's `received_at`, how long the hop
    /// took.
    received_at: DateTime<Utc>,
    /// How many times a person there resent it (0: the first time).
    resend: i32,
    /// The engine that received it first, its id there and when: the sending engine's, unless the
    /// sending engine had it over a link too (a relay; since 1.1.7).
    first: LinkFirstInfo,
    /// What the engines on its way signed (`sign` on their destinations), first engine first;
    /// absent when it came unsigned.
    signed: Option<LinkSignedInfo>,
}

/// A linked message's signatures, checked now from what's kept: the message as stored included.
#[derive(Serialize, ToSchema)]
pub struct LinkSignedInfo {
    /// Everything checks out. Absent when the interface doesn't check (`signed` on its source).
    proven: Option<bool>,
    /// What doesn't, when it doesn't.
    problem: Option<String>,
    steps: Vec<LinkStepInfo>,
}

/// What one engine signed. Its word only, unless `proven`.
#[derive(Serialize, ToSchema)]
pub struct LinkStepInfo {
    engine: String,
    interface: String,
    id: i64,
    received_at: DateTime<Utc>,
    /// Whether it sent something else than it received.
    changed: bool,
}

#[derive(Serialize, ToSchema)]
pub struct LinkFirstInfo {
    engine: String,
    id: i64,
    received_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct ActionInfo {
    at: DateTime<Utc>,
    /// `resend` (the delivery went back to pending), `edit` (a corrected copy was queued) or
    /// `dismiss` (a quarantined delivery was closed without sending).
    action: String,
    /// The user or token that did it.
    by: String,
    reason: Option<String>,
    destination: String,
    /// The delivery before: `sent`, `filtered` or `quarantined` (none: there was none).
    previous_status: Option<&'static str>,
    previous_attempts: Option<i32>,
    /// Its error before (hidden as `last_error` is).
    previous_error: Option<String>,
    /// The code version (12 hex characters) that had decided the delivery before (none: no code
    /// did, or an engine before 0.7.3.2).
    previous_code_version: Option<String>,
    /// `edit`: the copy's id.
    copy: Option<i64>,
}

/// One message: what was received, and what each destination did with it.
#[utoipa::path(
    get, path = "/messages/{id}", operation_id = "get_message", tag = "messages",
    params(("id" = i64, Path, description = "Message id")),
    responses((status = 200, body = MessageDetail), (status = 404, body = super::ErrorBody))
)]
async fn message(engine: Eng, caller: Caller, Path(id): Path<i64>) -> ApiResult<MessageDetail> {
    let (row, payload) =
        engine.store.message(id).await?.ok_or_else(|| ApiError::not_found(format!("no message {id}")))?;
    // Payloads hold patient data: only callers with the `payloads` permission get them, and the
    // read is in the audit log before they are returned: if it can't be written, nothing is
    // returned (an unlogged read of patient data is worse than a refused one).
    let may_read = caller.who.can("payloads");
    if may_read && engine.audit.payload_reads {
        let audit = caller.audit("message.payload.read").interface(&row.interface).message(id);
        engine.store.record_payload_read(&audit, engine.audit.payload_read_window).await.map_err(|e| {
            tracing::error!(id, error = %format!("{e:#}"), "audit log write failed: refusing to return a payload");
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "the audit log can't be written, so the payload is not shown: check the database, then try again",
            )
        })?;
    }
    let deliveries = engine
        .store
        .deliveries(MessageRef { id: row.id, received_at: row.received_at })
        .await?
        .into_iter()
        .map(|d| DeliveryInfo {
            destination: d.destination,
            status: d.status.label(),
            attempts: d.attempts,
            last_error: caller.error(d.last_error),
            output: d.output.filter(|_| may_read).map(|o| String::from_utf8_lossy(&o).into_owned()),
            fallback: d.fallback,
            decided_by: d.code_version.map(|hash| DecidedBy {
                version: crate::code::short(&hash),
                hash: crate::code::hex(&hash),
                deployed: d.deployed_at.zip(d.deployed_by).map(|(at, by)| Deployed {
                    at,
                    by,
                    reason: d.deployed_reason,
                }),
            }),
        })
        .collect();
    let (made_by, done_to): (Vec<_>, Vec<_>) =
        engine.store.actions(id).await?.into_iter().partition(|a| a.copy_id == Some(id));
    let actions = done_to
        .into_iter()
        .map(|a| ActionInfo {
            at: a.at,
            action: a.action,
            by: a.actor,
            reason: a.reason,
            destination: a.destination,
            previous_status: a.previous_status.and_then(Status::from_i16).map(Status::label),
            previous_attempts: a.previous_attempts,
            previous_error: caller.error(a.previous_error),
            previous_code_version: a.previous_code_version.as_deref().map(crate::code::short),
            copy: a.copy_id,
        })
        .collect();
    let copy_of = made_by.first().map(|a| a.message_id);
    let came = engine.store.link_origin(id).await?;
    let signed = match &came {
        Some(o) => signatures(&engine, &row.interface, o, row.received_at, &payload).await?,
        None => None,
    };
    let link = came.map(|o| {
        let first = o.first();
        LinkFrom {
            signed,
            first: LinkFirstInfo { engine: first.engine, id: first.id, received_at: first.received_at },
            engine: o.engine,
            interface: o.interface,
            id: o.id,
            received_at: o.sent_received_at,
            resend: o.resend,
        }
    });
    let replayed_from = engine.store.replayed_from(id).await?.map(|r| ReplayedFrom {
        interface: r.interface,
        id: r.message_id,
        received_at: r.received_at,
        at: r.at,
        audit_id: r.audit_id,
    });
    let payload = may_read.then(|| String::from_utf8_lossy(&payload).into_owned());
    let message = MessageSummary::for_caller(row, &caller);
    Ok(Json(MessageDetail {
        message,
        payload,
        payload_hidden: !may_read,
        deliveries,
        actions,
        copy_of,
        link,
        replayed_from,
    }))
}

/// What the engines on a linked message's way signed, checked as its interface checks it today, at
/// the time the message arrived.
async fn signatures(
    engine: &crate::control::Engine,
    interface: &str,
    came: &ductus_store::LinkOrigin,
    received_at: DateTime<Utc>,
    payload: &[u8],
) -> anyhow::Result<Option<LinkSignedInfo>> {
    use crate::provenance::{Arrived, Chains, Checker, Said};
    let running = engine.interfaces().iter().find(|i| i.config.name == interface).map(|i| i.config.clone());
    let checks = running.as_ref().and_then(|c| match &c.source {
        ductus_core::config::Source::Link(l) => l.signed.as_ref(),
        _ => None,
    });
    if came.provenance.is_none() && checks.is_none() {
        return Ok(None);
    }
    let steps: Vec<ductus_link::Step> =
        came.provenance.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    let verdict = match checks {
        None => None,
        Some(signed) => {
            let names: Vec<String> = steps.iter().map(|s| s.cert.clone()).collect();
            let chains: Chains = (engine.store.link_certificates(&names).await?.into_iter())
                .map(|(name, chain)| (name, chain.into_iter().map(Into::into).collect()))
                .collect();
            let arrived = Arrived {
                engine: &came.engine,
                id: came.id as u64,
                resend: came.resend as u32,
                received_at: came.sent_received_at.timestamp_micros(),
                payload,
            };
            let at = std::time::Duration::from_secs(received_at.timestamp().max(0) as u64);
            let at = rustls::pki_types::UnixTime::since_unix_epoch(at);
            Some(match Checker::new(signed, &engine.tls) {
                Ok(checker) => checker.check(&steps, &chains, &arrived, at).map(|_| ()),
                Err(e) => Err(format!("{e:#}")),
            })
        }
    };
    Ok(Some(LinkSignedInfo {
        proven: verdict.as_ref().map(Result::is_ok),
        problem: verdict.and_then(Result::err),
        steps: (steps.iter())
            .filter_map(|s| serde_json::from_str::<Said>(&s.said).ok())
            .map(|s| LinkStepInfo {
                changed: s.received != s.sent,
                received_at: DateTime::from_timestamp_micros(s.received_at).unwrap_or_default(),
                engine: s.engine,
                interface: s.interface,
                id: s.id as i64,
            })
            .collect(),
    }))
}
