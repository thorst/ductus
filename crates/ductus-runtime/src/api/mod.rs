//! The REST API, `/api/v1`: everything the web UI shows and does goes through it, so anything
//! the UI can do, a script can too. The OpenAPI document (`/api/v1/openapi.json`) is generated
//! from the same handler declarations the router is built from (`utoipa_axum::routes!`), so the
//! spec can't drift from the code.
//!
//! Every call but `health`, `ready` and `openapi.json` needs a token (`Authorization: Bearer dux_...`,
//! made with `ductus token create`) or a browser session (`session.rs`: a user's, signed in with a
//! password, or a token's). Roles: viewer reads, operator also drains, pauses, resends and
//! corrects messages and runs connection checks, admin also manages users and tokens. Four
//! permissions go beyond a role: `payloads` (read message payloads), `audit`, `deploy` (store,
//! check and deploy releases; operators and above) and `download` (fetch a release's file only:
//! another engine's token pulling releases from this one).
//!
//! The same listener serves the web UI (`ui.rs`) at every path outside `/api`.

mod actions;
mod alerts;
mod assets;
mod audit;
mod certificates;
pub(crate) mod deployments;
pub(crate) use deployments::RECORDED_WITHIN;
mod database;
mod find;
mod hotspots;
mod license;
mod me;
mod messages;
pub(crate) mod metrics;
mod page;
mod releases;
mod reload;
mod reports;
mod retention;
mod search;
mod second_factor;
mod session;
mod status;
mod storage;
mod tokens;
mod trying;
mod ui;
mod upstream;
mod users;

use crate::control::Engine;
use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use ductus_store::{Audit, By, Principal, Role};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;

pub use audit::AuditEntry;

pub type Shared = Arc<Engine>;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ductus API",
        version = "1",
        description = "Status, messages, drain mode and reports of a running Ductus engine. Every call but `health` and `ready` needs `Authorization: Bearer <token>` (create one with `ductus token create`). Browsers sign in instead (`POST /session`) and send the session cookie; their changes also carry `X-Ductus: 1`."
    ),
    servers((url = "/api/v1")),
    modifiers(&BearerToken),
    security(("token" = []), ("session" = [])),
    tags(
        (name = "engine", description = "The engine, its interfaces and live updates"),
        (name = "session", description = "Signing a browser in and out"),
        (name = "me", description = "The signed-in user's own account: password, second factor, sessions, tokens, appearance"),
        (name = "users", description = "People who sign in (admin)"),
        (name = "messages", description = "The message browser, the quarantine, and resending or correcting messages"),
        (name = "drain", description = "Stop taking messages and deliver what's stored"),
        (name = "reports", description = "Impact, owners, connection checks and the database's health"),
        (name = "alerts", description = "Alerts: what is wrong, acknowledging and silencing, and where notifications go"),
        (name = "audit", description = "Who did what: the audit log (the `audit` permission) and your own activity"),
        (name = "retention", description = "How long messages are kept, and changes to it"),
        (name = "releases", description = "Releases made by `ductus release`: stored here, and checked against this engine's environment (the `deploy` permission)"),
        (name = "tokens", description = "API tokens (admin)"),
        (name = "license", description = "Which build runs, and the license file it reads (the official build's paid features)")
    )
)]
struct ApiDoc;

struct BearerToken;

impl Modify for BearerToken {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_default();
        let scheme = HttpBuilder::new().scheme(HttpAuthScheme::Bearer).bearer_format("dux_...").build();
        components.add_security_scheme("token", SecurityScheme::Http(scheme));
        let cookie = ApiKey::Cookie(ApiKeyValue::new(session::COOKIE));
        components.add_security_scheme("session", SecurityScheme::ApiKey(cookie));
    }
}

fn parts() -> (axum::Router<Shared>, utoipa::openapi::OpenApi) {
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(status::routes())
        .merge(session::routes())
        .merge(me::routes())
        .merge(second_factor::routes())
        .merge(users::routes())
        .merge(hotspots::routes())
        .merge(messages::routes())
        .merge(actions::routes())
        .merge(alerts::routes())
        .merge(audit::routes())
        .merge(certificates::routes())
        .merge(metrics::routes())
        .merge(releases::routes())
        .merge(deployments::routes())
        .merge(reload::routes())
        .merge(upstream::routes())
        .merge(reports::routes())
        .merge(assets::routes())
        .merge(find::routes())
        .merge(retention::routes())
        .merge(storage::routes())
        .merge(search::routes())
        .merge(database::routes())
        .merge(license::routes())
        .merge(tokens::routes())
        .merge(trying::routes())
        // The build's own operations (the official build's), checked when they were installed.
        .merge(crate::extensions::get().api.as_ref().map_or_else(OpenApiRouter::new, |api| (api.routes)()))
        .split_for_parts()
}

