//! Checkout settings and orders in the Admin API (spec §8.3, §10.4-10.6): shipping methods
//! per market, payment methods per market (payment settings: admin role and a fresh login,
//! A9), and the read-only order list and detail (order management is WP12).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::Utc;
use commerce::customers::export::CustomerExport;
use commerce::customers::{self, CustomerFilter};
use commerce::dispatch::{self, DispatchCalendar};
use commerce::orders::export::{self, OrderExport};
use commerce::orders::{self, AdminOrder, AdminOrderPage, OrderFilter};
use commerce::payments::{self, MethodKind, PaymentMethod, PaymentMethodInput};
use commerce::shipping::{self, CounterRecording, ShippingMethod, ShippingMethodInput};
use commerce::tenancy::Role;
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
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
        .routes(routes!(list_shipping, create_shipping))
        .routes(routes!(get_shipping, update_shipping, delete_shipping))
        .routes(routes!(get_dispatch_calendar, put_dispatch_calendar))
        .routes(routes!(list_payment_methods))
        .routes(routes!(configure_payment_method))
        .routes(routes!(list_orders))
        .routes(routes!(export_orders))
        .routes(routes!(list_customers))
        .routes(routes!(export_customers))
        .routes(routes!(get_customer))
        .routes(routes!(get_order))
}

// ---------------------------------------------------------------------------------------
// Shipping methods

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MarketQuery {
    /// Only this market's methods.
    pub market_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct ShippingMethodList {
    pub items: Vec<ShippingMethod>,
    /// Where this shop must record payments it takes at its own counter; null when no such duty is
    /// known for its country.
    pub counter_recording: Option<CounterRecording>,
}

#[utoipa::path(
    get,
    path = "/admin/v1/shipping-methods",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, MarketQuery),
    responses((status = 200, body = ShippingMethodList))
)]
async fn list_shipping(
    caller: Caller,
    State(s): State<AppState>,
    query: Result<Query<MarketQuery>, QueryRejection>,
) -> Result<Json<ShippingMethodList>, Error> {
    let q = query_params(query)?;
    let list = in_tx(&s, caller.tenant_id, async |tx| {
        Ok(ShippingMethodList {
            items: shipping::list(tx, q.market_id).await?,
            counter_recording: shipping::counter_recording(tx).await?,
        })
    })
    .await?;
    Ok(Json(list))
}

/// Creates a shipping method (admin). Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/shipping-methods",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = ShippingMethodInput,
    responses(
        (status = 201, body = ShippingMethod),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_shipping(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let input: ShippingMethodInput = parse_json(&body)?;
    let actor = staff.user.user_id.clone();
    create_idempotent(
        &s,
        staff.tenant_id,
        &headers,
        "POST /admin/v1/shipping-methods",
        &input,
        async |tx| shipping::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/shipping-methods/{id}",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = ShippingMethod),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_shipping(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ShippingMethod>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| shipping::get(tx, id).await).await?,
    ))
}

/// Replaces a shipping method (admin). The market cannot change.
#[utoipa::path(
    put,
    path = "/admin/v1/shipping-methods/{id}",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = ShippingMethodInput,
    responses(
        (status = 200, body = ShippingMethod),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_shipping(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<ShippingMethod>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: ShippingMethodInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            shipping::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Deletes a shipping method (admin). Orders keep their snapshot of it.
#[utoipa::path(
    delete,
    path = "/admin/v1/shipping-methods/{id}",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_shipping(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        shipping::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// When the shop hands parcels over; every promised delivery date counts from it. A shop that
/// never saved one gets the default: Monday to Friday, no cut-off hour, never closed.
#[utoipa::path(
    get,
    path = "/admin/v1/dispatch-calendar",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = DispatchCalendar))
)]
async fn get_dispatch_calendar(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<DispatchCalendar>, Error> {
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| dispatch::get(tx).await).await?,
    ))
}

/// Replaces the dispatch calendar (admin). Past closing days are dropped.
#[utoipa::path(
    put,
    path = "/admin/v1/dispatch-calendar",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = DispatchCalendar,
    responses(
        (status = 200, body = DispatchCalendar),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_dispatch_calendar(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<DispatchCalendar>, Error> {
    staff.require(Role::Admin)?;
    let input: DispatchCalendar = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            dispatch::put(tx, actor, input, Utc::now()).await
        })
        .await?,
    ))
}

