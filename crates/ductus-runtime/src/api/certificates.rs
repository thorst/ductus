//! Certificates the engine connects to (as its checks last saw them), and the checks themselves
//! (the engine's scheduled ones and those someone asked for, the last 30).

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use axum::Json;
use axum::extract::{Path, Query};
use chrono::{DateTime, Utc};
use ductus_core::alerts::{self, CertificateSettings};
use ductus_store::{DoctorRunRow, Role};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(list)).routes(routes!(runs)).routes(routes!(run))
}

#[derive(Serialize, ToSchema)]
pub struct CertificateInfo {
    /// `remote` (a server the engine connects to, as its last check saw it) or `ours` (a pair
    /// the engine presents, as it loaded it).
    pub side: String,
    /// `empi` (resources.yaml), `alerts.smtp`, `alerts.<channel>`, `alerts.heartbeat`, or
    /// `<interface>/<destination>`; ours: the `certificates:` entry.
    pub resource: String,
    /// Ours: this server's name.
    pub host: String,
    /// Ours: 0 (see `presented`).
    pub port: u16,
    /// Ours: where it is presented (`0.0.0.0:6661 MLLP over TLS (adt)`, `client certificate to
    /// hie.example.org:7443 (adt → hie)`); an OpenPGP key: what it's used for (`decrypts files
    /// `claims-in` picks up`).
    pub presented: Vec<String>,
    /// An OpenPGP key (a `pgp:` entry, ours: `side` is `ours`), not a certificate: `subject` is
    /// its user id, `fingerprint` its own (40 hex digits, as `gpg --fingerprint` shows), and
    /// `chain_earliest` the part of it that ends first (`its encryption subkey`).
    pub pgp: bool,
    /// `ok`, `expiring` (within the first of `alerts.certificates.warn_before`), `expired`, or
    /// `unknown` (never read: not checked yet, or never reachable). An OpenPGP key that never
    /// expires is `ok`, with no `days_left`.
    pub state: String,
    /// Whole days left (UTC dates), counted to the earliest expiry in the chain; negative once
    /// expired.
    pub days_left: Option<i64>,
    /// The step of the countdown it is within (a warn day; 0 once expired).
    pub stage: Option<i32>,
    pub subject: Option<String>,
    pub issuer: Option<String>,
    /// SHA-256 of the server certificate, hex.
    pub fingerprint: Option<String>,
    pub not_before: Option<DateTime<Utc>>,
    /// The server certificate's own expiry.
    pub not_after: Option<DateTime<Utc>>,
    /// The earliest expiry in its chain (what counts).
    pub chain_not_after: Option<DateTime<Utc>>,
    /// Whose that is, when it isn't the server certificate's (an intermediate).
    pub chain_earliest: Option<String>,
    /// This server trusts it (none for ours: whether senders do isn't known here).
    pub trusted: Option<bool>,
    /// Why the last check failed, if it did; ours: why renewed files can't be used (the pair
    /// loaded before is still presented).
    pub error: Option<String>,
    /// The last check; ours: now (read from memory).
    pub checked_at: Option<DateTime<Utc>>,
    /// When the certificate shown was read (older than `checked_at` when the last check couldn't).
    pub read_at: Option<DateTime<Utc>>,
    /// Its alert (`/alerts/{id}`), when alerts are set up.
    pub alert: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct DoctorRun {
    pub id: i64,
    pub at: DateTime<Utc>,
    /// `certificates` or `full`.
    pub mode: String,
    /// `schedule`, or who asked.
    pub started_by: String,
    pub seconds: f64,
    pub checks: i32,
    pub failed: i32,
}

impl From<DoctorRunRow> for DoctorRun {
    fn from(r: DoctorRunRow) -> Self {
        Self {
            id: r.id,
            at: r.at,
            mode: r.mode,
            started_by: r.started_by,
            seconds: r.seconds,
            checks: r.checks,
            failed: r.failed,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct CertificatesOverview {
    /// A page of them: earliest expiry first; never read ones last.
    pub certificates: Vec<CertificateInfo>,
    /// Pass as `before` for the next page; absent on the last page.
    pub next_before: Option<String>,
    /// How many match the filters, on every page.
    pub matched: usize,
    /// Every certificate and key listed here, whatever the filters.
    pub total: usize,
    /// Over all of them: expired, expiring (within the first warn day) and never read.
    pub expired: usize,
    pub expiring: usize,
    pub unknown: usize,
    /// The steps of the countdown, as `alerts.certificates.warn_before` takes them (`30d`).
    pub warn_before: Vec<String>,
    /// How often the engine checks by itself, in seconds; none when `doctor.schedule: off`.
    pub schedule_seconds: Option<u64>,
    /// What those checks cover: `certificates` or `full`.
    pub mode: String,
    /// The last check the engine ran by itself.
    pub last_scheduled: Option<DoctorRun>,
    /// The last check of any kind.
    pub last_run: Option<DoctorRun>,
    /// A rule names `certificate` (alerts are sent about them).
    pub alerting: bool,
}

/// Which certificates `GET /certificates` lists, besides `q`.
#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct CertificatesParams {
    /// Only `remote` ones (servers the engine connects to) or only `ours`.
    side: Option<String>,
    /// Only those that need renewing: expired, or within the first warn day.
    renew: Option<bool>,
}

/// Earliest expiry first, never read ones last; then by resource, host and port (unique).
fn certificate_key(c: &CertificateInfo) -> String {
    let ends = c.chain_not_after.map(|e| super::page::ascending(e.timestamp_millis().max(0) as u64));
    format!(
        "{}{}{}\0{}\0{}",
        u8::from(ends.is_none()),
        ends.unwrap_or_default(),
        c.resource,
        c.host,
        super::page::ascending(c.port.into())
    )
}

/// Every certificate the engine connects to, as its last check saw it (read even when this
/// server doesn't trust them), every one it presents and every OpenPGP key interfaces use
/// (`side: ours`, as loaded), a page at a time with counts over all of them, and when the engine
/// checks next by itself. `q` searches the resource, host, subject and issuer.
#[utoipa::path(
    get, path = "/certificates", tag = "reports", operation_id = "list_certificates",
    params(super::page::Search, CertificatesParams),
    responses((status = 200, body = CertificatesOverview), (status = 400, body = super::ErrorBody))
)]
async fn list(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
    Query(filter): Query<CertificatesParams>,
) -> ApiResult<CertificatesOverview> {
    let side = match filter.side.as_deref() {
        None | Some("") => None,
        Some(s @ ("remote" | "ours")) => Some(s),
        Some(other) => return Err(ApiError::bad_request(format!("`side` is `remote` or `ours` (got `{other}`)"))),
    };
    let warn_days = engine
        .alerts
        .as_ref()
        .map(|a| a.settings.certificates.warn_days())
        .unwrap_or_else(|| CertificateSettings::default().warn_days());
    let seen = engine.store.certificates().await?;
    let now = Utc::now();
    let alert_ids: std::collections::HashMap<String, i32> = if engine.alerts.is_some() {
        engine.store.alerts().await?.into_iter().filter(|r| r.key.starts_with("cert:")).map(|r| (r.key, r.id)).collect()
    } else {
        Default::default()
    };
    let mut certificates: Vec<CertificateInfo> = engine
        .certificates()
        .iter()
        .map(|t| {
            let ours = crate::certificates::our_row(t, &engine.tls, now);
            let row = ours.as_ref().or_else(|| {
                seen.iter().find(|c| c.resource == t.resource && c.host == t.host && c.port == i32::from(t.port))
            });
            let ends = row.and_then(|r| r.chain_min_not_after);
            let stage = ends.and_then(|e| alerts::certificate_stage(e, now, &warn_days));
            let pgp = row.is_some_and(|r| r.issuer.as_deref() == Some(crate::certificates::PGP_ISSUER));
            let state = match (ends, stage) {
                (None, _) if pgp => "ok", // never expires
                (None, _) => "unknown",
                (Some(_), Some(0)) => "expired",
                (Some(_), Some(_)) => "expiring",
                (Some(_), None) => "ok",
            };
            CertificateInfo {
                side: t.side.label().into(),
                resource: t.resource.clone(),
                host: t.host.clone(),
                port: t.port,
                presented: t.presented.clone(),
                pgp,
                state: state.into(),
                days_left: ends.map(|e| alerts::days_left(e, now)),
                stage,
                subject: row.and_then(|r| r.subject.clone()),
                issuer: row.and_then(|r| r.issuer.clone()),
                fingerprint: row.and_then(|r| r.fingerprint.clone()),
                not_before: row.and_then(|r| r.not_before),
                not_after: row.and_then(|r| r.not_after),
                chain_not_after: ends,
                chain_earliest: row.and_then(|r| r.chain_min_subject.clone()),
                trusted: row.and_then(|r| r.trusted),
                error: row.and_then(|r| r.error.clone()),
                checked_at: row.map(|r| r.checked_at),
                read_at: row.and_then(|r| r.read_at),
                alert: alert_ids.get(&t.key).copied(),
            }
        })
        .collect();
    let tally = |state: &str| certificates.iter().filter(|c| c.state == state).count();
    let (total, expired, expiring, unknown) =
        (certificates.len(), tally("expired"), tally("expiring"), tally("unknown"));
    let renew = filter.renew.unwrap_or(false);
    certificates
        .retain(|c| side.is_none_or(|s| c.side == s) && (!renew || c.state == "expired" || c.state == "expiring"));
    certificates.sort_by_cached_key(certificate_key);
    let (certificates, next_before, matched) = search.page(certificates, certificate_key, |c| {
        let mut fields = vec![c.resource.as_str(), &c.host];
        fields.extend(c.subject.as_deref());
        fields.extend(c.issuer.as_deref());
        fields
    });
    let last_scheduled = engine.store.doctor_runs(true, 1).await?.into_iter().next().map(Into::into);
    let last_run = engine.store.doctor_runs(false, 1).await?.into_iter().next().map(Into::into);
    let alerting =
        engine.alerts.as_ref().is_some_and(|a| a.settings.rule_for(alerts::Condition::Certificate).is_some());
    Ok(Json(CertificatesOverview {
        certificates,
        next_before,
        matched,
        total,
        expired,
        expiring,
        unknown,
        warn_before: warn_days.iter().map(|d| format!("{d}d")).collect(),
        schedule_seconds: engine.doctor.schedule.map(|s| s.as_secs()),
        mode: engine.doctor.mode.label().into(),
        last_scheduled,
        last_run,
        alerting,
    }))
}

/// One page of kept connection checks.
#[derive(Serialize, ToSchema)]
pub struct DoctorRunPage {
    /// Newest first.
    pub runs: Vec<DoctorRun>,
    /// Pass as `before` for the next page; absent on the last page.
    pub next_before: Option<String>,
    /// All kept (the last 30).
    pub total: usize,
}

/// The connection checks kept (the last 30), newest first, a page at a time (`limit=1`: the
/// latest). Operator.
#[utoipa::path(
    get, path = "/doctor/runs", tag = "reports", operation_id = "list_doctor_runs", params(super::page::Cursor),
    responses((status = 200, body = DoctorRunPage), (status = 403, body = super::ErrorBody))
)]
async fn runs(engine: Eng, caller: Caller, Query(cursor): Query<super::page::Cursor>) -> ApiResult<DoctorRunPage> {
    caller.require(Role::Operator)?;
    let all: Vec<DoctorRun> =
        engine.store.doctor_runs(false, ductus_store::DOCTOR_RUNS_KEPT).await?.into_iter().map(Into::into).collect();
    let total = all.len();
    let (runs, next_before) = cursor.page(all, |r| super::page::descending(r.id.max(0) as u64));
    Ok(Json(DoctorRunPage { runs, next_before, total }))
}

/// One kept connection check's report, as `POST /doctor` returned it. Operator.
#[utoipa::path(
    get, path = "/doctor/runs/{id}", tag = "reports", operation_id = "get_doctor_run",
    params(("id" = i64, Path, description = "The run's id")),
    responses((status = 200, body = crate::doctor::Report), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn run(engine: Eng, caller: Caller, Path(id): Path<i64>) -> Result<Json<serde_json::Value>, ApiError> {
    caller.require(Role::Operator)?;
    let report = engine.store.doctor_report(id).await?;
    report.map(Json).ok_or_else(|| ApiError::not_found(format!("no connection check {id} (the last 30 are kept)")))
}