/// The values an `ACCESS` row may have (see `ACCESS`).
pub const ACCESSES: &[&str] = &["public", "signed", "user", "operator", "admin", "audit", "deploy", "download"];

/// Who may call what, in one place, and enforced from here (`enforce`, before the handler reads
/// anything; handlers check again). Every operation in the API document has a row (and the other
/// way round: a test), so an endpoint can't ship without someone deciding its access, and the
/// reference pages (`ductus reference`) say it: `public` needs nothing, `signed` any signed-in
/// caller (a person or a token), `user` a person signed in with a password, `operator` and
/// `admin` that role at least, `audit` the `audit` permission and `deploy` the `deploy` permission
/// (operators and admins only; admins have both). Behaviour is
/// covered by the tests that call the engine (`cargo test -p ductus --test cli`, `demo-ui.sh`).
pub const ACCESS: &[(&str, &str, &str)] = &[
    ("GET", "/health", "public"),
    ("GET", "/ready", "public"),
    ("POST", "/session", "public"),
    ("DELETE", "/session", "public"),
    ("GET", "/session", "signed"),
    ("GET", "/engine", "signed"),
    ("GET", "/events", "signed"),
    ("GET", "/metrics", "signed"),
    ("GET", "/interfaces", "signed"),
    ("GET", "/interfaces/{name}", "signed"),
    ("GET", "/interfaces/{name}/history", "signed"),
    ("GET", "/interfaces/{name}/tests", "signed"),
    ("GET", "/interfaces/{name}/openapi", "signed"),
    ("POST", "/interfaces/{name}/try", "signed"),
    ("GET", "/interfaces/{name}/fixtures", "signed"),
    ("GET", "/interfaces/{name}/fixtures/{file}", "signed"),
    ("GET", "/interfaces/{name}/messages", "signed"),
    ("GET", "/interfaces/{name}/traffic", "signed"),
    ("GET", "/messages/{id}", "signed"),
    ("GET", "/search", "signed"),
    ("GET", "/archive/{interface}/{id}", "signed"),
    ("GET", "/quarantine", "signed"),
    ("GET", "/hotspots", "signed"),
    ("GET", "/impact", "signed"),
    ("GET", "/assets", "signed"),
    ("GET", "/assets/detail", "signed"),
    ("GET", "/find", "signed"),
    ("GET", "/ports", "signed"),
    ("GET", "/ports/outbound", "signed"),
    ("GET", "/owners", "signed"),
    ("GET", "/owners/people", "signed"),
    ("POST", "/owners/reassign/preview", "signed"),
    ("GET", "/docs", "signed"),
    ("GET", "/retention", "signed"),
    ("GET", "/retention/upcoming", "signed"),
    ("GET", "/storage", "signed"),
    ("GET", "/database", "signed"),
    ("GET", "/license", "signed"),
    ("PUT", "/license", "admin"),
    ("GET", "/drain", "signed"),
    ("POST", "/drain", "operator"),
    ("DELETE", "/drain", "operator"),
    ("POST", "/lookups/clear", "operator"),
    ("POST", "/doctor", "operator"),
    ("GET", "/doctor/runs", "operator"),
    ("GET", "/doctor/runs/{id}", "operator"),
    ("GET", "/certificates", "signed"),
    ("POST", "/interfaces/{name}/destinations/{destination}/pause", "operator"),
    ("DELETE", "/interfaces/{name}/destinations/{destination}/pause", "operator"),
    ("POST", "/interfaces/{name}/destinations/{destination}/keys/pause", "operator"),
    ("DELETE", "/interfaces/{name}/destinations/{destination}/keys/pause", "operator"),
    ("GET", "/interfaces/{name}/destinations/{destination}/keys", "signed"),
    ("POST", "/interfaces/{name}/link/pause", "operator"),
    ("DELETE", "/interfaces/{name}/link/pause", "operator"),
    ("POST", "/interfaces/{name}/console", "operator"),
    ("DELETE", "/interfaces/{name}/console", "operator"),
    ("POST", "/messages/{id}/resend", "operator"),
    ("POST", "/messages/resend", "operator"),
    ("POST", "/interfaces/{name}/destinations/{destination}/resend", "operator"),
    ("POST", "/messages/{id}/edit", "operator"),
    ("POST", "/messages/{id}/dismiss", "operator"),
    ("POST", "/messages/dismiss", "operator"),
    ("GET", "/alerts", "signed"),
    ("GET", "/alerts/{id}", "signed"),
    ("POST", "/alerts/{id}/ack", "operator"),
    ("POST", "/alerts/{id}/silence", "operator"),
    ("DELETE", "/alerts/{id}/silence", "operator"),
    ("GET", "/alerts/channels", "operator"),
    ("POST", "/alerts/channels/{name}/test", "operator"),
    ("GET", "/audit", "audit"),
    ("GET", "/me/activity", "user"),
    ("POST", "/retention/{name}/confirm", "operator"),
    ("GET", "/me", "user"),
    ("PATCH", "/me", "user"),
    ("POST", "/me/password", "user"),
    ("GET", "/me/second-factor", "user"),
    ("POST", "/me/second-factor", "user"),
    ("DELETE", "/me/second-factor", "user"),
    ("POST", "/me/second-factor/confirm", "user"),
    ("POST", "/me/second-factor/recovery-codes", "user"),
    ("GET", "/me/sessions", "user"),
    ("DELETE", "/me/sessions", "user"),
    ("DELETE", "/me/sessions/{id}", "user"),
    ("GET", "/me/settings", "user"),
    ("PUT", "/me/settings", "user"),
    ("GET", "/me/tokens", "user"),
    ("POST", "/me/tokens", "user"),
    ("DELETE", "/me/tokens/{name}", "user"),
    ("GET", "/tokens", "admin"),
    ("POST", "/tokens", "admin"),
    ("DELETE", "/tokens/{name}", "admin"),
    ("GET", "/users", "admin"),
    ("POST", "/users", "admin"),
    ("PATCH", "/users/{id}", "admin"),
    ("POST", "/users/{id}/password", "admin"),
    ("POST", "/users/{id}/unlock", "admin"),
    ("DELETE", "/users/{id}/sessions", "admin"),
    ("DELETE", "/users/{id}/second-factor", "admin"),
    ("GET", "/releases", "signed"),
    ("POST", "/releases", "deploy"),
    ("GET", "/releases/{id}", "signed"),
    ("GET", "/releases/{id}/file", "download"),
    ("GET", "/releases/{id}/checks/{check}", "signed"),
    ("POST", "/releases/{id}/check", "deploy"),
    ("POST", "/deployments", "deploy"),
    ("GET", "/deployments", "signed"),
    ("GET", "/deployments/scheduled", "signed"),
    ("DELETE", "/deployments/scheduled/{id}", "deploy"),
    ("POST", "/engine/reload", "deploy"),
    ("GET", "/upstream", "signed"),
    ("POST", "/upstream/releases/{id}", "deploy"),
];