// ---------------------------------------------------------------------------------------
// Payment methods

#[derive(Serialize, ToSchema)]
pub struct PaymentMethodList {
    pub items: Vec<PaymentMethod>,
}

/// Every payment method kind of a market with its configuration and whether the platform
/// can take payments with it yet (`available`: Stripe and bank transfer arrive with WP11).
#[utoipa::path(
    get,
    path = "/admin/v1/markets/{id}/payment-methods",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses((status = 200, body = PaymentMethodList))
)]
async fn list_payment_methods(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<PaymentMethodList>, Error> {
    let market = path_id(id)?;
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        payments::methods(tx, &s.checkout.payments, market).await
    })
    .await?;
    Ok(Json(PaymentMethodList { items }))
}

/// Configures a payment method of a market (payment settings: admin role and a login within
/// the last 15 minutes, else `401 reauth_required`, A9).
#[utoipa::path(
    put,
    path = "/admin/v1/markets/{id}/payment-methods/{kind}",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, ("kind" = MethodKind, Path)),
    request_body = PaymentMethodInput,
    responses(
        (status = 200, body = PaymentMethod),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn configure_payment_method(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<(Uuid, MethodKind)>, PathRejection>,
    body: Bytes,
) -> Result<Json<PaymentMethod>, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let Path((market, kind)) = path.map_err(|_| Error::NotFound)?;
    let input: PaymentMethodInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            payments::configure(tx, actor, &s.checkout.payments, market, kind, &input).await
        })
        .await?,
    ))
}

// ---------------------------------------------------------------------------------------
// Orders (read-only in WP10)

/// Orders, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/orders",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, OrderFilter, Paging),
    responses(
        (status = 200, body = AdminOrderPage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_orders(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<AdminOrderPage>, Error> {
    let filter: OrderFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            let (items, next_cursor) =
                orders::admin_list(tx, &filter, paging.cursor, paging.limit.unwrap_or(50)).await?;
            Ok(AdminOrderPage {
                items,
                next_cursor,
                total: match paging.cursor {
                    None => Some(orders::count(tx, &filter).await?.0),
                    Some(_) => None,
                },
            })
        })
        .await?,
    ))
}

/// Every order the filter matches, or the given ones, as a CSV file (UTF-8), one row per order,
/// in the words of the admin in `locale`. `Content-Disposition` names the file.
/// Owner or admin, signed in within the last 15 minutes (A9); audited. More than 50 000 orders
/// are refused with `422 too_many_orders`.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/export",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = OrderExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_orders(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let request: OrderExport = parse_json(&body)?;
    let file = export::file_name(request.locale);
    let csv = export::export(&s.db, staff.tenant_id, &staff.user.user_id, &request).await?;
    csv_file(&file, csv)
}

/// Customer accounts, newest first (read-only; the orders list filters by `customer_id` for a
/// customer's orders).
#[utoipa::path(
    get,
    path = "/admin/v1/customers",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["customers:read"])),
    params(TenantHeader, CustomerFilter, Paging),
    responses(
        (status = 200, body = customers::CustomerPage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_customers(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<customers::CustomerPage>, Error> {
    let filter: CustomerFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            customers::list(tx, &filter, paging.cursor, paging.limit).await
        })
        .await?,
    ))
}

/// Every customer account the filter matches as a CSV file (UTF-8), one row per customer, in the
/// words of the admin in `locale`. `Content-Disposition` names the file. Owner or admin, signed in
/// within the last 15 minutes (A9); audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/customers/export",
    tag = "checkout",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = CustomerExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_customers(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let request: CustomerExport = parse_json(&body)?;
    let file = customers::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = customers::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// One customer account: who they are, how to reach them, what they ordered and spent.
#[utoipa::path(
    get,
    path = "/admin/v1/customers/{id}",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["customers:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = customers::CustomerDetail),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_customer(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<customers::CustomerDetail>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            customers::detail(tx, id).await
        })
        .await?,
    ))
}

/// An order with its lines, totals, addresses, payment attempts and timeline.
#[utoipa::path(
    get,
    path = "/admin/v1/orders/{id}",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = AdminOrder),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_order(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<AdminOrder>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            orders::admin_detail(tx, id).await
        })
        .await?,
    ))
}
