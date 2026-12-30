//! API keys Admin API: owner or admin; a new key also needs a login under 15 minutes old (A9).
//! Revoking does not, so that a leaked key stops at once.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use commerce::api_keys::{self, ApiKeyList, CreatedApiKey, NewApiKey};
use commerce::tenancy::Role;
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{IdParam, TenantHeader, in_tx, parse_json, path_id};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_api_keys, create_api_key))
        .routes(routes!(revoke_api_key))
}

/// The keys that work, never the keys themselves.
#[utoipa::path(
    get,
    path = "/admin/v1/api-keys",
    tag = "api-keys",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = ApiKeyList),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_api_keys(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<ApiKeyList>, Error> {
    staff.require(Role::Admin)?;
    Ok(Json(in_tx(&s, staff.tenant_id, api_keys::list).await?))
}

/// Creates a key. The key itself is in this response only. At most 20 keys work at a time.
#[utoipa::path(
    post,
    path = "/admin/v1/api-keys",
    tag = "api-keys",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewApiKey,
    responses(
        (status = 201, body = CreatedApiKey),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "too_many_api_keys", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_api_key(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let input: NewApiKey = parse_json(&body)?;
    let created = in_tx(&s, staff.tenant_id, async |tx| {
        api_keys::create(tx, &staff.user.user_id, &input).await
    })
    .await?;
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    Ok((StatusCode::CREATED, no_store, Json(created)).into_response())
}

/// Revokes a key: its next request is refused.
#[utoipa::path(
    delete,
    path = "/admin/v1/api-keys/{id}",
    tag = "api-keys",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Revoked"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn revoke_api_key(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(path)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        api_keys::revoke(tx, &staff.user.user_id, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