pub(crate) use deployments::in_place_outcome;
pub use metrics::{METRICS, Metric};
pub(crate) use reload::report as reload_report;

/// The OpenAPI document, without an engine (`ductus api-spec`: the web UI's types are made
/// from it).
pub fn openapi() -> utoipa::openapi::OpenApi {
    parts().1
}

/// The router (`/api/v1`, and the web UI at every other path) and its OpenAPI document.
pub fn router(engine: Shared) -> (Router, utoipa::openapi::OpenApi) {
    let (api, doc) = parts();
    let spec = doc.clone();
    let api = api
        .route("/openapi.json", axum::routing::get(move || async move { Json(spec) }))
        .route_layer(axum::middleware::from_fn_with_state(engine.clone(), enforce))
        .fallback(|| async { ApiError::not_found("no such API path (the reference is at /api/v1/openapi.json)") })
        .layer(axum::middleware::from_fn(json_refusals));
    let router = Router::new().nest("/api/v1", api.with_state(engine)).fallback(ui::serve);
    (router.layer(axum::middleware::map_response(protect)), doc)
}

/// What every API answer says to a browser, so none can be turned against the person reading it:
/// never sniff a type (`nosniff`), never keep it (`no-store`: answers carry patient data and the
/// browser's disk cache would hold it after sign-out), never frame it, run it or load anything
/// from it if opened directly (`default-src 'none'; frame-ancestors 'none'; sandbox`). The web UI's
/// pages set their own (`ui.rs`).
const API_CSP: &str = "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; sandbox";

