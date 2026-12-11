//! A person's second factor (1.0.2, local accounts): set up with an authenticator app (the key
//! shown as a QR code and as text, confirmed with a code from the app), ten one-time recovery
//! codes shown once, new ones on request, removed by its owner (where `auth.second_factor` is
//! `optional`) or reset by an admin. The sign-in that asks for the code is `session.rs`'s.
//!
//! Changing it needs the current password as well as the session, so a browser left signed in
//! can't be used to put someone else's phone on the account.

use super::users::current_password_is;
use super::{ApiError, ApiResult, Caller, Eng, MustChange, Shared};
use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use ductus_core::settings::SecondFactor;
use ductus_core::totp;
use ductus_store::Role;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new()
        .routes(routes!(status, start, remove))
        .routes(routes!(confirm))
        .routes(routes!(recovery_codes))
        .routes(routes!(reset))
}

/// Where your second factor stands.
#[derive(Serialize, ToSchema)]
pub struct SecondFactorStatus {
    /// When you set it up; absent: you have none.
    pub enabled_at: Option<DateTime<Utc>>,
    /// Recovery codes you haven't used yet (each works once).
    pub recovery_codes_left: i32,
    /// This engine requires one (`auth.second_factor: required`): it can't be removed, only reset
    /// by an admin.
    pub required: bool,
    /// Whether this account can have one: local accounts only (a directory account uses its
    /// directory's controls).
    pub local: bool,
    /// Why one can't be set up here now, if it can't (the engine has no `DUCTUS_SECRET_KEY`).
    pub unavailable: Option<String>,
}

/// Your current password, asked again before a change to how you sign in.
#[derive(Deserialize, ToSchema)]
pub struct PasswordCheck {
    pub password: String,
}

/// A new key for your authenticator app, until a code from it confirms it.
#[derive(Serialize, ToSchema)]
pub struct Enrolment {
    /// The key as text, in groups of four, for an app that can't scan (type it in as a
    /// time-based key).
    pub key: String,
    /// The `otpauth://` link the QR code holds (opens the app on a phone).
    pub uri: String,
    /// The QR code to scan, as an SVG image.
    pub qr_svg: String,
}

/// A code from the app.
#[derive(Deserialize, ToSchema)]
pub struct CodeCheck {
    /// The 6 digits the app shows now.
    pub code: String,
}

/// Recovery codes, shown this once: each signs in once in place of a code from the app.
#[derive(Serialize, ToSchema)]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}

fn local_only(user: &ductus_store::User) -> Result<(), ApiError> {
    if user.source != "local" {
        return Err(ApiError::bad_request(
            "you sign in with your directory account: a second factor for it is the directory's to give (ask whoever runs it)",
        ));
    }
    Ok(())
}

async fn password_again(engine: &Shared, id: i32, password: &str) -> Result<(), ApiError> {
    if !current_password_is(engine, id, password).await? {
        return Err(ApiError::bad_request("the password is wrong"));
    }
    Ok(())
}

fn no_sealing_key(e: anyhow::Error) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, format!("{e:#}"))
}

/// Your second factor: whether you have one, recovery codes left, whether this engine requires
/// one. Works while setting one up is required.
#[utoipa::path(
    get, path = "/me/second-factor", tag = "me", operation_id = "get_my_second_factor",
    responses((status = 200, body = SecondFactorStatus), (status = 403, body = super::ErrorBody))
)]
async fn status(engine: Eng, MustChange(caller): MustChange) -> ApiResult<SecondFactorStatus> {
    let id = caller.user_id()?;
    let user = engine.store.user(id).await?.ok_or_else(|| ApiError::not_found("your account is gone"))?;
    let state = engine.store.second_factor(id).await?;
    Ok(Json(SecondFactorStatus {
        enabled_at: state.at,
        recovery_codes_left: if state.at.is_some() { state.recovery_left } else { 0 },
        required: engine.auth.second_factor == SecondFactor::Required,
        local: user.source == "local",
        unavailable: totp::sealing_key().err().map(|e| format!("{e:#}")),
    }))
}

/// Start setting up a second factor: a new key for your authenticator app, to scan (or type in).
/// Nothing changes until a code from the app confirms it (`POST /me/second-factor/confirm`);
/// asking again replaces the key shown. Needs your password; refused when you have one already
/// (remove it first, or an admin resets it), for a directory account, and when the engine has no
/// `DUCTUS_SECRET_KEY` (409: it keeps the key encrypted with it). Works while setting one up is
/// required.
#[utoipa::path(
    post, path = "/me/second-factor", tag = "me", operation_id = "start_my_second_factor", request_body = PasswordCheck,
    responses((status = 200, body = Enrolment), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 409, body = super::ErrorBody))
)]
async fn start(engine: Eng, MustChange(caller): MustChange, Json(body): Json<PasswordCheck>) -> ApiResult<Enrolment> {
    let id = caller.user_id()?;
    let user = engine.store.user(id).await?.ok_or_else(|| ApiError::not_found("your account is gone"))?;
    local_only(&user)?;
    password_again(&engine, id, &body.password).await?;
    if user.second_factor_at.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "you have a second factor already: to move it to another phone, remove it first (or ask an admin to reset it), then set it up again",
        ));
    }
    let sealing = totp::sealing_key().map_err(no_sealing_key)?;
    let key = totp::new_key();
    let sealed = totp::seal(&sealing, id, &key)?;
    engine.store.start_second_factor(id, &sealed).await.map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let uri = totp::uri(&engine.environment, &user.username, &key);
    let qr_svg = qrcode::QrCode::new(uri.as_bytes())
        .map_err(|e| anyhow::anyhow!("making the QR code: {e}"))?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build();
    Ok(Json(Enrolment { key: totp::grouped(&key), uri, qr_svg }))
}

