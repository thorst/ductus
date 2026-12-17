//! The license (1.2.1): which build runs and what its installed license file grants
//! (`crate::licensing`), and installing one. The console's License page, and every page's banner
//! when a license is ending or has ended.

use super::{ApiError, ApiResult, Caller, Eng};
use crate::licensing::{self, LicenseStatus};
use axum::Json;
use axum::http::StatusCode;
use ductus_store::Role;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<super::Shared> {
    OpenApiRouter::new().routes(routes!(license, install_license))
}

/// The license: this build's edition, what the installed file grants, and a banner's sentence
/// when it's ending (within 30 days) or has ended. Nothing stops messages either way: a lapsed
/// license only locks changes to paid features' settings. Any signed-in caller (every page shows
/// the banner).
#[utoipa::path(get, path = "/license", tag = "license", responses((status = 200, body = LicenseStatus)))]
async fn license(engine: Eng, _caller: Caller) -> ApiResult<LicenseStatus> {
    Ok(Json(licensing::status(&engine.store).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallLicense {
    /// The license file's whole text, as received (it's JSON; its signature covers what it grants).
    file: String,
}

/// Install a license file: checked by this build, kept in the database (every engine on it reads
/// the same one), and in force at once. Refused (422, saying why) when this build doesn't accept
/// it: the community edition takes none, and a file that's damaged, not signed by Ductus or already
/// ended is refused by the official build. Admin.
#[utoipa::path(
    put, path = "/license", tag = "license", request_body = InstallLicense,
    responses((status = 200, body = LicenseStatus), (status = 422, body = super::ErrorBody))
)]
async fn install_license(engine: Eng, caller: Caller, Json(body): Json<InstallLicense>) -> ApiResult<LicenseStatus> {
    caller.require(Role::Admin)?;
    match licensing::install(&engine.store, body.file.as_bytes(), caller.by()).await? {
        Ok(status) => Ok(Json(status)),
        Err(why) => Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, why)),
    }
}
