use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use commerce::brand::{self, Brand};
use commerce::tenancy::Role;
use platform::Error;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_brand))
        .routes(routes!(put_brand_name))
        .routes(routes!(put_brand_logo))
}

/// The shop's name and logo.
#[utoipa::path(
    get,
    path = "/admin/v1/brand",
    tag = "brand",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = Brand))
)]
async fn get_brand(staff: TenantStaff, State(s): State<AppState>) -> Result<Json<Brand>, Error> {
    Ok(Json(in_tx(&s, staff.tenant_id, brand::load).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BrandName {
    /// 1 to 200 characters.
    pub name: String,
}

/// Renames the shop. Owner or admin.
#[utoipa::path(
    put,
    path = "/admin/v1/brand/name",
    tag = "brand",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = BrandName,
    responses(
        (status = 200, body = Brand),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_name", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_brand_name(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<Brand>, Error> {
    staff.require(Role::Admin)?;
    let input: BrandName = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let saved = in_tx(&s, staff.tenant_id, async |tx| {
        brand::set_name(tx, actor, &input.name).await
    })
    .await?;
    Ok(Json(saved))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BrandLogo {
    /// A processed image asset of the shop; `null` removes the logo.
    pub logo_asset_id: Option<Uuid>,
}

/// Sets or removes the logo of the storefront, checkout and emails. Owner or admin.
#[utoipa::path(
    put,
    path = "/admin/v1/brand/logo",
    tag = "brand",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = BrandLogo,
    responses(
        (status = 200, body = Brand),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_logo", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_brand_logo(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<Brand>, Error> {
    staff.require(Role::Admin)?;
    let input: BrandLogo = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let saved = in_tx(&s, staff.tenant_id, async |tx| {
        brand::set_logo(tx, actor, input.logo_asset_id).await
    })
    .await?;
    Ok(Json(saved))
}
