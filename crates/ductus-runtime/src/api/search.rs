//! Search (1.3.4): a key's (the MRN, for HL7) or a control id's messages across the hot store and
//! the archive (`ductus_store::search`), and an archived message's payload. Both reveal who a
//! message is about, so both need the `payloads` permission and are in the audit log before they
//! answer (`message.search`, `message.payload.read`).

use super::{ApiError, ApiResult, Caller, Eng};
use chrono::{DateTime, Utc};
use ductus_store::Status;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(search)).routes(routes!(archived_message))
}

/// What to search for: `key` or `control_id` (or both), narrowed by the rest.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    /// The ordering key's value, exactly (the MRN, for HL7 by default: `ordering.key`).
    key: Option<String>,
    /// MSH-10, exactly.
    control_id: Option<String>,
    /// Only this interface's.
    interface: Option<String>,
    /// Only this status: `pending`, `sent`, `quarantined`, `filtered` or `duplicate`.
    status: Option<String>,
    /// Received at or after (RFC 3339).
    from: Option<DateTime<Utc>>,
    /// Received before (RFC 3339).
    to: Option<DateTime<Utc>>,
    /// The next page: the last result's `received_at` and `id`, from the previous page's `next`.
    before_at: Option<DateTime<Utc>>,
    before_id: Option<i64>,
    /// At most this many (default 50, at most 500).
    limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct SearchResults {
    /// Newest first.
    messages: Vec<FoundMessage>,
    /// For the next page (`before_at`, `before_id`); none when this one was the last.
    next: Option<NextPage>,
}

#[derive(Serialize, ToSchema)]
pub struct NextPage {
    before_at: DateTime<Utc>,
    before_id: i64,
}

#[derive(Serialize, ToSchema)]
pub struct FoundMessage {
    id: i64,
    received_at: DateTime<Utc>,
    interface: String,
    /// `pending`, `sent`, `quarantined`, `filtered` or `duplicate`. An archived message's is the
    /// status it was archived with.
    status: &'static str,
    ordering_key: Option<String>,
    control_id: Option<String>,
    /// Its size as received, in bytes.
    size: i32,
    /// MSH-9's code and event (`ADT^A08`), when it's archived (the hot store doesn't keep it).
    message_type: Option<String>,
    /// In the hot store: `GET /messages/{id}` reads it, with its deliveries.
    hot: bool,
    /// In the archive: `GET /archive/{interface}/{id}` reads it.
    archived: bool,
    /// Its payload can still be read. False: archived without it, or past its payload window
    /// (`archive.payloads`): only that it came is kept.
    payload_kept: bool,
}

/// A key's or a control id's messages, newest first, from the hot store and the archive (a message
/// in both is listed once). Needs the `payloads` permission: a key is usually an MRN. Each search
/// is in the audit log (`message.search`, its terms in `detail`) before it answers.
#[utoipa::path(
    get, path = "/search", operation_id = "search_messages", tag = "messages",
    params(SearchQuery),
    responses((status = 200, body = SearchResults), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 503, body = super::ErrorBody))
)]
async fn search(
    engine: Eng,
    caller: Caller,
    axum::extract::Query(q): axum::extract::Query<SearchQuery>,
) -> ApiResult<SearchResults> {
    caller.require_permission("payloads")?;
    let status = match q.status.as_deref() {
        None | Some("") => None,
        Some(s) => Some(Status::parse(s).ok_or_else(|| {
            ApiError::bad_request(format!("no status `{s}`: one of pending, sent, quarantined, filtered, duplicate"))
        })?),
    };
    let before = match (q.before_at, q.before_id) {
        (Some(at), Some(id)) => Some((at, id)),
        (None, None) => None,
        _ => return Err(ApiError::bad_request("give both `before_at` and `before_id` (the previous page's `next`)")),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, ductus_store::SEARCH_LIMIT);
    let s = ductus_store::Search {
        key: q.key.filter(|k| !k.is_empty()),
        control_id: q.control_id.filter(|c| !c.is_empty()),
        interface: q.interface.filter(|i| !i.is_empty()),
        status,
        from: q.from,
        to: q.to,
        before,
        limit,
    };
    if s.key.is_none() && s.control_id.is_none() {
        return Err(ApiError::bad_request(
            "say what to search for: `key` (the MRN, for HL7) or `control_id` (MSH-10); to list an interface's messages, use GET /interfaces/{name}/messages",
        ));
    }
    let detail = serde_json::json!({
        "key": s.key, "control_id": s.control_id, "interface": s.interface, "status": q.status,
        "from": s.from, "to": s.to,
    });
    let mut audit = caller.audit("message.search").detail(detail);
    if let Some(interface) = &s.interface {
        audit = audit.interface(interface);
    }
    super::record_first(&engine, audit).await?;
    let found = engine.store.search(&s).await?;
    let next = (found.len() as i64 == limit)
        .then(|| found.last().map(|f| NextPage { before_at: f.received_at, before_id: f.id }))
        .flatten();
    let messages = found
        .into_iter()
        .map(|f| FoundMessage {
            id: f.id,
            received_at: f.received_at,
            interface: f.interface,
            status: f.status.label(),
            ordering_key: f.ordering_key,
            control_id: f.control_id,
            size: f.size,
            message_type: f.message_type,
            hot: f.hot,
            archived: f.archived,
            payload_kept: f.payload_kept,
        })
        .collect();
    Ok(axum::Json(SearchResults { messages, next }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ArchivedQuery {
    /// Its `received_at`, as a search gave it (the archive is found by it).
    received_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
pub struct ArchivedMessage {
    id: i64,
    interface: String,
    received_at: DateTime<Utc>,
    /// The message as received (text; bytes that aren't UTF-8 are replaced with the Unicode replacement
    /// character, U+FFFD).
    payload: String,
}

/// An archived message's payload, as received. Needs the `payloads` permission; the read is in the
/// audit log before it's returned, as `GET /messages/{id}`'s is. 404 when the archive doesn't
/// have it, or no longer keeps its payload (past its payload window).
#[utoipa::path(
    get, path = "/archive/{interface}/{id}", operation_id = "get_archived_message", tag = "messages",
    params(("interface" = String, Path, description = "Interface name"), ("id" = i64, Path, description = "Message id"), ArchivedQuery),
    responses((status = 200, body = ArchivedMessage), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody), (status = 503, body = super::ErrorBody))
)]
async fn archived_message(
    engine: Eng,
    caller: Caller,
    axum::extract::Path((interface, id)): axum::extract::Path<(String, i64)>,
    axum::extract::Query(q): axum::extract::Query<ArchivedQuery>,
) -> ApiResult<ArchivedMessage> {
    caller.require_permission("payloads")?;
    // Logged first, whatever the answer: an unlogged read of patient data is worse than a refused one.
    if engine.audit.payload_reads {
        let audit = caller.audit("message.payload.read").interface(&interface).message(id);
        engine.store.record_payload_read(&audit, engine.audit.payload_read_window).await.map_err(|e| {
            tracing::error!(id, error = %format!("{e:#}"), "audit log write failed: refusing to return a payload");
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "the audit log can't be written, so the payload is not shown: check the database, then try again",
            )
        })?;
    }
    let payload = engine.store.read_archived(&interface, id, q.received_at).await?.ok_or_else(|| {
        ApiError::not_found(format!(
            "{interface}'s archive has no payload for message {id} received at {}: not archived, or past its payload window",
            q.received_at
        ))
    })?;
    Ok(axum::Json(ArchivedMessage {
        id,
        interface,
        received_at: q.received_at,
        payload: String::from_utf8_lossy(&payload).into_owned(),
    }))
}