async fn protect(mut response: Response) -> Response {
    let h = response.headers_mut();
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        h.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(API_CSP));
        if !h.contains_key(header::CACHE_CONTROL) {
            h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
        }
        h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    response
}

/// Every API refusal in the API's own format, `{"error": "..."}` (1.0.1). axum answers a request
/// its extractors refuse (a body that isn't the JSON asked for: 400, 415 or 422; one over the size
/// limit: 413; a bad query or path value: 400) in plain text, and a method a path doesn't take
/// (405) with no body at all; a client reading `error` from every refusal got nothing from those.
/// The text is axum's (it says what was wrong, e.g. `Failed to deserialize the JSON body into the
/// target type: missing field `name``) and kept as it is. The engine's own answers are JSON
/// already; `/metrics` is text, but never a 4xx.
async fn json_refusals(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let method = request.method().clone();
    let response = next.run(request).await;
    let status = response.status();
    if !status.is_client_error() {
        return response;
    }
    let content_type = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if content_type.starts_with("application/json") {
        return response;
    }
    let (parts, body) = response.into_parts();
    // axum's texts are a line or two; anything longer isn't one of them.
    let text = axum::body::to_bytes(body, 16 << 10).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&text).trim().to_string();
    let message = match (status, text.is_empty()) {
        (StatusCode::METHOD_NOT_ALLOWED, true) => {
            format!("this API path doesn't take {method} (the reference is at /api/v1/openapi.json)")
        }
        (_, true) => status.canonical_reason().unwrap_or("refused").to_lowercase(),
        (_, false) => text,
    };
    let mut json = ApiError::new(status, message).into_response();
    // What axum said beside the text (a 405's `Allow`) stays.
    for (name, value) in &parts.headers {
        if name != header::CONTENT_TYPE && name != header::CONTENT_LENGTH {
            json.headers_mut().append(name, value.clone());
        }
    }
    json
}

/// Serve the API at `host:port` (HTTPS with `tls`) until the engine shuts down. The task ends
/// once the requests in flight have been answered: the one that asked for the shutdown (a drain
/// with `stop`) gets its answer before the process exits.
pub async fn serve(
    engine: Shared,
    host: &str,
    port: u16,
    tls: Option<Arc<rustls::ServerConfig>>,
    admission: crate::tls::Admission,
) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    use anyhow::Context;
    let listener = crate::systemd::listen(host, port).await.with_context(|| {
        format!("binding the REST API to {host}:{port} (`api.listen` in ductus.yaml; `off` to run without it)")
    })?;
    let https = tls.is_some();
    // `serve` puts the caller's address on each request (`ConnectInfo`, for the audit log).
    let listener = crate::tls::Listener::new(listener, tls, "the REST API", admission)?;
    tracing::info!(%host, port, https, "REST API listening (/api/v1)");
    let (shutdown, ended) = (engine.shutdown.clone(), engine.ended.clone());
    let (mut router, _) = router(engine);
    if https {
        // Browsers that have seen HTTPS here never try plain HTTP again (a year), nor to names
        // under this one (ASVS 3.4.1, level 2).
        router = router.layer(axum::middleware::map_response(|mut response: axum::response::Response| async {
            response.headers_mut().insert(
                axum::http::header::STRICT_TRANSPORT_SECURITY,
                axum::http::HeaderValue::from_static("max-age=31536000; includeSubDomains"),
            );
            response
        }));
    }
    // Until `shutdown` and the answers in flight then (live updates end with it), or until the
    // engine ended (a caller that doesn't read its answer: `API_ANSWERS_WITHIN`).
    Ok(tokio::spawn(async move {
        let serving = crate::serve::serve(listener, router, shutdown.cancelled_owned());
        ended.run_until_cancelled_owned(serving).await;
    }))
}

/// An error answer: `{"error": "..."}` with a status.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

