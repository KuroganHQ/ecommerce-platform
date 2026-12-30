//! Inventory Admin API (spec §8.3, A13): stock levels, settings, manual adjustments and the
//! movement ledger. Staff role and up. Reservations/commits come from orders (WP10+).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use commerce::inventory::export::LevelExport;
use commerce::inventory::{
    self, Adjustment, Level, LevelFilter, LevelPage, LevelSettings, MovementPage,
};
use commerce::tenancy::Role;
use platform::Error;
use serde::Serialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdempotencyHeader, Paging, TenantHeader, create_idempotent, csv_file, filter_params,
    idempotency_key, in_tx, parse_json, query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_levels))
        .routes(routes!(export_levels))
        .routes(routes!(update_settings))
        .routes(routes!(adjust))
        .routes(routes!(list_movements))
}

/// Stock of every variant (defaults where nothing was recorded yet), by variant id.
#[utoipa::path(
    get,
    path = "/admin/v1/inventory",
    tag = "inventory",
    security(("staff_jwt" = []), ("api_key" = ["inventory:read"])),
    params(TenantHeader, LevelFilter, Paging),
    responses(
        (status = 200, body = LevelPage),
        (status = 400, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_levels(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<LevelPage>, Error> {
    let filter: LevelFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            inventory::list(tx, &filter, paging.cursor, paging.limit.unwrap_or(50)).await
        })
        .await?,
    ))
}

/// Every variant the filter matches, or the given ones, as a CSV file (UTF-8), one row per variant,
/// in the words of the admin in `locale`. `Content-Disposition` names the file. Owner or admin;
/// audited. More than 50 000 rows are refused with `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/inventory/export",
    tag = "inventory",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = LevelExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_levels(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let request: LevelExport = parse_json(&body)?;
    let file = inventory::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = inventory::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// `{variant_id}` path parameter (documentation only).
#[derive(IntoParams)]
#[into_params(parameter_in = Path)]
#[allow(dead_code)]
struct VariantPath {
    variant_id: Uuid,
}

fn variant_id(path: Result<Path<Uuid>, PathRejection>) -> Result<Uuid, Error> {
    path.map(|Path(id)| id).map_err(|_| Error::NotFound)
}

/// Whether the variant's stock is tracked and may be sold below zero.
#[utoipa::path(
    put,
    path = "/admin/v1/inventory/{variant_id}",
    tag = "inventory",
    security(("staff_jwt" = []), ("api_key" = ["inventory:write"])),
    params(TenantHeader, VariantPath),
    request_body = LevelSettings,
    responses(
        (status = 200, body = Level),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json",
         description = "`below_reserved`: stock is oversold"),
    )
)]
async fn update_settings(
    caller: Caller,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Level>, Error> {
    let id = variant_id(path)?;
    let input: LevelSettings = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            inventory::update_settings(tx, actor, id, &input).await
        })
        .await?,
    ))
}

#[derive(Serialize, ToSchema)]
pub struct AdjustmentResult {
    pub level: Level,
    /// False when this `Idempotency-Key` was already applied (or the change was zero).
    pub applied: bool,
}

/// A manual stock correction: `delta` units, or the counted `on_hand`. Honors
/// `Idempotency-Key` (A12): a retry replays the first response and the key is also the
/// movement's identity, so a correction is never applied twice.
#[utoipa::path(
    post,
    path = "/admin/v1/inventory/{variant_id}/adjustments",
    tag = "inventory",
    security(("staff_jwt" = []), ("api_key" = ["inventory:write"])),
    params(TenantHeader, VariantPath, IdempotencyHeader),
    request_body = Adjustment,
    responses(
        (status = 201, body = AdjustmentResult),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json",
         description = "`below_reserved`, `idempotency_conflict`"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn adjust(
    caller: Caller,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let id = variant_id(path)?;
    let input: Adjustment = parse_json(&body)?;
    let ref_id = idempotency_key(&headers)?.unwrap_or_else(|| commerce::id::new_id().to_string());
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/inventory/adjustments",
        &(id, &input),
        async |tx| {
            let moved = inventory::adjust(tx, &actor, id, &ref_id, &input).await?;
            Ok(AdjustmentResult {
                level: moved.level,
                applied: moved.applied,
            })
        },
    )
    .await
}

/// The variant's stock movements, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/inventory/{variant_id}/movements",
    tag = "inventory",
    security(("staff_jwt" = []), ("api_key" = ["inventory:read"])),
    params(TenantHeader, VariantPath, Paging),
    responses(
        (status = 200, body = MovementPage),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_movements(
    caller: Caller,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<MovementPage>, Error> {
    let id = variant_id(path)?;
    let q = query_params(query)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            inventory::movements(tx, id, q.cursor, q.limit.unwrap_or(50)).await
        })
        .await?,
    ))
}
