//! Search (1.3.4): messages across the hot store and the archive (`ductus_store::search`): by key
//! (the MRN, for HL7) or control id, an index lookup; by content, type, or interface, status and
//! dates alone, a scan of at most 31 days (1.3.4b). And an archived message's payload. A key,
//! control id or content says who a message is about, so searching by them needs the `payloads`
//! permission; without it a search hides the keys found (as the message list does). Every search
//! is in the audit log before it answers (`message.search`), and so is a payload read.

use super::{ApiError, ApiResult, Caller, Eng};
use chrono::{DateTime, Utc};
use ductus_store::{Page, Status};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(search)).routes(routes!(archived_message))
}

/// What to search for. With `key` or `control_id` (and no `text`) it's an index lookup, over any
/// dates; otherwise it reads every message in its dates, at most 31 days (`from` defaults to 31
/// days before `to`, `to` to now).
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    /// The ordering key's value, exactly (the MRN, for HL7: `ordering.key`). Needs `payloads`.
    key: Option<String>,
    /// MSH-10, exactly. Needs `payloads`.
    control_id: Option<String>,
    /// Text the message contains, as it was received (case matters): a scan. Needs `payloads`.
    text: Option<String>,
    /// MSH-9's code and event (`ADT^A08`); `*` matches any run of characters (`ADT^*`).
    #[serde(rename = "type")]
    #[param(rename = "type")]
    message_type: Option<String>,
    /// Only this interface's.
    interface: Option<String>,
    /// Only this status: `pending`, `sent`, `quarantined`, `filtered` or `duplicate`.
    status: Option<String>,
    /// Received at or after (RFC 3339).
    from: Option<DateTime<Utc>>,
    /// Received before (RFC 3339).
    to: Option<DateTime<Utc>>,
    /// The previous page's `next`, with the same terms.
    page: Option<String>,
    /// At most this many (default 50, at most 500).
    limit: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct SearchResults {
    /// Newest first (a scan: the hot store's, then the archive's).
    messages: Vec<FoundMessage>,
    /// There may be more: pass it as `page`, with the same terms. A scan stops after about a
    /// second's work, so a page of a scan can be short, even empty, with a `next`.
    next: Option<String>,
    /// A scan: how far back it has read (everything received from here to `to` was searched).
    scanned_to: Option<DateTime<Utc>>,
    /// By key or control id: the hot store's partitions read without that index, made before
    /// 1.3.4 (slower, still searched); 0 once database maintenance has built it on them (DOC023).
    unindexed: i64,
}

#[derive(Serialize, ToSchema)]
pub struct FoundMessage {
    id: i64,
    received_at: DateTime<Utc>,
    interface: String,
    /// `pending`, `sent`, `quarantined`, `filtered` or `duplicate`. An archived message's is the
    /// status it was archived with.
    status: &'static str,
    /// Absent for callers without the `payloads` permission (keys are usually patient identifiers).
    ordering_key: Option<String>,
    control_id: Option<String>,
    /// Its size as received, in bytes.
    size: i32,
    /// MSH-9's code and event (`ADT^A08`); none for a message that isn't HL7 v2.
    message_type: Option<String>,
    /// In the hot store: `GET /messages/{id}` reads it, with its deliveries.
    hot: bool,
    /// In the archive: `GET /archive/{interface}/{id}` reads it. A scan doesn't look for a hot
    /// message in the archive: false for those.
    archived: bool,
    /// Its payload can still be read. False: archived without it, or past its payload window
    /// (`archive.payloads`): only that it came is kept.
    payload_kept: bool,
}

/// Messages across the hot store and the archive, newest first (a message in both is listed
/// once). By `key` or `control_id`, an index lookup; by `text`, `type`, or `interface`, `status`
/// and dates alone, a scan of at most 31 days that works about a second a call and says how far it
/// got. A key, control id or text needs the `payloads` permission; without it the keys found are
/// left out. Each search is in the audit log (`message.search`, its terms in `detail`) before it
/// answers.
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
    let given = |v: Option<String>| v.filter(|v| !v.is_empty());
    let status = match q.status.as_deref() {
        None | Some("") => None,
        Some(s) => Some(Status::parse(s).ok_or_else(|| {
            ApiError::bad_request(format!("no status `{s}`: one of pending, sent, quarantined, filtered, duplicate"))
        })?),
    };
    let page = match given(q.page) {
        Some(p) => Some(Page::parse(&p).map_err(|e| ApiError::bad_request(e.to_string()))?),
        None => None,
    };
    let s = ductus_store::Search {
        key: given(q.key),
        control_id: given(q.control_id),
        text: given(q.text),
        message_type: given(q.message_type),
        interface: given(q.interface),
        status,
        from: q.from,
        to: q.to,
        page,
        limit: q.limit.unwrap_or(50).clamp(1, ductus_store::SEARCH_LIMIT),
    };
    if s.key.is_some() || s.control_id.is_some() || s.text.is_some() {
        caller.require_permission("payloads")?;
    }
    if s.scans() {
        s.scan_dates().map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    let other = match s.page {
        Some(Page::Before(..)) => s.scans(),
        Some(Page::Hot(_) | Page::Archive(..)) => !s.scans(),
        None => false,
    };
    if other {
        return Err(ApiError::bad_request("`page` is another search's: start this one again without it"));
    }
    let detail = serde_json::json!({
        "key": s.key, "control_id": s.control_id, "text": s.text, "type": s.message_type,
        "interface": s.interface, "status": q.status, "from": s.from, "to": s.to,
    });
    let mut audit = caller.audit("message.search").detail(detail);
    if let Some(interface) = &s.interface {
        audit = audit.interface(interface);
    }
    super::record_first(&engine, audit).await?;
    let searched = engine.store.search(&s).await?;
    let messages = searched
        .found
        .into_iter()
        .map(|f| FoundMessage {
            id: f.id,
            received_at: f.received_at,
            interface: f.interface,
            status: f.status.label(),
            ordering_key: caller.key(f.ordering_key),
            control_id: f.control_id,
            size: f.size,
            message_type: f.message_type,
            hot: f.hot,
            archived: f.archived,
            payload_kept: f.payload_kept,
        })
        .collect();
    Ok(axum::Json(SearchResults {
        messages,
        next: searched.next.map(|p| p.to_string()),
        scanned_to: searched.scanned_to,
        unindexed: searched.unindexed,
    }))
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
/// have it, or no longer keeps its payload (past its payload window). 503 when the audit log
/// can't be written, or the message's segment is in the cold tier and its store can't be read now
/// (the answer names the store, segment and object; the store's reason is in the log).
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