#[derive(Serialize, ToSchema)]
pub struct ErrorBody {
    /// What went wrong, in plain words.
    error: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        // The reason can name an internal host or quote a value (a database names the one it
        // refused), so it's the log's; the answer has what finds it there (ASVS 16.5.1). An
        // unreachable database is said: it's the usual one, and whoever asked can act on it.
        let reference = format!("{:x}", Utc::now().timestamp_micros());
        tracing::error!(reference, error = %format!("{e:#}"), "API call failed");
        // A cold-tier segment that can't be read: which store and segment is said (the reader
        // can act on it, and the rest of the archive still reads), its store's reason logged.
        if let Some(u) = e.downcast_ref::<ductus_store::cold::Unreadable>() {
            let message = match u.store_failed {
                true => format!(
                    "cold store `{}` can't be read now (archive segment {}, object `{}`): its log says why (look for \
                     reference={reference}); the segment reads again once the store answers",
                    u.store, u.segment, u.key
                ),
                false => u.to_string(),
            };
            return Self::new(StatusCode::SERVICE_UNAVAILABLE, message);
        }
        let unreachable = e.chain().filter_map(|c| c.downcast_ref::<sqlx::Error>()).any(|e| {
            matches!(e, sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Tls(_))
        });
        let what = match unreachable {
            true => "the engine can't reach its database",
            false => "the engine couldn't do this",
        };
        let message = format!("{what}: its log says why (look for reference={reference})");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { error: self.message })).into_response()
    }
}

pub type ApiResult<T> = Result<Json<T>, ApiError>;

/// Who is calling: a user (signed in with a password) or a token, directly or through a
/// browser's session (`session` is then when it ends, and `cookie` its secret).
#[derive(Clone)]
pub struct Caller {
    pub who: Principal,
    pub session: Option<DateTime<Utc>>,
    pub cookie: Option<String>,
    /// How they came (`session`: the web UI; `token`: a bearer token), for the audit log.
    pub via: &'static str,
    /// The address the connection came from (a proxy's, when there is one).
    pub ip: Option<IpAddr>,
    /// The method and path called (`POST /api/v1/drain`), for a refusal's log line.
    pub request: String,
}

/// Refusals of one kind, logged at most once a minute: the first at once, then the next one a
/// minute or more later with how many there were in between (`refused`).
struct Refusals(std::sync::Mutex<(Option<std::time::Instant>, u64)>);

impl Refusals {
    const fn new() -> Self {
        Self(std::sync::Mutex::new((None, 0)))
    }

    fn note(&self, log: impl FnOnce(u64)) {
        let mut seen = self.0.lock().unwrap_or_else(|e| e.into_inner());
        seen.1 += 1;
        if seen.0.is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(60)) {
            log(seen.1);
            *seen = (Some(std::time::Instant::now()), 0);
        }
    }
}

/// Calls refused for a role or permission the caller lacks.
static REFUSED_CALLS: Refusals = Refusals::new();
/// Calls with a token nobody has (wrong, revoked, or a guess).
static UNKNOWN_TOKENS: Refusals = Refusals::new();
/// Calls with a session cookie that's no longer live (ended, expired, or a guess).
static ENDED_SESSIONS: Refusals = Refusals::new();

impl Caller {
    /// Who this is, for the audit log.
    pub fn by(&self) -> By<'_> {
        match (self.who.token_id, self.who.user_id) {
            (Some(token), owner) => By::token(token, owner, &self.who.name, self.via, self.ip),
            (None, Some(user)) => By::user(user, &self.who.name, self.via, self.ip),
            (None, None) => By::anonymous(self.ip),
        }
    }

    /// A row for the audit log about something this caller did.
    pub fn audit<'a>(&'a self, action: &'a str) -> Audit<'a> {
        Audit::new(self.by(), action)
    }

    /// Refuse unless the caller's role is at least `role` (a refusal is logged).
    pub fn require(&self, role: Role) -> Result<(), ApiError> {
        if self.who.role >= role {
            return Ok(());
        }
        self.refused(role.label());
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            format!("`{}` is a {}; this needs {}", self.who.name, self.who.role.label(), role.label()),
        ))
    }

    /// Refuse unless the caller was given `permission` (admins have them all; a refusal is logged).
    pub fn require_permission(&self, permission: &str) -> Result<(), ApiError> {
        if self.who.can(permission) {
            return Ok(());
        }
        self.refused(permission);
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            format!("`{}` doesn't have the `{permission}` permission: ask an admin for it", self.who.name),
        ))
    }

    /// A refused call, in the engine's log (ASVS 16.3.2): who, from where, what, and what it
    /// needed. Not the audit log, which is for what was done; at most once a minute, with how many
    /// since, so a script retrying in a loop can't flood it.
    fn refused(&self, needed: &str) {
        let ip = self.ip.map(|ip| ip.to_string()).unwrap_or_default();
        REFUSED_CALLS.note(|count| {
            tracing::warn!(who = %self.who.name, %ip, request = %self.request, needed, refused = count, "API call refused: not allowed");
        });
    }

    pub fn name(&self) -> &str {
        &self.who.name
    }

    /// Whether the caller was given `permission` (admins have them all).
    pub fn can(&self, permission: &str) -> bool {
        self.who.can(permission)
    }

    /// Ordering keys are patient identifiers more often than not (an MRN), so they're for callers
    /// who may read payloads (ASVS 8.2.3: field-level access). True: the caller gets none, and the
    /// answer says so (`keys_hidden`), so an empty key isn't read as "no key".
    pub fn keys_hidden(&self) -> bool {
        !self.who.can("payloads")
    }

    /// `key` if the caller may see ordering keys, else none.
    pub fn key(&self, key: Option<String>) -> Option<String> {
        key.filter(|_| !self.keys_hidden())
    }

    /// A stored error or filter reason if the caller may read payloads, since it can quote the
    /// message (the code's own words, the receiver's answer); else `HIDDEN_ERROR` in its place,
    /// so it isn't read as "no error".
    pub fn error(&self, text: Option<String>) -> Option<String> {
        match self.who.can("payloads") {
            true => text,
            false => text.map(|_| HIDDEN_ERROR.to_string()),
        }
    }

    /// The signed-in person, for what only a person has (a password, sessions, settings).
    pub fn user_id(&self) -> Result<i32, ApiError> {
        self.who.user_id.filter(|_| self.who.token_id.is_none()).ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "this is for people signed in with a username and password, not tokens",
            )
        })
    }
}

