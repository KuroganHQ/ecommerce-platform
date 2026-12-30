//! Promotions Admin API (spec §8.3, §10.2): sales (automatic discounts, recorded in the price
//! intervals incl. future schedules) and coupons. Staff role and up.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use commerce::promotions::coupons::export::CouponExport;
use commerce::promotions::coupons::{self, Coupon, CouponFilter, CouponInput, CouponPage};
use commerce::promotions::sales::export::SaleExport;
use commerce::promotions::sales::{self, Sale, SaleFilter, SaleInput, SalePage};
use commerce::tenancy::Role;
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, Paging, TenantHeader, create_idempotent, csv_file, filter_params,
    in_tx, parse_json, path_id, query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_sales, create_sale))
        .routes(routes!(export_sales))
        .routes(routes!(get_sale, update_sale, delete_sale))
        .routes(routes!(list_coupons, create_coupon))
        .routes(routes!(export_coupons))
        .routes(routes!(get_coupon, update_coupon, delete_coupon))
}

// ---------------------------------------------------------------------------------------
// Sales

/// Sales, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/sales",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:read"])),
    params(TenantHeader, SaleFilter, Paging),
    responses(
        (status = 200, body = SalePage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_sales(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<SalePage>, Error> {
    let filter: SaleFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            sales::list(tx, &filter, paging.cursor, paging.limit).await
        })
        .await?,
    ))
}

/// Every sale the filter matches as a CSV file (UTF-8), in the words of the admin in
/// `locale`. `Content-Disposition` names the file.
/// Owner or admin; audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/sales/export",
    tag = "promotions",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = SaleExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_sales(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let request: SaleExport = parse_json(&body)?;
    let file = sales::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = sales::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// Creates a sale, optionally scheduled in the future. The price timelines of the targeted
/// variants get the scheduled start and end. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/sales",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = SaleInput,
    responses(
        (status = 201, body = Sale),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_sale(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: SaleInput = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/sales",
        &input,
        async |tx| sales::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/sales/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Sale),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_sale(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Sale>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| sales::get(tx, id).await).await?,
    ))
}

/// Replaces a sale. A running sale keeps its start and discount (`422 sale_started`).
#[utoipa::path(
    put,
    path = "/admin/v1/sales/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdParam),
    request_body = SaleInput,
    responses(
        (status = 200, body = Sale),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_sale(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Sale>, Error> {
    let id = path_id(id)?;
    let input: SaleInput = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            sales::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Deletes a sale; a running one ends now (its past price intervals remain as history).
#[utoipa::path(
    delete,
    path = "/admin/v1/sales/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_sale(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        sales::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Coupons

/// Coupons, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/coupons",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:read"])),
    params(TenantHeader, CouponFilter, Paging),
    responses(
        (status = 200, body = CouponPage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_coupons(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<CouponPage>, Error> {
    let filter: CouponFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            coupons::list(tx, &filter, paging.cursor, paging.limit).await
        })
        .await?,
    ))
}

/// Every coupon the filter matches as a CSV file (UTF-8), in the words of the admin in
/// `locale`. `Content-Disposition` names the file.
/// Owner or admin; audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/coupons/export",
    tag = "promotions",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = CouponExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_coupons(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let request: CouponExport = parse_json(&body)?;
    let file = coupons::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = coupons::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// Creates a coupon. `published` coupons count as price reductions for the Omnibus
/// reference. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/coupons",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = CouponInput,
    responses(
        (status = 201, body = Coupon),
        (status = 409, body = platform::Problem, content_type = "application/problem+json",
         description = "`code_taken`"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_coupon(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: CouponInput = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/coupons",
        &input,
        async |tx| coupons::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/coupons/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Coupon),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_coupon(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Coupon>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| coupons::get(tx, id).await).await?,
    ))
}

/// Replaces a coupon. A started published coupon only accepts a new end and limits
/// (`409 coupon_started`).
#[utoipa::path(
    put,
    path = "/admin/v1/coupons/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdParam),
    request_body = CouponInput,
    responses(
        (status = 200, body = Coupon),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_coupon(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Coupon>, Error> {
    let id = path_id(id)?;
    let input: CouponInput = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            coupons::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Deletes an unused coupon (`409 coupon_in_use` once redeemed or advertised).
#[utoipa::path(
    delete,
    path = "/admin/v1/coupons/{id}",
    tag = "promotions",
    security(("staff_jwt" = []), ("api_key" = ["discounts:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_coupon(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        coupons::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
