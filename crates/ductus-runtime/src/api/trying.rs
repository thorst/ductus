//! The playground (1.1.5): one message through an interface's code as this engine runs it, every
//! destination, sending nothing: `ductus try` from the console. The message is pasted, or one
//! stored here; the answer is what each destination would do with it now (and did then, for a
//! stored one). It runs on the engine beside its traffic, on a thread of its own with the
//! `try_message` machinery (lookups read-only, writes refused and reported, the clock pinned), one
//! at a time per engine.
//!
//! Also the interface's fixtures, listed and read, so the console can try one.

use super::{ApiError, Caller, Eng};
use crate::replay::Decision;
use crate::try_message::{self, Message};
use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Semaphore;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

/// The most a pasted message may be.
const MAX_PAYLOAD: usize = 1 << 20;
/// How long a try waits for the one before it on this engine.
const WAIT_FOR_TURN: Duration = Duration::from_secs(10);
/// The most fixtures listed.
const MAX_FIXTURES: usize = 500;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(try_message)).routes(routes!(fixtures)).routes(routes!(fixture))
}

/// One try at a time per engine: each loads the interface's code into an isolate of its own.
fn turn() -> &'static Semaphore {
    static ONE: OnceLock<Semaphore> = OnceLock::new();
    ONE.get_or_init(|| Semaphore::new(1))
}

#[derive(Deserialize, ToSchema)]
pub struct TryRequest {
    /// The message as its sender sends it (at most 1 MiB). Or `message`.
    #[serde(default)]
    payload: Option<String>,
    /// A message stored here, by its id: tried with what each destination did with it then.
    #[serde(default)]
    message: Option<i64>,
    /// Only this destination's code; absent: every destination.
    #[serde(default)]
    destination: Option<String>,
}

/// What each destination's code would do with the message now.
#[derive(Serialize, ToSchema)]
pub struct TryAnswer {
    interface: String,
    /// The interface's `format` (what a test's `input()` parses the fixture as).
    format: String,
    /// The stored message tried; absent for a pasted one.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<i64>,
    /// The code's clock: when the message was received (now, for a pasted one).
    received_at: DateTime<Utc>,
    /// The code version tried (12 hex characters): the running release's, or in folder mode the
    /// folder's files as they are now (another version than the interface's `code` when they
    /// changed since it loaded them).
    #[serde(skip_serializing_if = "Option::is_none")]
    code_version: Option<String>,
    /// What the code wrote to `console` while its modules loaded.
    loading: String,
    /// The environment's databases and APIs couldn't be set up, so the code ran without them, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    without_resources: Option<String>,
    /// How long it waited for a try before it on this engine.
    waited_ms: u64,
    /// In the interface's order.
    destinations: Vec<TriedInfo>,
}

/// One destination's code on the message.
#[derive(Serialize, ToSchema)]
pub struct TriedInfo {
    destination: String,
    /// `sent`, `filtered`, `quarantined`, or `not_decided` (it wrote somewhere, which a try doesn't
    /// do, or a lookup failed for now: `reason` says which).
    decision: String,
    /// What it would send.
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    /// Why it filters (`kill("…")`; absent: it returned null) or quarantines, or why it isn't decided.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// It looked something up: the answer is today's data.
    looked_up: bool,
    /// What its call wrote to `console`, a line each.
    console: String,
    /// The function the engine calls for it: its file (relative to the interface's folder) and
    /// export, what a test imports. Absent: no code (it sends the message as received).
    #[serde(skip_serializing_if = "Option::is_none")]
    function: Option<FunctionInfo>,
    /// For a stored message: what it did then.
    #[serde(skip_serializing_if = "Option::is_none")]
    then: Option<ThenInfo>,
}

#[derive(Serialize, ToSchema)]
pub struct FunctionInfo {
    file: String,
    name: String,
}

#[derive(Serialize, ToSchema)]
pub struct ThenInfo {
    /// Its delivery's status then: `sent`, `filtered`, `quarantined`, `pending`...
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// What it sent, when the destination keeps it (`save_output`).
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    /// The code version that decided it (12 hex characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    code_version: Option<String>,
}