/// What a stored error reads as without the `payloads` permission.
pub const HIDDEN_ERROR: &str = "hidden (needs the payloads permission)";

/// Write an audit row before doing what it says (for actions that have no database transaction of
/// their own: a pause, a drain). If the log can't be written the action is refused: nothing
/// happens that the log doesn't know about.
pub async fn record_first(engine: &Shared, audit: Audit<'_>) -> Result<(), ApiError> {
    engine.store.record(&audit).await.map(|_| ()).map_err(|e| {
        tracing::error!(action = audit.action, error = %format!("{e:#}"), "audit log write failed: refusing the action");
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "the audit log can't be written, so this was not done: check the database, then try again",
        )
    })
}

/// A caller whose password an admin chose and who hasn't changed it yet: only changing it (and
/// saying who they are, or signing out) works. Every other call answers 403 `password_change_required`.
pub struct MustChange(pub Caller);

/// A signed-in browser's requests that change something must carry this header. Other sites
/// can't send it without the engine agreeing first (CORS, which it never does), so a page
/// elsewhere can't use the session cookie to act. Scripts using a token don't need it.
pub const BROWSER_HEADER: &str = "x-ductus";

/// Whether a browser's request means someone is there. The web UI refreshes by itself, so without
/// this an open page would keep its session from ever being idle (`auth.session.idle`, a shared
/// screen's automatic sign-out): it sends `X-Ductus: idle` when nobody has touched the page for a
/// minute. `/events` can't carry a header (EventSource) and reconnects by itself: never a use.
fn someone_is_there(parts: &Parts) -> bool {
    let idle = parts.headers.get(BROWSER_HEADER).is_some_and(|v| v == "idle");
    !idle && !parts.uri.path().ends_with("/events")
}

/// The address the connection came from.
fn peer(parts: &Parts) -> Option<IpAddr> {
    parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip())
}

/// `Authorization: Bearer ...`, if given.
fn bearer(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("bearer ")).map(str::trim)
}

async fn identify(parts: &Parts, engine: &Shared) -> Result<Caller, ApiError> {
    let unauthorized = |message: &str| {
        ApiError::new(StatusCode::UNAUTHORIZED, format!("{message} (create a token with `ductus token create`)"))
    };
    let ip = peer(parts);
    let request = format!("{} {}", parts.method, parts.uri.path());
    // A failed authentication is logged (ASVS 16.3.1), never what was sent: a token typed into
    // the wrong place may be a real one of someone else's.
    fn failed(kind: &'static Refusals, what: &str, ip: Option<IpAddr>, request: &str) {
        let ip = ip.map(|ip| ip.to_string()).unwrap_or_default();
        kind.note(|count| tracing::warn!(%ip, request, refused = count, "API call refused: {what}"));
    }
    if let Some(secret) = bearer(parts) {
        return match engine.store.authenticate(secret).await? {
            Some(who) => Ok(Caller { who, session: None, cookie: None, via: "token", ip, request }),
            None => {
                failed(&UNKNOWN_TOKENS, "unknown or revoked token", ip, &request);
                Err(unauthorized("unknown or revoked token"))
            }
        };
    }
    let Some(secret) = session::cookie(parts) else {
        return Err(unauthorized("missing `Authorization: Bearer <token>`"));
    };
    if !parts.method.is_safe() && !parts.headers.contains_key(BROWSER_HEADER) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "a change made with a session cookie needs the `X-Ductus: 1` header",
        ));
    }
    match engine.store.session_request(secret, session::limits(engine), someone_is_there(parts)).await? {
        Some((who, ends)) => {
            Ok(Caller { who, session: Some(ends), cookie: Some(secret.to_string()), via: "session", ip, request })
        }
        None => {
            failed(&ENDED_SESSIONS, "the session has ended (or never was)", ip, &request);
            Err(ApiError::new(StatusCode::UNAUTHORIZED, "the session has ended: sign in again"))
        }
    }
}

