//! The order page (spec §9.4, A4, A10): `checkout.<shop>/o/<token>` and its payment status
//! and retries. The order capability token (90 days) is a **read-only** credential: the page
//! works from the confirmation email in any browser. Paying (a new attempt, provider init)
//! additionally needs the checkout cart capability the order was placed with (the same
//! browser), the session of the order's customer, or a link whose email asked for the payment.
//! The edge maps `/_p/orders/<token>/*` here and forwards both headers.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::customers;
use commerce::order_access::{self, Access, Credentials};
use commerce::orders::{self, OrderView, PaymentView};
use commerce::payments::{self, Outcome, stripe};
use commerce::storefront::Context;
use platform::Error;
use platform::db::{TenantTx, tenant_snapshot};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::checkout::{PaymentStart, init_payment, start_payment};
use super::customer::{SESSION_HEADER, header_str, no_store};
use super::link_grants::GRANT_HEADER;
use super::{CART_HEADER, Shopper, StorefrontHeaders, with_ctx};
use crate::AppState;
use crate::admin::parse_json;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_order))
        .routes(routes!(get_payment))
        .routes(routes!(new_attempt))
        .routes(routes!(init_attempt))
        .routes(routes!(simulate_attempt))
}

/// What proves the right to pay (documentation only).
#[derive(IntoParams)]
#[into_params(parameter_in = Header)]
#[allow(dead_code)]
pub(crate) struct PayerHeaders {
    /// The checkout cart capability the order was placed with (`__Host-cart`).
    #[param(rename = "X-Cart-Token")]
    x_cart_token: Option<String>,
    /// The session of the order's customer (`__Host-sid`).
    #[param(rename = "X-Customer-Session")]
    x_customer_session: Option<String>,
    /// Same-origin shop: the link grant from the `__Host-Http-cap` cookie (reads only).
    #[param(rename = "X-Link-Grant")]
    x_link_grant: Option<String>,
}

pub(super) enum OrderRef {
    Id(Uuid),
    Token(String),
}

pub(super) fn order_ref(path: Result<Path<String>, PathRejection>) -> Result<OrderRef, Error> {
    let Path(segment) = path.map_err(|_| Error::NotFound)?;
    Ok(match Uuid::try_parse(&segment) {
        Ok(id) if segment.len() == 36 => OrderRef::Id(id),
        _ => OrderRef::Token(segment),
    })
}

/// Whether the requester may pay `order` (see the module docs).
pub(super) async fn may_pay(
    tx: &mut TenantTx,
    ctx: &Context,
    headers: &HeaderMap,
    order: Uuid,
) -> Result<bool, Error> {
    let customer = match header_str(headers, SESSION_HEADER) {
        Some(t) => customers::authenticate(tx, t).await?.map(|s| s.customer_id),
        None => None,
    };
    order_access::may_pay(tx, ctx, order, header_str(headers, CART_HEADER), customer).await
}

pub(super) struct Authorized {
    pub(super) order: Uuid,
    access: Access,
    page: String,
}

impl Authorized {
    fn require_payer(&self) -> Result<(), Error> {
        if self.access == Access::Read {
            return Err(Error::Forbidden {
                code: "payment_not_allowed",
            });
        }
        Ok(())
    }
}

pub(super) async fn authorize(
    tx: &mut TenantTx,
    ctx: &Context,
    headers: &HeaderMap,
    r: &OrderRef,
) -> Result<Authorized, Error> {
    match r {
        OrderRef::Token(t) => {
            let order = orders::by_token(tx, t).await?;
            let access = if may_pay(tx, ctx, headers, order).await? {
                Access::Pay
            } else {
                order_access::link(tx, order, t).await?
            };
            Ok(Authorized {
                order,
                access,
                page: format!("/o/{t}"),
            })
        }
        OrderRef::Id(id) => {
            let credentials = Credentials {
                checkout: header_str(headers, CART_HEADER),
                grant: header_str(headers, GRANT_HEADER),
            };
            let access = order_access::authorize(tx, ctx, *id, credentials).await?;
            Ok(Authorized {
                order: *id,
                access,
                page: format!("/o/{id}"),
            })
        }
    }
}

async fn read(
    s: &AppState,
    shopper: &Shopper,
    headers: &HeaderMap,
    r: &OrderRef,
) -> Result<OrderView, Error> {
    let a = with_ctx(s, shopper, async |tx, ctx| {
        authorize(tx, ctx, headers, r).await
    })
    .await?;
    let mut tx = tenant_snapshot(&s.db, shopper.tenant_id).await?;
    let mut view = orders::view(&mut tx, a.order).await?;
    tx.commit().await?;
    view.payment.can_pay = a.access != Access::Read;
    view.payment.pays_by_link = a.access == Access::PayByLink;
    view.payment.can_retry &= view.payment.can_pay;
    Ok(view)
}