/// One message through an interface's code as this engine runs it, every destination (or one),
/// **sending nothing**: what each would send, filter or quarantine, and why, with what its code
/// wrote to `console`. Lookups are made (today's data, said), writes aren't (said). A stored
/// message (`message`) comes with what each destination did then. The code is the release that
/// runs (release mode), or the project folder's files as they are now (folder mode: what a reload
/// would run, so `code_version` can differ from what runs). Runs here, beside the traffic,
/// one at a time per engine (429 when another has run 10 s). Needs the `payloads` permission (its
/// answers carry what lookups return, and a stored message is a payload read); audited as
/// `message.try`. 409 for an interface that answers HTTP requests itself (`respond`); 422 when the
/// code couldn't be loaded, saying why.
#[utoipa::path(
    post, path = "/interfaces/{name}/try", operation_id = "try_message", tag = "messages",
    params(("name" = String, Path, description = "Interface name")),
    request_body = TryRequest,
    responses(
        (status = 200, body = TryAnswer),
        (status = 400, body = super::ErrorBody, description = "No message, both, too big, or no such destination"),
        (status = 403, body = super::ErrorBody),
        (status = 404, body = super::ErrorBody),
        (status = 409, body = super::ErrorBody, description = "The interface answers HTTP requests itself"),
        (status = 422, body = super::ErrorBody, description = "The code couldn't be loaded"),
        (status = 429, body = super::ErrorBody, description = "Another try runs on this engine")
    )
)]
async fn try_message(
    engine: Eng,
    caller: Caller,
    Path(name): Path<String>,
    Json(asked): Json<TryRequest>,
) -> Result<Json<TryAnswer>, ApiError> {
    caller.require_permission("payloads")?;
    let running = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    let config = running.config.clone();
    if config.responds() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!("`{name}` answers HTTP requests itself (`respond`): test its function with `ductus test`"),
        ));
    }
    if let Some(wanted) = &asked.destination
        && !config.destinations.contains_key(wanted)
    {
        let names: Vec<&str> = config.destinations().map(|(n, _)| n).collect();
        return Err(ApiError::bad_request(format!(
            "`{name}` has no destination named `{wanted}` (it has: {})",
            names.join(", ")
        )));
    }
    let message = match (asked.payload, asked.message) {
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request(
                "give the message (`payload`) or a stored one's id (`message`), not both",
            ));
        }
        (None, None) => {
            return Err(ApiError::bad_request("give the message (`payload`) or a stored one's id (`message`)"));
        }
        (Some(payload), None) if payload.len() > MAX_PAYLOAD => {
            return Err(ApiError::bad_request(format!(
                "the message is {} bytes: a try takes at most 1 MiB (try a bigger one with `ductus try`)",
                payload.len()
            )));
        }
        (Some(payload), None) if payload.trim().is_empty() => {
            return Err(ApiError::bad_request("the message is empty: paste it, or pick a fixture"));
        }
        (Some(payload), None) => {
            Message { id: None, received_at: Utc::now(), origin: None, payload, recorded: Vec::new() }
        }
        (None, Some(id)) => match try_message::stored(&engine.store, id, &name).await {
            Ok(message) => message,
            Err(e) => return Err(ApiError::not_found(format!("{e:#}"))),
        },
    };
    let (id, received_at) = (message.id, message.received_at);

    let started = std::time::Instant::now();
    let _turn = match tokio::time::timeout(WAIT_FOR_TURN, turn().acquire()).await {
        Ok(Ok(permit)) => permit,
        _ => {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "another try runs on this engine (one at a time): try again in a moment",
            ));
        }
    };
    let waited = started.elapsed();

    let mut audit = caller.audit("message.try").interface(&name).detail(serde_json::json!({
        "destination": asked.destination, "source": if id.is_some() { "stored" } else { "pasted" },
    }));
    if let Some(id) = id {
        audit = audit.message(id);
    }
    if let Err(e) = engine.store.record(&audit).await {
        tracing::error!(error = %format!("{e:#}"), "couldn't write the audit log");
    }

    let options = try_message::Options {
        root: config.project_root().to_path_buf(),
        env: engine.environment.clone(),
        interface: name.clone(),
        message,
        destination: asked.destination.clone(),
        inspect: None,
        waiting: std::sync::Arc::new(|_| {}),
        say: std::sync::Arc::new(|_| {}),
    };
    let trial = try_message::run(options)
        .await
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, format!("couldn't try it: {e:#}")))?;

    let functions = config.functions();
    let names: Vec<&str> = config.destinations().map(|(n, _)| n).collect();
    let function_of = |destination: &str| {
        let i = names.iter().position(|n| *n == destination)?;
        let f = functions.get(i)?.as_ref()?;
        let file = f.module.strip_prefix(&config.dir).unwrap_or(&f.module);
        Some(FunctionInfo { file: file.to_string_lossy().replace('\\', "/"), name: f.name.clone() })
    };
    let destinations = trial
        .destinations
        .into_iter()
        .map(|t| {
            let (decision, output, reason) = match t.decision {
                Decision::Sent { output } => ("sent", Some(output), None),
                Decision::Filtered { reason } => ("filtered", None, reason),
                Decision::Quarantined { reason } => ("quarantined", None, Some(reason)),
                Decision::NotComparable { why } => ("not_decided", None, Some(why)),
            };
            TriedInfo {
                function: function_of(&t.destination),
                destination: t.destination,
                decision: decision.to_string(),
                output,
                reason,
                looked_up: t.looked_up,
                console: t.console,
                then: t.recorded.map(|r| ThenInfo {
                    status: r.status,
                    error: r.error,
                    output: r.output,
                    code_version: r.code_version.as_deref().map(|v| v.chars().take(12).collect()),
                }),
            }
        })
        .collect();
    Ok(Json(TryAnswer {
        interface: trial.interface,
        format: config.format.name().to_string(),
        message: id,
        received_at,
        code_version: trial.code_version.map(|v| v.chars().take(12).collect()),
        loading: trial.loading,
        without_resources: trial.without_resources,
        waited_ms: waited.as_millis() as u64,
        destinations,
    }))
}