/// The `ACCESS` row of `method` `path` (the route's pattern, `/messages/{id}`), if it has one, or
/// the build's own row for one of its operations (`extensions::Api`).
pub fn access_of(method: &str, path: &str) -> Option<&'static str> {
    access_in(crate::extensions::get().api.as_ref().map_or(&[][..], |api| api.access), method, path)
}

fn access_in(theirs: &[(&str, &str, &'static str)], method: &str, path: &str) -> Option<&'static str> {
    ACCESS.iter().chain(theirs).find(|(m, p, _)| *m == method && *p == path).map(|(_, _, a)| *a)
}

/// Whether `caller` passes `access` (an `ACCESS` value): the same rules the handlers apply.
fn allowed(access: &str, caller: &Caller) -> Result<(), ApiError> {
    match access {
        "public" | "signed" => Ok(()),
        "user" => caller.user_id().map(|_| ()),
        "operator" => caller.require(Role::Operator),
        "admin" => caller.require(Role::Admin),
        "audit" => caller.require_permission("audit"),
        "deploy" => caller.require_permission("deploy"),
        // Another engine's token pulling releases; anyone who may deploy may also download.
        "download" if caller.can("download") => Ok(()),
        "download" => caller.require_permission("deploy"),
        other => Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("unknown access `{other}`"))),
    }
}

/// `ACCESS` enforced before the handler runs (ASVS 8.2.1): who isn't allowed by its row is
/// refused before anything of the request is read (its body, its path's values), so a handler
/// can't answer 404 or 422 to someone who may not call it at all, and a handler that forgot its
/// own check is still covered. The caller found is kept for the handler (`Caller`'s extractor
/// takes it from here), so a call still costs one look-up. Handlers keep their own checks.
async fn enforce(
    State(engine): State<Shared>,
    matched: Option<axum::extract::MatchedPath>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = matched.as_ref().map(|m| m.as_str().trim_start_matches("/api/v1")).unwrap_or("");
    let Some(access) = access_of(request.method().as_str(), path) else {
        return next.run(request).await;
    };
    if access == "public" {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    let caller = match identify(&parts, &engine).await {
        Ok(caller) => caller,
        Err(refused) => return refused.into_response(),
    };
    if let Err(refused) = allowed(access, &caller) {
        return refused.into_response();
    }
    parts.extensions.insert(caller);
    next.run(axum::extract::Request::from_parts(parts, body)).await
}

impl FromRequestParts<Shared> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, engine: &Shared) -> Result<Self, ApiError> {
        let caller = match parts.extensions.get::<Caller>() {
            Some(found) => found.clone(),
            None => identify(parts, engine).await?,
        };
        if caller.who.must_change_password {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "password_change_required: choose a new password first (POST /me/password)",
            ));
        }
        if must_set_up_second_factor(engine, &caller.who) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "second_factor_setup_required: this engine requires a second factor: set yours up first (Account in the web UI; POST /me/second-factor)",
            ));
        }
        Ok(caller)
    }
}

/// `auth.second_factor` is `required` and `who` is a person's own session without one: only
/// setting it up (and saying who they are, changing their password, signing out) works.
pub fn must_set_up_second_factor(engine: &Shared, who: &Principal) -> bool {
    engine.auth.second_factor == ductus_core::settings::SecondFactor::Required
        && who.without_second_factor
        && who.token_id.is_none()
}

impl FromRequestParts<Shared> for MustChange {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, engine: &Shared) -> Result<Self, ApiError> {
        match parts.extensions.get::<Caller>() {
            Some(found) => Ok(MustChange(found.clone())),
            None => identify(parts, engine).await.map(MustChange),
        }
    }
}

