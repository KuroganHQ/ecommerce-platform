//! Watch subscriptions and checkout-origin capability actions (WP19).
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use commerce::assistant::{self, AssistantCart};
use commerce::checkout_access;
use commerce::flows::{self, WatchInput, WatchStatus};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::customer::{ip_hash, no_store};
use super::{Shopper, StorefrontHeaders, with_ctx};
use crate::AppState;
use crate::admin::{parse_json, query_params};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(watch_subscribe))
        .routes(routes!(watch_confirm))
        .routes(routes!(watch_unsubscribe))
        .routes(routes!(flow_unsubscribe))
        .routes(routes!(restore_cart))
        .routes(routes!(assistant_cart))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenInput {
    pub token: String,
}
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CartLinkQuery {
    /// The token of the `/restore-cart?token=` link.
    pub token: String,
}
#[derive(Serialize, ToSchema)]
pub struct RestoreResult {
    pub cart_token: String,
}

#[utoipa::path(post,path="/storefront/v1/watch/subscribe",tag="storefront",params(StorefrontHeaders),request_body=WatchInput,responses((status=202,body=WatchStatus)))]
async fn watch_subscribe(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: WatchInput = parse_json(&body)?;
    with_ctx(&s, &shopper, async |tx, ctx| {
        let ip = ip_hash(tx, &headers).await?;
        flows::subscribe_watch_with_ip(tx, ctx, &input, ip.as_deref()).await
    })
    .await?;
    Ok(no_store(
        (
            axum::http::StatusCode::ACCEPTED,
            Json(WatchStatus { status: "accepted" }),
        )
            .into_response(),
    ))
}

#[utoipa::path(post,path="/storefront/v1/watch/confirm",tag="storefront",params(StorefrontHeaders),request_body=TokenInput,responses((status=200,body=WatchStatus),(status=404)))]
async fn watch_confirm(
    shopper: Shopper,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: TokenInput = parse_json(&body)?;
    let yes = with_ctx(&s, &shopper, async |tx, _| {
        flows::confirm_watch(tx, &input.token, chrono::Utc::now()).await
    })
    .await?;
    if !yes {
        return Err(Error::NotFound);
    }
    Ok(no_store(
        Json(WatchStatus {
            status: "confirmed",
        })
        .into_response(),
    ))
}

#[utoipa::path(post,path="/storefront/v1/watch/unsubscribe",tag="storefront",params(StorefrontHeaders),request_body=TokenInput,responses((status=200,body=WatchStatus)))]
async fn watch_unsubscribe(
    shopper: Shopper,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: TokenInput = parse_json(&body)?;
    with_ctx(&s, &shopper, async |tx, _| {
        flows::unsubscribe_watch(tx, &input.token).await
    })
    .await?;
    Ok(no_store(
        Json(WatchStatus {
            status: "unsubscribed",
        })
        .into_response(),
    ))
}

#[utoipa::path(post,path="/storefront/v1/flows/unsubscribe",tag="storefront",params(StorefrontHeaders),request_body=TokenInput,responses((status=200,body=WatchStatus)))]
async fn flow_unsubscribe(
    shopper: Shopper,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: TokenInput = parse_json(&body)?;
    with_ctx(&s, &shopper, async |tx, _| {
        flows::unsubscribe_cart(tx, &input.token).await
    })
    .await?;
    Ok(no_store(
        Json(WatchStatus {
            status: "unsubscribed",
        })
        .into_response(),
    ))
}

#[utoipa::path(post,path="/storefront/v1/flows/restore-cart",tag="storefront",params(StorefrontHeaders),request_body=TokenInput,responses((status=200,body=RestoreResult),(status=404)))]
async fn restore_cart(
    shopper: Shopper,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: TokenInput = parse_json(&body)?;
    let token = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout_access::restore_cart(tx, ctx, &input.token).await
    })
    .await?
    .ok_or(Error::NotFound)?;
    Ok(no_store(
        Json(RestoreResult { cart_token: token }).into_response(),
    ))
}

/// The cart an assistant prepared behind a link. Reading consumes nothing.
#[utoipa::path(
    get,
    path = "/storefront/v1/flows/assistant-cart",
    tag = "storefront",
    params(StorefrontHeaders, CartLinkQuery),
    responses(
        (status = 200, body = AssistantCart),
        (status = 404, description = "not an assistant's link", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn assistant_cart(
    shopper: Shopper,
    State(s): State<AppState>,
    query: Result<Query<CartLinkQuery>, QueryRejection>,
) -> Result<Response, Error> {
    let q = query_params(query)?;
    let cart = with_ctx(&s, &shopper, async |tx, ctx| {
        assistant::linked_cart(tx, ctx, &q.token).await
    })
    .await?;
    Ok(no_store(Json(cart).into_response()))
}
