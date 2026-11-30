//! API tokens: list, create, revoke. Admin only (users make their own under `/me/tokens`). The
//! first admin is made on the server with `ductus user create`, or a first token with
//! `ductus token create`, which need the database, not the API.

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use axum::Json;
use axum::extract::Path;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use ductus_store::{Role, Token};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(list, create)).routes(routes!(revoke))
}

#[derive(Serialize, ToSchema)]
pub struct TokenInfo {
    pub name: String,
    /// `viewer`, `operator` or `admin`.
    pub role: &'static str,
    /// `payloads`, `audit` (admins' tokens have all).
    pub permissions: Vec<String>,
    /// The user it belongs to; none for a service token made by an admin.
    pub owner: Option<String>,
    pub created_at: DateTime<Utc>,
    /// To the minute.
    pub last_used_at: Option<DateTime<Utc>>,
}

impl From<Token> for TokenInfo {
    fn from(t: Token) -> Self {
        Self {
            name: t.name,
            role: t.role.label(),
            permissions: t.permissions,
            owner: t.owner,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
        }
    }
}

/// One page of tokens.
#[derive(Serialize, ToSchema)]
pub struct TokenPage {
    /// By name.
    pub tokens: Vec<TokenInfo>,
    /// Pass as `before` for the next page; absent on the last page.
    pub next_before: Option<String>,
    /// How many match `q`, on every page.
    pub matched: usize,
    /// Every live token listed here, whatever `q`.
    pub total: usize,
}

/// A page of `tokens`, by name (a user's are `<username>/<name>`), searched in name, owner, role
/// and permissions.
pub fn token_page(tokens: Vec<Token>, search: &super::page::Search) -> TokenPage {
    let mut all: Vec<TokenInfo> = tokens.into_iter().map(Into::into).collect();
    // A name is unique among live tokens; the owner keeps the key unique if that ever changes.
    let key = |t: &TokenInfo| format!("{}\0{}", t.name, t.owner.as_deref().unwrap_or_default());
    all.sort_by_cached_key(key);
    let total = all.len();
    let (tokens, next_before, matched) = search.page(all, key, |t| {
        let mut fields = vec![t.name.as_str(), t.role];
        fields.extend(t.owner.as_deref());
        fields.extend(t.permissions.iter().map(String::as_str));
        fields
    });
    TokenPage { tokens, next_before, matched, total }
}

/// Live tokens, everyone's (never their secrets), by name, a page at a time. Admin.
#[utoipa::path(
    get, path = "/tokens", tag = "tokens", operation_id = "list_tokens", params(super::page::Search),
    responses((status = 200, body = TokenPage), (status = 403, body = super::ErrorBody))
)]
async fn list(
    engine: Eng,
    caller: Caller,
    axum::extract::Query(search): axum::extract::Query<super::page::Search>,
) -> ApiResult<TokenPage> {
    caller.require(Role::Admin)?;
    Ok(Json(token_page(engine.store.tokens(false, None).await?, &search)))
}

#[derive(Deserialize, ToSchema)]
pub struct NewToken {
    /// Who or what uses it, e.g. `ci` or `monitoring`.
    pub name: String,
    /// `viewer` (default), `operator` or `admin`.
    pub role: Option<String>,
    /// `payloads` and/or `audit`. None by default: a token can't read message payloads unless
    /// it is given the permission.
    pub permissions: Option<Vec<String>>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedToken {
    pub token: TokenInfo,
    /// The token itself: shown this once, never stored (only its hash is).
    pub secret: String,
}

pub fn role_of(text: Option<&str>) -> Result<Role, ApiError> {
    match text {
        None => Ok(Role::Viewer),
        Some(r) => Role::parse(r)
            .ok_or_else(|| ApiError::bad_request(format!("unknown role `{r}` (viewer, operator or admin)"))),
    }
}

/// Create a service token (it belongs to nobody). Its secret is in this answer only. Admin.
#[utoipa::path(
    post, path = "/tokens", tag = "tokens", operation_id = "create_token", request_body = NewToken,
    responses((status = 200, body = CreatedToken), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody))
)]
async fn create(engine: Eng, caller: Caller, Json(new): Json<NewToken>) -> ApiResult<CreatedToken> {
    caller.require(Role::Admin)?;
    let role = role_of(new.role.as_deref())?;
    let permissions = new.permissions.unwrap_or_default();
    let (token, secret) = engine
        .store
        .create_token(&new.name, role, &permissions, None, &caller.audit("token.create"))
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    tracing::warn!(by = caller.name(), token = %token.name, role = role.label(), "API token created");
    Ok(Json(CreatedToken { token: token.into(), secret }))
}

/// Revoke a token: it stops working at once. Admin.
#[utoipa::path(
    delete, path = "/tokens/{name}", tag = "tokens", operation_id = "revoke_token",
    params(("name" = String, Path, description = "Token name")),
    responses((status = 204, description = "Revoked"), (status = 403, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn revoke(engine: Eng, caller: Caller, Path(name): Path<String>) -> Result<StatusCode, ApiError> {
    caller.require(Role::Admin)?;
    if !engine.store.revoke_token(&name, None, &caller.audit("token.revoke")).await? {
        return Err(ApiError::not_found(format!("no live token named `{name}`")));
    }
    tracing::warn!(by = caller.name(), token = %name, "API token revoked");
    Ok(StatusCode::NO_CONTENT)
}