/// `State` for handlers, shorter.
pub type Eng = State<Shared>;

#[cfg(test)]
mod tests {
    /// A 500 says where the reason is, never the reason (it can quote a value or name a host); an
    /// unreachable database is said.
    #[test]
    fn an_internal_error_s_text_stays_in_the_log() {
        let e = super::ApiError::from(anyhow::anyhow!("invalid input: \"SMITH\"").context("reading db1.internal"));
        assert!(e.message.starts_with("the engine couldn't do this: its log says why"), "{}", e.message);
        assert!(!e.message.contains("SMITH") && !e.message.contains("db1"), "{}", e.message);
        let down = super::ApiError::from(anyhow::Error::from(sqlx::Error::PoolTimedOut).context("reading messages"));
        assert!(down.message.starts_with("the engine can't reach its database"), "{}", down.message);
    }

    /// A parameter struct without `#[into_params(parameter_in = Query)]` is published as path
    /// parameters (the message browser's `status` once was): clients generated from the
    /// document then can't call it.
    #[test]
    fn the_document_has_path_parameters_only_where_the_path_has_them() {
        let doc = serde_json::to_value(super::openapi()).unwrap();
        let mut checked = 0;
        for (path, item) in doc["paths"].as_object().unwrap() {
            for op in item.as_object().unwrap().values() {
                for p in op["parameters"].as_array().into_iter().flatten() {
                    let name = p["name"].as_str().unwrap();
                    let in_path = path.contains(&format!("{{{name}}}"));
                    assert_eq!(p["in"] == "path", in_path, "{path}: parameter `{name}` is in {}", p["in"]);
                    checked += 1;
                }
            }
        }
        assert!(checked > 10, "only {checked} parameters found: did the document's shape change?");
    }

    use super::ACCESS;

    #[test]
    fn every_operation_has_a_decided_access() {
        let doc = serde_json::to_value(super::openapi()).unwrap();
        let mut in_doc = std::collections::BTreeSet::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                let public = op["security"] == serde_json::json!([{}]);
                in_doc.insert((method.to_uppercase(), path.clone(), public));
            }
        }
        let in_table: std::collections::BTreeSet<_> =
            ACCESS.iter().map(|(m, p, a)| (m.to_string(), p.to_string(), *a == "public")).collect();
        let missing: Vec<_> = in_doc.difference(&in_table).collect();
        let stale: Vec<_> = in_table.difference(&in_doc).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "add a row to ACCESS (in api/mod.rs tests) for {missing:?}, and drop rows for {stale:?} \
             (a public row must be the operations the document marks `security: []`)"
        );
        for (method, path, access) in ACCESS {
            assert!(super::ACCESSES.contains(access), "{method} {path}: {access}");
            assert_eq!(super::access_of(method, path), Some(*access), "{method} {path} is listed twice");
        }
    }

    /// A build's own operations are enforced by their own rows (`extensions::Api`), beside the
    /// core's: `enforce` would pass a path it found no row for.
    #[test]
    fn a_build_s_own_rows_are_looked_up_beside_the_core_s() {
        let theirs = [("GET", "/license/usage", "signed"), ("PUT", "/plugged", "admin")];
        assert_eq!(super::access_in(&theirs, "PUT", "/plugged"), Some("admin"));
        assert_eq!(super::access_in(&theirs, "GET", "/license"), Some("signed"));
        assert_eq!(super::access_in(&theirs, "PUT", "/license"), Some("admin"));
        assert_eq!(super::access_in(&theirs, "GET", "/plugged"), None);
        assert_eq!(super::access_in(&[], "PUT", "/plugged"), None, "the community edition has none");
    }

    /// utoipa names an operation after its handler, and two modules' `list` once shared one
    /// id: the UI's generated types then gave `GET /tokens` the message browser's answer.
    /// Name a clashing handler's operation with `operation_id = "..."`.
    #[test]
    fn every_operation_has_its_own_id() {
        let doc = serde_json::to_value(super::openapi()).unwrap();
        let mut seen = std::collections::HashMap::new();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, op) in item.as_object().unwrap() {
                let id = op["operationId"].as_str().unwrap();
                if let Some(other) = seen.insert(id.to_string(), format!("{method} {path}")) {
                    panic!("operationId `{id}` is used by {other} and {method} {path}");
                }
            }
        }
        assert!(seen.len() > 20, "only {} operations found", seen.len());
    }
}