/// An interface's fixtures.
#[derive(Serialize, ToSchema)]
pub struct FixtureList {
    /// The files in its `fixtures/` folder, by name (at most 500).
    fixtures: Vec<String>,
}

/// The files in an interface's `fixtures/` folder as this engine runs it (the release's, in
/// release mode), to try one. Anyone signed in: fixtures are in Git, made-up messages.
#[utoipa::path(
    get, path = "/interfaces/{name}/fixtures", operation_id = "list_fixtures", tag = "messages",
    params(("name" = String, Path, description = "Interface name")),
    responses((status = 200, body = FixtureList), (status = 404, body = super::ErrorBody))
)]
async fn fixtures(engine: Eng, _caller: Caller, Path(name): Path<String>) -> Result<Json<FixtureList>, ApiError> {
    let running = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    let mut fixtures: Vec<String> = std::fs::read_dir(running.config.dir.join("fixtures"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    fixtures.sort();
    fixtures.truncate(MAX_FIXTURES);
    Ok(Json(FixtureList { fixtures }))
}

/// A fixture's text.
#[derive(Serialize, ToSchema)]
pub struct FixtureText {
    name: String,
    text: String,
}

/// One of an interface's fixtures, as text. A name with a path in it is refused.
#[utoipa::path(
    get, path = "/interfaces/{name}/fixtures/{file}", operation_id = "read_fixture", tag = "messages",
    params(
        ("name" = String, Path, description = "Interface name"),
        ("file" = String, Path, description = "The fixture's file name")
    ),
    responses((status = 200, body = FixtureText), (status = 400, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn fixture(
    engine: Eng,
    _caller: Caller,
    Path((name, file)): Path<(String, String)>,
) -> Result<Json<FixtureText>, ApiError> {
    if !plain_name(&file) {
        return Err(ApiError::bad_request(format!("`{file}` isn't a fixture's name (a file name, without a path)")));
    }
    let running = engine.interface(&name).ok_or_else(|| ApiError::not_found(format!("no interface named `{name}`")))?;
    let path = running.config.dir.join("fixtures").join(&file);
    let bytes = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() as usize <= MAX_PAYLOAD => std::fs::read(&path).map_err(anyhow::Error::from)?,
        Ok(m) if m.is_file() => {
            return Err(ApiError::bad_request(format!("{file} is over 1 MiB: try it with `ductus try --fixture`")));
        }
        _ => return Err(ApiError::not_found(format!("`{name}` has no fixture named `{file}`"))),
    };
    Ok(Json(FixtureText { name: file, text: String::from_utf8_lossy(&bytes).into_owned() }))
}

/// A file name alone: no separator, not `.` or `..`, nothing hidden.
fn plain_name(file: &str) -> bool {
    !file.is_empty() && !file.contains(['/', '\\', '\0']) && !file.starts_with('.') && file.len() <= 255
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_fixture_is_named_by_its_file_alone() {
        assert!(super::plain_name("a01.hl7"));
        for bad in ["", "..", "../ductus.yaml", "x/y.hl7", "x\\y.hl7", ".env", "a\0b"] {
            assert!(!super::plain_name(bad), "{bad:?}");
        }
    }
}