#[utoipa::path(
    get,
    path = "/storefront/v1/orders/{token}",
    tag = "storefront",
    params(StorefrontHeaders, PayerHeaders, ("token" = String, Path, description = "Order capability token, or the order id on a same-origin shop")),
    responses(
        (status = 200, body = OrderView),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_order(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    token_path: Result<Path<String>, PathRejection>,
) -> Result<Response, Error> {
    let r = order_ref(token_path)?;
    let view = read(&s, &shopper, &headers, &r).await?;
    Ok(no_store(Json(view).into_response()))
}

/// The payment status (A10), polled by the order page while a payment is under way.
#[utoipa::path(
    get,
    path = "/storefront/v1/orders/{token}/payment",
    tag = "storefront",
    params(StorefrontHeaders, PayerHeaders, ("token" = String, Path, description = "Order capability token, or the order id on a same-origin shop")),
    responses(
        (status = 200, body = PaymentView),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_payment(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    token_path: Result<Path<String>, PathRejection>,
) -> Result<Response, Error> {
    let r = order_ref(token_path)?;
    let view = read(&s, &shopper, &headers, &r).await?.payment;
    Ok(no_store(Json(view).into_response()))
}

/// A new payment attempt after a failed one, within the order's payment window (A10). Needs
/// the right to pay (`403 payment_not_allowed`).
#[utoipa::path(
    post,
    path = "/storefront/v1/orders/{token}/payment-attempts",
    tag = "storefront",
    params(StorefrontHeaders, PayerHeaders, ("token" = String, Path, description = "Order capability token, or the order id on a same-origin shop")),
    responses(
        (status = 201, body = PaymentStart),
        (status = 403, description = "payment_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "retry_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn new_attempt(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    token_path: Result<Path<String>, PathRejection>,
) -> Result<Response, Error> {
    let r = order_ref(token_path)?;
    let cfg = &s.checkout.payments;
    let (order, page) = with_ctx(&s, &shopper, async |tx, ctx| {
        let a = authorize(tx, ctx, &headers, &r).await?;
        a.require_payer()?;
        Ok((a.order, a.page))
    })
    .await?;
    payments::tatrapay::questions::give_up_left(&s.db, cfg, shopper.tenant_id, order).await?;
    let attempt = with_ctx(&s, &shopper, async |tx, _| {
        payments::retry(tx, cfg, order).await
    })
    .await?;
    let start = start_payment(&s, &shopper, &headers, attempt, &page).await;
    Ok(no_store((StatusCode::CREATED, Json(start)).into_response()))
}

/// Initializes (again) a pending attempt at its provider (A10): idempotent, for when the
/// automatic init after placement failed or the customer comes back to pay. Needs the right
/// to pay; `409 payment_window_closed` after the order's payment deadline.
#[utoipa::path(
    post,
    path = "/storefront/v1/orders/{token}/payment-attempts/{attempt}/init",
    tag = "storefront",
    params(
        StorefrontHeaders,
        PayerHeaders,
        ("token" = String, Path, description = "Order capability token, or the order id on a same-origin shop"),
        ("attempt" = Uuid, Path),
    ),
    responses(
        (status = 200, body = PaymentStart),
        (status = 403, description = "payment_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "attempt_not_pending | payment_window_closed | payment_at_bank", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn init_attempt(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, Uuid)>, PathRejection>,
) -> Result<Response, Error> {
    let Path((segment, attempt)) = path.map_err(|_| Error::NotFound)?;
    let r = order_ref(Ok(Path(segment)))?;
    let page = with_ctx(&s, &shopper, async |tx, ctx| {
        let a = authorize(tx, ctx, &headers, &r).await?;
        if payments::attempt(tx, attempt).await?.order_id != a.order {
            return Err(Error::NotFound);
        }
        a.require_payer()?;
        Ok(a.page)
    })
    .await?;
    let action = init_payment(&s, &shopper, &headers, attempt, &page).await?;
    Ok(no_store(
        Json(PaymentStart {
            attempt_id: attempt,
            action: Some(action),
        })
        .into_response(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SimulateInput {
    pub outcome: Outcome,
}

/// The "Stripe test simulator" (local mode without a real Stripe key; `404` otherwise): makes
/// the API sign a Stripe-shaped `payment_intent.succeeded` / `payment_intent.payment_failed`
/// event with the webhook secret and receive it like Stripe's, so verification, storage and
/// asynchronous processing run for real. Needs the right to pay. Answers `202` with the
/// payment as it is now; the order page polls until the event is processed.
#[utoipa::path(
    post,
    path = "/storefront/v1/orders/{token}/payment-attempts/{attempt}/simulate",
    tag = "storefront",
    params(
        StorefrontHeaders,
        PayerHeaders,
        ("token" = String, Path, description = "Order capability token, or the order id on a same-origin shop"),
        ("attempt" = Uuid, Path),
    ),
    request_body = SimulateInput,
    responses(
        (status = 202, body = PaymentView),
        (status = 403, description = "payment_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "attempt_not_initialized", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn simulate_attempt(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    path: Result<Path<(String, Uuid)>, PathRejection>,
    body: Bytes,
) -> Result<Response, Error> {
    let Path((segment, attempt)) = path.map_err(|_| Error::NotFound)?;
    let r = order_ref(Ok(Path(segment)))?;
    let input: SimulateInput = parse_json(&body)?;
    let stripe = s
        .checkout
        .payments
        .stripe
        .as_ref()
        .filter(|s| s.simulator())
        .ok_or(Error::NotFound)?;
    with_ctx(&s, &shopper, async |tx, ctx| {
        let order = authorize(tx, ctx, &headers, &r).await?;
        let a = payments::attempt(tx, attempt).await?;
        if a.order_id != order.order || a.method != payments::MethodKind::Stripe {
            return Err(Error::NotFound);
        }
        order.require_payer()?;
        Ok(())
    })
    .await?;
    stripe::simulate_payment(&s.db, stripe, shopper.tenant_id, attempt, input.outcome).await?;
    let view = read(&s, &shopper, &headers, &r).await?.payment;
    Ok(no_store((StatusCode::ACCEPTED, Json(view)).into_response()))
}
