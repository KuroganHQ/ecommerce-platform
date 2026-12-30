use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use commerce::checkout::check_point_search;
use commerce::checkout::manual::{
    self, Answers, CreatedOrder, ManualOrder, ManualOrderPreview, NewManualOrder,
};
use commerce::pickup_points::Found;
use commerce::storefront::{self, Context};
use platform::db::{TenantTx, tenant_tx};
use platform::error::PROBLEM_CONTENT_TYPE;
use platform::{Error, Problem};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdempotencyHeader, TenantHeader, create_idempotent, idempotency_key, parse_json, query_params,
};
use crate::auth::Caller;
use crate::storefront::checkout::{check_point, search_points};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(preview_order))
        .routes(routes!(find_pickup_points))
        .routes(routes!(create_order))
}

/// Why the order was not created, and what it would be now.
#[derive(Serialize, ToSchema)]
pub struct OrderRefused {
    #[serde(flatten)]
    problem: Problem,
    /// The order with today's prices and stock; missing when it cannot be priced any more
    /// and when the `Idempotency-Key` is refused.
    preview: Option<ManualOrderPreview>,
}

async fn context(s: &AppState, tx: &mut TenantTx, market: Uuid) -> Result<Context, Error> {
    storefront::context(tx, &s.public_urls, market, None, Utc::now())
        .await
        .map_err(|e| match e {
            Error::Forbidden { .. } => Error::NotFound,
            e => e,
        })
}

async fn rolled_back<T>(
    s: &AppState,
    tenant: Uuid,
    order: &ManualOrder,
    f: impl AsyncFnOnce(&mut TenantTx, &Context) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut tx = tenant_tx(&s.db, tenant).await?;
    let ctx = context(s, &mut tx, order.market_id).await?;
    let out = f(&mut tx, &ctx).await?;
    tx.rollback().await?;
    Ok(out)
}

async fn ask_carrier_and_vies(
    s: &AppState,
    tenant: Uuid,
    order: &ManualOrder,
) -> Result<Answers, Error> {
    let mut answers = Answers::default();
    if let Some(shipping) = &order.shipping {
        answers.point = check_point(s, tenant, shipping).await?;
    }
    if order
        .addresses
        .as_ref()
        .is_some_and(|a| a.company.is_some())
    {
        let number = rolled_back(s, tenant, order, async |tx, ctx| {
            manual::vat_number(tx, ctx, &s.checkout, order, &answers).await
        })
        .await?;
        if let Some(number) = number {
            let status = s.vies.check(&number).await;
            answers.vies = Some((number, status));
        }
    }
    Ok(answers)
}

async fn preview(
    s: &AppState,
    tenant: Uuid,
    order: &ManualOrder,
) -> Result<ManualOrderPreview, Error> {
    let answers = ask_carrier_and_vies(s, tenant, order).await?;
    rolled_back(s, tenant, order, async |tx, ctx| {
        manual::preview(tx, ctx, &s.checkout, order, &answers).await
    })
    .await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StaffPointSearch {
    pub market_id: Uuid,
    /// The shipping method the point is for.
    pub method_id: Uuid,
    /// ISO 3166-1 alpha-2, upper case.
    pub country: String,
    /// A town, a street, a name or a postcode; 2-60 characters.
    pub q: String,
}

/// The pickup points of a method with `has_point_list`, as a shopper finds them at checkout.
#[utoipa::path(
    get,
    path = "/admin/v1/orders/pickup-points",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, StaffPointSearch),
    responses(
        (status = 200, body = Found),
        (status = 404, description = "No such market, or it has no verified domain", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "unknown_shipping_method | no_point_list | ship_to_not_allowed | invalid_search", body = Problem, content_type = "application/problem+json"),
        (status = 503, description = "The list could not be loaded; try again", body = Problem, content_type = "application/problem+json"),
    )
)]
async fn find_pickup_points(
    caller: Caller,
    State(s): State<AppState>,
    query: Result<Query<StaffPointSearch>, QueryRejection>,
) -> Result<Json<Found>, Error> {
    let search = query_params(query)?;
    let mut tx = tenant_tx(&s.db, caller.tenant_id).await?;
    let ctx = context(&s, &mut tx, search.market_id).await?;
    let list = check_point_search(&mut tx, &ctx, search.method_id, &search.country).await?;
    tx.rollback().await?;
    search_points(&s, caller.tenant_id, list, &search.country, &search.q)
        .await
        .map(Json)
}

/// Prices an order staff are taking by phone or email, by the rules of checkout: today's
/// prices, VAT, shipping and payment methods, and what is still missing. Stores nothing.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/preview",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader),
    request_body = ManualOrder,
    responses(
        (status = 200, body = ManualOrderPreview),
        (status = 404, description = "No such market, or it has no verified domain", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "unknown_variant | unknown_customer | unknown_shipping_method | unknown_payment_method | cod_not_allowed | pickup_point_required | ship_to_not_allowed | invalid_*", body = Problem, content_type = "application/problem+json"),
    )
)]
async fn preview_order(
    caller: Caller,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<ManualOrderPreview>, Error> {
    let order: ManualOrder = parse_json(&body)?;
    preview(&s, caller.tenant_id, &order).await.map(Json)
}

/// Creates the order and emails the customer its confirmation with a way to pay. Cash on
/// delivery is confirmed at once; an unpaid order waits 7 days. Needs an `Idempotency-Key`: the
/// same request again answers the same order. A `409` about its price, stock or shipping
/// carries the order as it would be now.
#[utoipa::path(
    post,
    path = "/admin/v1/orders",
    tag = "checkout",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewManualOrder,
    responses(
        (status = 201, body = CreatedOrder),
        (status = 400, description = "idempotency_key_required", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such market, or it has no verified domain", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "price_changed | insufficient_stock | shipping_unavailable | cart_empty (with `preview`) | idempotency_conflict (without)", body = OrderRefused, content_type = "application/problem+json"),
        (status = 422, description = "checkout_incomplete, or as for the preview", body = Problem, content_type = "application/problem+json"),
    )
)]
async fn create_order(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewManualOrder = parse_json(&body)?;
    if idempotency_key(&headers)?.is_none() {
        return Err(Error::BadRequest {
            code: "idempotency_key_required",
            detail: "creating an order needs an Idempotency-Key".into(),
        });
    }
    let asked = ask_carrier_and_vies(&s, caller.tenant_id, &input.order).await;
    let created = create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/orders",
        &input,
        async |tx| {
            let answers = asked?;
            let ctx = context(&s, tx, input.order.market_id).await?;
            let actor = caller.actor();
            manual::create(tx, &ctx, &s.checkout, actor, &input, &answers).await
        },
    )
    .await;
    match created {
        Err(e @ Error::Conflict { .. }) if !e.code().starts_with("idempotency_") => {
            let refused = OrderRefused {
                problem: e.problem(),
                preview: preview(&s, caller.tenant_id, &input.order).await.ok(),
            };
            Ok((
                e.status(),
                [("content-type", PROBLEM_CONTENT_TYPE)],
                Json(refused),
            )
                .into_response())
        }
        other => other,
    }
}
