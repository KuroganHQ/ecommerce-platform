//! Storefront Admin API: redirects (spec §7.5, §9.5) and the public storefront token (§5.5).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use commerce::checkout_access::{self, ShopOrigin};
use commerce::redirects::{self, Redirect, RedirectInput, RedirectPage};
use commerce::tenancy::{self, CheckoutMode, CheckoutOrigin, Role};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, Paging, TenantHeader, create_idempotent, in_tx, parse_json,
    path_id, query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_redirects, create_redirect))
        .routes(routes!(get_redirect, update_redirect, delete_redirect))
        .routes(routes!(get_token))
        .routes(routes!(rotate_token))
        .routes(routes!(list_checkout_origins))
        .routes(routes!(record_origin_history))
        .routes(routes!(switch_checkout_mode))
}

/// Redirects, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/redirects",
    tag = "storefront-admin",
    security(("staff_jwt" = []), ("api_key" = ["content:read"])),
    params(TenantHeader, Paging),
    responses((status = 200, body = RedirectPage))
)]
async fn list_redirects(
    caller: Caller,
    State(s): State<AppState>,
    query: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<RedirectPage>, Error> {
    let q = query_params(query)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            redirects::list(tx, q.cursor, q.limit.unwrap_or(50)).await
        })
        .await?,
    ))
}

/// Creates a redirect from a path to another path on the same shop (301 by default).
/// Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/redirects",
    tag = "storefront-admin",
    security(("staff_jwt" = []), ("api_key" = ["content:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = RedirectInput,
    responses(
        (status = 201, body = Redirect),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_redirect(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: RedirectInput = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/redirects",
        &input,
        async |tx| redirects::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/redirects/{id}",
    tag = "storefront-admin",
    security(("staff_jwt" = []), ("api_key" = ["content:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Redirect),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_redirect(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Redirect>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            redirects::get(tx, id).await
        })
        .await?,
    ))
}

#[utoipa::path(
    put,
    path = "/admin/v1/redirects/{id}",
    tag = "storefront-admin",
    security(("staff_jwt" = []), ("api_key" = ["content:write"])),
    params(TenantHeader, IdParam),
    request_body = RedirectInput,
    responses(
        (status = 200, body = Redirect),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_redirect(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Redirect>, Error> {
    let id = path_id(id)?;
    let input: RedirectInput = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            redirects::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/admin/v1/redirects/{id}",
    tag = "storefront-admin",
    security(("staff_jwt" = []), ("api_key" = ["content:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_redirect(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        redirects::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct StorefrontToken {
    /// Public storefront token of the tenant (the edge sends it; it grants only public reads
    /// and cart operations of this tenant).
    pub token: String,
}

/// The current storefront token (owner/admin).
#[utoipa::path(
    get,
    path = "/admin/v1/storefront-token",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = StorefrontToken))
)]
async fn get_token(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<StorefrontToken>, Error> {
    staff.require(Role::Admin)?;
    let token = in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::storefront_token(tx).await
    })
    .await?;
    Ok(Json(StorefrontToken { token }))
}

/// Issues a new storefront token (owner/admin, login at most 15 minutes old). The previous
/// token keeps working for 5 minutes while the edge picks up the new one.
#[utoipa::path(
    post,
    path = "/admin/v1/storefront-token/rotate",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = StorefrontToken),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn rotate_token(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<StorefrontToken>, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let actor = &staff.user.user_id;
    let token = in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::rotate_storefront_token(tx, actor).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(Json(StorefrontToken { token }))
}

#[derive(Serialize, ToSchema)]
pub struct CheckoutOriginList {
    pub items: Vec<CheckoutOrigin>,
    /// Whether the platform runs same-origin checkouts; without it the switch to one answers
    /// `409 checkout_not_ready`.
    pub same_origin_ready: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OriginHistoryInput {
    /// The exact origin as browsers serialize it (`https://shop.example`).
    pub origin: String,
    /// The full-history attestation version the merchant accepted: required for a custom
    /// domain, refused for a platform hostname.
    #[serde(default)]
    pub attestation_version: Option<i32>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckoutModeInput {
    /// The exact origin as browsers serialize it (`https://shop.example`).
    pub origin: String,
    pub mode: CheckoutMode,
}

fn shop_origin(s: &str) -> Result<ShopOrigin, Error> {
    ShopOrigin::parse(s).ok_or_else(|| Error::Validation {
        code: "invalid_origin",
        detail: "origin must be an exact browser origin such as https://shop.example".into(),
    })
}

/// The checkout policy of each exact origin of the shop (owner/admin).
#[utoipa::path(
    get,
    path = "/admin/v1/checkout-origins",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = CheckoutOriginList),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_checkout_origins(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<CheckoutOriginList>, Error> {
    staff.require(Role::Admin)?;
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::checkout_origins(tx).await
    })
    .await?;
    Ok(Json(CheckoutOriginList {
        items,
        same_origin_ready: s.same_origin_ready,
    }))
}

/// Records the origin's full history (owner, login at most 15 minutes old): the platform claim
/// of a platform hostname, or the merchant's attestation for a custom domain. Changes no mode.
#[utoipa::path(
    post,
    path = "/admin/v1/checkout-origins/history",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = OriginHistoryInput,
    responses(
        (status = 200, body = CheckoutOrigin),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "origin_history_unknown, platform_hostname", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "attestation_required, unsupported_attestation_version", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn record_origin_history(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<CheckoutOrigin>, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let input: OriginHistoryInput = parse_json(&body)?;
    let origin = shop_origin(&input.origin)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            tenancy::record_origin_history(tx, actor, &origin, input.attestation_version).await
        })
        .await?,
    ))
}

/// Switches one exact origin between isolated and same-origin checkout (owner, login at most
/// 15 minutes old), audited. Revokes every open checkout, link grant, identify and placement
/// state of the shop, aliases included, and purges the edge's caches of the shop. Same-origin
/// needs a known history and the platform's readiness; switching back to isolated needs
/// neither. The current mode is a no-op.
#[utoipa::path(
    post,
    path = "/admin/v1/checkout-origins/mode",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = CheckoutModeInput,
    responses(
        (status = 200, body = CheckoutOrigin),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "origin_history_unknown, checkout_not_ready", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn switch_checkout_mode(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<CheckoutOrigin>, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let input: CheckoutModeInput = parse_json(&body)?;
    let origin = shop_origin(&input.origin)?;
    if input.mode == CheckoutMode::SameOrigin && !s.same_origin_ready {
        return Err(Error::Conflict {
            code: "checkout_not_ready",
            detail: "the platform is not ready for same-origin checkout".into(),
        });
    }
    let actor = &staff.user.user_id;
    let (switched, view) = in_tx(&s, staff.tenant_id, async |tx| {
        let switched = checkout_access::switch_mode(tx, actor, &origin, input.mode).await?;
        Ok((switched, tenancy::checkout_origin(tx, &origin).await?))
    })
    .await?;
    if switched {
        s.edge.tenant(staff.tenant_id).await;
    }
    Ok(Json(view))
}