/// Finish setting up a second factor with the code the app shows now: it is on from your next
/// sign-in, and the answer has ten recovery codes, shown this once (keep them somewhere apart
/// from the phone). Your sessions stay. Works while setting one up is required.
#[utoipa::path(
    post, path = "/me/second-factor/confirm", tag = "me", operation_id = "confirm_my_second_factor", request_body = CodeCheck,
    responses((status = 200, body = RecoveryCodes), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 409, body = super::ErrorBody))
)]
async fn confirm(engine: Eng, MustChange(caller): MustChange, Json(body): Json<CodeCheck>) -> ApiResult<RecoveryCodes> {
    let id = caller.user_id()?;
    let state = engine.store.second_factor(id).await?;
    let Some(pending) = state.pending else {
        return Err(ApiError::bad_request("nothing to confirm: start setting up a second factor first"));
    };
    let sealing = totp::sealing_key().map_err(no_sealing_key)?;
    let key = totp::open(&sealing, id, &pending).map_err(no_sealing_key)?;
    let Some(step) = totp::check(&key, &body.code, Utc::now().timestamp()) else {
        return Err(ApiError::bad_request(
            "that isn't the code the app shows now: type the 6 digits it shows (if it keeps failing, check the phone sets its time automatically)",
        ));
    };
    let (codes, kept) = totp::new_recovery_codes();
    let audit = caller.audit("second_factor.enrol");
    if !engine.store.confirm_second_factor(id, &pending, step, &kept, &audit).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "setting up was started again elsewhere (another browser): scan the newest key, or start again here",
        ));
    }
    tracing::info!(user = caller.name(), "second factor set up");
    Ok(Json(RecoveryCodes { codes }))
}

/// New recovery codes in place of the ones you have (which stop working), shown this once. Needs
/// your password.
#[utoipa::path(
    post, path = "/me/second-factor/recovery-codes", tag = "me", operation_id = "new_my_recovery_codes", request_body = PasswordCheck,
    responses((status = 200, body = RecoveryCodes), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn recovery_codes(engine: Eng, caller: Caller, Json(body): Json<PasswordCheck>) -> ApiResult<RecoveryCodes> {
    let id = caller.user_id()?;
    password_again(&engine, id, &body.password).await?;
    let (codes, kept) = totp::new_recovery_codes();
    if !engine.store.new_recovery_codes(id, &kept, &caller.audit("second_factor.recovery_codes")).await? {
        return Err(ApiError::not_found("you have no second factor: set one up first"));
    }
    Ok(Json(RecoveryCodes { codes }))
}

/// Remove your second factor: your next sign-in asks for the password only. Needs your password;
/// refused where the engine requires one (`auth.second_factor: required`: an admin resets it
/// instead, and you set it up again).
#[utoipa::path(
    delete, path = "/me/second-factor", tag = "me", operation_id = "remove_my_second_factor", request_body = PasswordCheck,
    responses((status = 204), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn remove(engine: Eng, caller: Caller, Json(body): Json<PasswordCheck>) -> Result<StatusCode, ApiError> {
    let id = caller.user_id()?;
    if engine.auth.second_factor == SecondFactor::Required {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this engine requires a second factor, so it can't be removed: to move it to another phone, ask an admin to reset it, then set it up again",
        ));
    }
    password_again(&engine, id, &body.password).await?;
    if !engine.store.remove_second_factor(id, &caller.audit("second_factor.remove")).await? {
        return Err(ApiError::not_found("you have no second factor"));
    }
    tracing::warn!(user = caller.name(), "second factor removed by its owner");
    Ok(StatusCode::NO_CONTENT)
}

/// Remove a person's second factor (a lost phone and no recovery codes left): their next sign-in
/// asks for the password only, and where one is required, leads them to set it up again. Their
/// sessions stay (end them with `DELETE /users/{id}/sessions` if the phone was stolen). The last
/// admin, locked out, does it on the server: `ductus user reset-second-factor`. Admin.
#[utoipa::path(
    delete, path = "/users/{id}/second-factor", tag = "users", operation_id = "reset_second_factor",
    params(("id" = i32, Path, description = "User id")),
    responses((status = 204), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn reset(engine: Eng, caller: Caller, Path(id): Path<i32>) -> Result<StatusCode, ApiError> {
    caller.require(Role::Admin)?;
    let user = engine.store.user(id).await?.ok_or_else(|| ApiError::not_found(format!("no user {id}")))?;
    if !engine.store.remove_second_factor(id, &caller.audit("user.reset_second_factor")).await? {
        return Err(ApiError::not_found(format!("`{}` has no second factor", user.username)));
    }
    tracing::warn!(by = caller.name(), user = %user.username, "second factor reset");
    Ok(StatusCode::NO_CONTENT)
}
