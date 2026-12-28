//! Order again (SHOP-278): the account origin asks for a link, the shop reads and uses it.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::customers;
use commerce::order_again::{self, Credential, OrderAgainView};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::customer::{SESSION_HEADER, SessionHeader, header_str, no_store};
use super::flows::RestoreResult;
use super::link_grants::GRANT_HEADER;
use super::{CART_HEADER, Shopper, StorefrontHeaders, with_ctx};
use crate::AppState;
use crate::admin::{IdParam, parse_json, path_id};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(order_again_link))
        .routes(routes!(read_order_again, fill_from_order))
}

#[derive(IntoParams)]
#[into_params(parameter_in = Header)]
#[allow(dead_code)]
struct FillHeaders {
    /// Same-origin shop: the link grant from the `__Host-Http-cap` cookie.
    #[param(rename = "X-Link-Grant")]
    x_link_grant: Option<String>,
    /// The browser's open cart: the shop cart, or the checkout of an isolated shop.
    #[param(rename = "X-Cart-Token")]
    x_cart_token: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OrderAgainLink {
    /// The page on the shop: single use, valid 30 minutes.
    url: String,
}

/// A link that fills the shop's cart from one of the signed-in customer's orders.
#[utoipa::path(
    post,
    path = "/storefront/v1/customer/orders/{id}/order-again",
    tag = "storefront",
    params(StorefrontHeaders, SessionHeader, IdParam),
    responses(
        (status = 201, body = OrderAgainLink),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn order_again_link(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Response, Error> {
    let id = path_id(path)?;
    let session = header_str(&headers, SESSION_HEADER);
    let url = with_ctx(&s, &shopper, async |tx, ctx| {
        let customer = customers::require(tx, session).await?.customer_id;
        order_again::link(tx, ctx, customer, id).await
    })
    .await?;
    Ok(no_store(
        (StatusCode::CREATED, Json(OrderAgainLink { url })).into_response(),
    ))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct LinkQuery {
    /// Isolated shop: the link's token.
    token: Option<String>,
}

fn credential<'a>(headers: &'a HeaderMap, token: Option<&'a str>) -> Result<Credential<'a>, Error> {
    token
        .map(Credential::Link)
        .or_else(|| header_str(headers, GRANT_HEADER).map(Credential::Grant))
        .ok_or(Error::NotFound)
}

/// What the order would add to the cart now, and what is left out and why. Adds nothing.
#[utoipa::path(
    get,
    path = "/storefront/v1/order-again",
    tag = "storefront",
    params(StorefrontHeaders, FillHeaders, LinkQuery),
    responses(
        (status = 200, body = OrderAgainView),
        (status = 404, description = "no order-again grant, or its link was used or expired", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn read_order_again(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<LinkQuery>, QueryRejection>,
) -> Result<Response, Error> {
    let Query(query) = query.map_err(|_| Error::NotFound)?;
    let credential = credential(&headers, query.token.as_deref())?;
    let cart = header_str(&headers, CART_HEADER);
    let view = with_ctx(&s, &shopper, async |tx, ctx| {
        order_again::preview(tx, ctx, credential, cart).await
    })
    .await?;
    Ok(no_store(Json(view).into_response()))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FillInput {
    /// Isolated shop: the link's token.
    token: Option<String>,
    /// `seen` of the outcome the shopper has read.
    seen: String,
}

/// Adds the goods to the open cart, or to a new one, and consumes the link. `cart_token` is a
/// shop cart on a same-origin shop and a checkout on an isolated one.
#[utoipa::path(
    post,
    path = "/storefront/v1/order-again",
    tag = "storefront",
    params(StorefrontHeaders, FillHeaders),
    request_body = FillInput,
    responses(
        (status = 200, body = RestoreResult),
        (status = 404, description = "no order-again grant, or its link was used or expired", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "goods_changed | out_of_stock | insufficient_stock", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn fill_from_order(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: FillInput = parse_json(&body)?;
    let credential = credential(&headers, input.token.as_deref())?;
    let cart = header_str(&headers, CART_HEADER);
    let cart_token = with_ctx(&s, &shopper, async |tx, ctx| {
        order_again::fill(tx, ctx, credential, cart, &input.seen).await
    })
    .await?;
    Ok(no_store(Json(RestoreResult { cart_token }).into_response()))
}
