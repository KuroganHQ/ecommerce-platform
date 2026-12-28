//! Checkout (spec §8.2, §10.3, A1, A4, A10, A12), reached only from the checkout origin: the
//! edge maps `checkout.<shop>/_p/checkout/*` here with the checkout cart capability
//! (`__Host-cart` → `X-Cart-Token`), the session and the client IP, and enforces same-origin
//! JSON. `/_p/fake-pay/*` (the fake gateway's page, `PAYMENTS_FAKE=1`) lands here too.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use commerce::cart;
use commerce::checkout::{
    self, AddressesInput, CheckoutReceipt, CheckoutView, ContactInput, CouponChange, Details,
    PaymentInput, PlaceOrderInput, Placer, PointCheck, ShippingInput, VatCheck,
};
use commerce::checkout_access;
use commerce::checkout_identity::{self, Placing};
use commerce::customers;
use commerce::idempotency;
use commerce::money::MoneyView;
use commerce::orders::PickupPoint;
use commerce::payments::{self, AttemptStatus, FakeEvent, NextAction, Outcome};
use commerce::pickup_points::{Found, Lookup};
use commerce::shipping::{Pickup, PointList};
use commerce::storefront::Context;
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::cart::too_many_codes;
use super::customer::{
    CLIENT_UA_HEADER, CONSENT_SUBJECT_HEADER, SESSION_HEADER, client_ip, header_str, ip_hash,
    no_store,
};
use super::{CART_HEADER, CartHeader, Shopper, StorefrontHeaders, with_ctx};
use crate::AppState;
use crate::admin::{IdempotencyHeader, REPLAYED, idempotency_key, parse_json, query_params};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_checkout))
        .routes(routes!(get_order))
        .routes(routes!(put_contact))
        .routes(routes!(put_addresses))
        .routes(routes!(post_details))
        .routes(routes!(identify_start))
        .routes(routes!(identify_callback))
        .routes(routes!(saved_addresses))
        .routes(routes!(get_pickup_points))
        .routes(routes!(put_shipping))
        .routes(routes!(put_payment))
        .routes(routes!(put_coupon))
        .routes(routes!(place_order))
        .routes(routes!(placement_callback))
        .routes(routes!(fake_pay_page, fake_pay))
}

fn cart_token(headers: &HeaderMap) -> Result<String, Error> {
    header_str(headers, CART_HEADER)
        .map(str::to_owned)
        .ok_or(Error::NotFound)
}

async fn write_checkout(
    s: &AppState,
    shopper: &Shopper,
    token: &str,
    when: VatCheck,
    write: impl AsyncFnOnce(&mut TenantTx, &Context) -> Result<cart::CartRef, Error>,
) -> Result<Response, Error> {
    let written = with_ctx(s, shopper, async |tx, ctx| {
        let c = write(tx, ctx).await?;
        match checkout::vat_number_to_check(tx, ctx, c.id, when).await? {
            Some(number) => Ok(Err(number)),
            None => checkout::view(tx, ctx, &s.checkout, &c).await.map(Ok),
        }
    })
    .await?;
    let view = match written {
        Ok(view) => view,
        Err(number) => {
            let status = s.vies.check(&number).await;
            with_ctx(s, shopper, async |tx, ctx| {
                let c = checkout_access::open(tx, ctx, token).await?;
                checkout::store_vies_answer(tx, c.id, &number, status).await?;
                checkout::view(tx, ctx, &s.checkout, &c).await
            })
            .await?
        }
    };
    Ok(no_store(Json(view).into_response()))
}

async fn check_vat_number(
    s: &AppState,
    shopper: &Shopper,
    token: &str,
    when: VatCheck,
) -> Result<(), Error> {
    let pending = with_ctx(s, shopper, async |tx, ctx| {
        let (c, open) = checkout_access::open_for_order(tx, ctx, token).await?;
        if !open {
            return Ok(None);
        }
        checkout::vat_number_to_check(tx, ctx, c.id, when).await
    })
    .await?;
    if let Some(number) = pending {
        let status = s.vies.check(&number).await;
        with_ctx(s, shopper, async |tx, ctx| {
            let (c, _) = checkout_access::open_for_order(tx, ctx, token).await?;
            checkout::store_vies_answer(tx, c.id, &number, status).await
        })
        .await?;
    }
    Ok(())
}

/// The checkout of the handed-off cart: lines and totals, the market's shipping methods with
/// live rates, payment methods, the selections so far and what is still missing.
#[utoipa::path(
    get,
    path = "/storefront/v1/checkout",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    responses(
        (status = 200, body = CheckoutView),
        (status = 404, description = "No checkout cart", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_checkout(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let token = cart_token(&headers)?;
    let view = with_ctx(&s, &shopper, async |tx, ctx| {
        let c = checkout_access::open(tx, ctx, &token).await?;
        checkout::view(tx, ctx, &s.checkout, &c).await
    })
    .await?;
    Ok(no_store(Json(view).into_response()))
}

/// C7, same-origin mode: the receipt of the order placed from the checkout behind the
/// capability, or behind the one its note placement replaced (a browser whose placement
/// answer was lost). Reads only: no payment start, no replay, no capability.
#[utoipa::path(
    get,
    path = "/storefront/v1/checkout/order",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    responses(
        (status = 200, body = CheckoutReceipt),
        (status = 403, description = "shop_origin_required | shop_origin_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "No converted checkout behind the capability", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_order(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let token = cart_token(&headers)?;
    let receipt = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout::receipt(tx, ctx, &token).await
    })
    .await?;
    Ok(no_store(Json(receipt).into_response()))
}

#[utoipa::path(
    put,
    path = "/storefront/v1/checkout/contact",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = ContactInput,
    responses(
        (status = 200, body = CheckoutView),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_email | invalid_phone", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_contact(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: ContactInput = parse_json(&body)?;
    put_details(&s, &shopper, &headers, Details::Contact(input)).await
}

/// Billing and delivery address. The delivery country must be one the market ships to and
/// the tax profile covers (A3); VAT follows it.
#[utoipa::path(
    put,
    path = "/storefront/v1/checkout/addresses",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = AddressesInput,
    responses(
        (status = 200, body = CheckoutView),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_address | ship_to_not_allowed | company_name_required | invalid_registration_number | invalid_tax_number | invalid_vat_number", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_addresses(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: AddressesInput = parse_json(&body)?;
    put_details(&s, &shopper, &headers, Details::Addresses(Box::new(input))).await
}

async fn put_details(
    s: &AppState,
    shopper: &Shopper,
    headers: &HeaderMap,
    details: Details,
) -> Result<Response, Error> {
    let token = cart_token(headers)?;
    write_checkout(s, shopper, &token, VatCheck::Addresses, async |tx, ctx| {
        checkout::set_isolated_details(tx, ctx, &token, &details).await
    })
    .await
}

/// C6, same-origin mode: writes contact or addresses and replaces the checkout capability in
/// the same transaction. The new capability comes back only in `X-Cart-Token` (the edge sets
/// it as the HttpOnly `__Host-Http-cart` cookie); the body is empty.
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/details",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = Details,
    responses(
        (status = 204, description = "Written", headers(("X-Cart-Token" = String, description = "The replacing checkout capability (for the edge only)"))),
        (status = 403, description = "shop_origin_required | shop_origin_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "No open checkout behind the capability", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body | invalid_email | invalid_phone | invalid_address | ship_to_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn post_details(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let details: Details = parse_json(&body)?;
    let token = cart_token(&headers)?;
    let rotated = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout::set_same_origin_details(tx, ctx, &token, &details).await
    })
    .await?;
    if matches!(&details, Details::Addresses(a) if a.company.is_some())
        && let Err(e) = check_vat_number(&s, &shopper, &rotated, VatCheck::Addresses).await
    {
        tracing::warn!(error = %e, "the VAT number stays unchecked; VAT is charged");
    }
    with_capability(StatusCode::NO_CONTENT.into_response(), &rotated)
}

fn with_capability(mut res: Response, capability: &str) -> Result<Response, Error> {
    res.headers_mut().insert(
        CART_HEADER,
        HeaderValue::from_str(capability).map_err(|e| Error::Internal(e.to_string()))?,
    );
    Ok(no_store(res))
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct IdentifyStart {
    /// For the account origin's `/identify` and the browser's `__Host-Http-idt` cookie (edge only).
    pub state: String,
}

/// A2.1, same-origin mode: a fresh 5-minute single-use `state` bound to the checkout's
/// capability, origin and generation, for the sign-in round trip through the account origin.
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/identify",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    responses(
        (status = 201, body = IdentifyStart),
        (status = 403, description = "shop_origin_required | shop_origin_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "No open checkout behind the capability", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn identify_start(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let token = cart_token(&headers)?;
    let state = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout_identity::start(tx, ctx, &token).await
    })
    .await?;
    Ok(no_store(
        (StatusCode::CREATED, Json(IdentifyStart { state })).into_response(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct IdentifyCallback {
    /// From the callback URL.
    #[serde(default)]
    pub state: String,
    /// The browser's `__Host-Http-idt` cookie.
    #[serde(default)]
    pub idt: String,
    /// The account origin's identify code, from the callback URL.
    #[serde(default)]
    pub code: String,
}

/// A2.3, same-origin mode: consumes the identify `state` and the account code in one
/// transaction, links the checkout to the code's account as a prefill hint and replaces the
/// capability (C6). The new capability comes back only in `X-Cart-Token`; the body is empty.
/// A mismatched, unsolicited, reused or expired callback is `404` and consumes nothing.
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/identify/callback",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = IdentifyCallback,
    responses(
        (status = 204, description = "Identified", headers(("X-Cart-Token" = String, description = "The replacing checkout capability (for the edge only)"))),
        (status = 403, description = "shop_origin_required | shop_origin_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "Rejected", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn identify_callback(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: IdentifyCallback = parse_json(&body)?;
    let token = cart_token(&headers)?;
    let rotated = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout_identity::callback(tx, ctx, &token, &input.state, &input.idt, &input.code).await
    })
    .await?;
    with_capability(StatusCode::NO_CONTENT.into_response(), &rotated)
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SavedAddresses {
    pub items: Vec<customers::Address>,
}

/// A2 prefill hint, same-origin mode: the saved addresses of the account the checkout was
/// identified with (none before identify). For the checkout page's server render only.
#[utoipa::path(
    get,
    path = "/storefront/v1/checkout/saved-addresses",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    responses(
        (status = 200, body = SavedAddresses),
        (status = 404, description = "No open checkout behind the capability", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "checkout_mode_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn saved_addresses(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let token = cart_token(&headers)?;
    let items = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout_identity::saved_addresses(tx, ctx, &token).await
    })
    .await?;
    Ok(no_store(Json(SavedAddresses { items }).into_response()))
}

#[utoipa::path(
    put,
    path = "/storefront/v1/checkout/shipping",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = ShippingInput,
    responses(
        (status = 200, body = CheckoutView),
        (status = 422, description = "unknown_shipping_method | pickup_point_required | invalid_pickup_point | pickup_point_gone", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_shipping(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: ShippingInput = parse_json(&body)?;
    let check = check_point(&s, shopper.tenant_id, &input).await?;
    let token = cart_token(&headers)?;
    write_checkout(&s, &shopper, &token, VatCheck::Options, async |tx, ctx| {
        let c = checkout_access::open(tx, ctx, &token).await?;
        checkout::set_shipping(tx, ctx, &c, &input, check.as_ref()).await?;
        Ok(c)
    })
    .await
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PointSearch {
    /// The shipping method the point is for.
    pub method_id: Uuid,
    /// ISO 3166-1 alpha-2, upper case.
    pub country: String,
    /// A town, a street, a name or a postcode; 2-60 characters.
    pub q: String,
}

pub(crate) async fn search_points(
    s: &AppState,
    tenant: Uuid,
    list: PointList,
    country: &str,
    query: &str,
) -> Result<Found, Error> {
    let carriers = s.carriers.as_ref();
    carriers
        .ok_or_else(|| Error::Unavailable("no list of pickup points is configured".into()))?
        .search_points(&s.db, tenant, list, country, query)
        .await
}

/// The pickup points of a method with `has_point_list`, best match first.
#[utoipa::path(
    get,
    path = "/storefront/v1/checkout/pickup-points",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader, PointSearch),
    responses(
        (status = 200, body = Found),
        (status = 404, description = "No open checkout behind the capability", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "unknown_shipping_method | no_point_list | ship_to_not_allowed | invalid_search", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, description = "The list could not be loaded; try again", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_pickup_points(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<PointSearch>, QueryRejection>,
) -> Result<Response, Error> {
    let search = query_params(query)?;
    let token = cart_token(&headers)?;
    let list = with_ctx(&s, &shopper, async |tx, ctx| {
        checkout_access::open(tx, ctx, &token).await?;
        checkout::check_point_search(tx, ctx, search.method_id, &search.country).await
    })
    .await?;
    let found = search_points(&s, shopper.tenant_id, list, &search.country, &search.q).await?;
    Ok(no_store(Json(found).into_response()))
}

async fn find_listed(s: &AppState, tenant: Uuid, list: PointList, point: &PickupPoint) -> Lookup {
    match &s.carriers {
        Some(carriers) => carriers.find_point(&s.db, tenant, list, point).await,
        None => Lookup::Unchecked,
    }
}

const POINT_GONE: (&str, &str) = (
    "pickup_point_gone",
    "this pickup point no longer takes parcels; choose another one",
);

pub(crate) async fn check_point(
    s: &AppState,
    tenant_id: Uuid,
    shipping: &ShippingInput,
) -> Result<Option<PointCheck>, Error> {
    let Some(point) = &shipping.pickup_point else {
        return Ok(None);
    };
    let mut tx = tenant_tx(&s.db, tenant_id).await?;
    let method = match commerce::shipping::get(&mut tx, shipping.method_id).await {
        Err(Error::NotFound) => None,
        method => Some(method?),
    };
    tx.commit().await?;
    match method.map_or(Pickup::None, |m| m.carrier.pickup()) {
        Pickup::None => Ok(None),
        Pickup::PacketaWidget => Ok(verify_pickup_point(s, tenant_id, &point.id)
            .await?
            .map(PointCheck::Country)),
        Pickup::List(list) => match find_listed(s, tenant_id, list, point).await {
            Lookup::Known(listed) => Ok(Some(PointCheck::Listed(listed.place))),
            Lookup::Gone => Err(Error::Validation {
                code: POINT_GONE.0,
                detail: POINT_GONE.1.into(),
            }),
            Lookup::Unchecked if list == PointList::Inpost => Err(Error::Unavailable(
                "InPost did not answer whether this point is open".into(),
            )),
            Lookup::Unchecked => Ok(None),
        },
    }
}

async fn check_listed_point(s: &AppState, shopper: &Shopper, token: &str) -> Result<(), Error> {
    let chosen = with_ctx(s, shopper, async |tx, ctx| {
        let (c, open) = checkout_access::open_for_order(tx, ctx, token).await?;
        if !open {
            return Ok(None);
        }
        let point = checkout::listed_point(tx, ctx, c.id).await?;
        Ok(point.map(|(list, point)| (c.id, list, point)))
    })
    .await?;
    let Some((cart, list, chosen)) = chosen else {
        return Ok(());
    };
    match find_listed(s, shopper.tenant_id, list, &chosen).await {
        Lookup::Known(now) if now.place != chosen => {
            let mut tx = tenant_tx(&s.db, shopper.tenant_id).await?;
            checkout::refresh_point_keeping_version(&mut tx, cart, &now.place).await?;
            Ok(tx.commit().await?)
        }
        Lookup::Known(_) | Lookup::Unchecked => Ok(()),
        Lookup::Gone => Err(Error::Conflict {
            code: POINT_GONE.0,
            detail: POINT_GONE.1.into(),
        }),
    }
}

/// WP12: the widget's choice is re-checked with Packeta (the tenant's key, else the
/// platform's). An unknown point is refused; an unreachable service does not block checkout
/// (the label call validates again). Answers the point's country when Packeta names it.
async fn verify_pickup_point(
    s: &AppState,
    tenant_id: Uuid,
    point: &str,
) -> Result<Option<String>, Error> {
    let Some(carriers) = &s.carriers else {
        return Ok(None);
    };
    let mut tx = tenant_tx(&s.db, tenant_id).await?;
    let tenant_key = commerce::carriers::packeta_public_key(&mut tx).await?;
    tx.commit().await?;
    let Some(key) = tenant_key.or_else(|| s.checkout.packeta.as_ref().map(|p| p.api_key.clone()))
    else {
        return Ok(None);
    };
    match commerce::carriers::packeta::validate_point(carriers, &key, point).await {
        Ok(Some(known)) => Ok(known.country),
        Ok(None) => Err(Error::Validation {
            code: "invalid_pickup_point",
            detail: "Packeta does not know this pickup point; choose another one".into(),
        }),
        Err(e) => {
            tracing::warn!(error = %e, "pickup point validation unavailable; accepted");
            Ok(None)
        }
    }
}

#[utoipa::path(
    put,
    path = "/storefront/v1/checkout/payment",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = PaymentInput,
    responses(
        (status = 200, body = CheckoutView),
        (status = 422, description = "unknown_payment_method | cod_not_allowed | cod_not_at_this_point", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_payment(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: PaymentInput = parse_json(&body)?;
    let token = cart_token(&headers)?;
    write_checkout(&s, &shopper, &token, VatCheck::Options, async |tx, ctx| {
        let c = checkout_access::open(tx, ctx, &token).await?;
        checkout::set_payment(tx, ctx, &s.checkout, &c, &input).await?;
        Ok(c)
    })
    .await
}

/// Enters a discount code (one per cart; replaces an earlier one) or removes it. The refusal of
/// an unpublished coupon is always `coupon_not_found`.
#[utoipa::path(
    put,
    path = "/storefront/v1/checkout/coupon",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = CouponChange,
    responses(
        (status = 200, body = CheckoutView),
        (status = 422, description = "coupon_not_found | coupon_expired | coupon_not_started | coupon_exhausted | coupon_min_subtotal | coupon_currency_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 429, description = "rate_limited", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_coupon(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let change: CouponChange = parse_json(&body)?;
    let token = cart_token(&headers)?;
    if change.code.is_some()
        && let Some(limited) = too_many_codes(&s, &shopper, &headers)
    {
        return Ok(limited);
    }
    write_checkout(&s, &shopper, &token, VatCheck::Options, async |tx, ctx| {
        let c = checkout_access::open(tx, ctx, &token).await?;
        match &change.code {
            Some(code) => cart::apply_coupon(tx, ctx, &c, code).await?,
            None => cart::clear_coupon(tx, &c).await?,
        }
        Ok(c)
    })
    .await
}

/// What the client does after placing the order or starting a payment attempt.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PaymentStart {
    pub attempt_id: Uuid,
    /// `null` when the provider could not be reached yet: retry with
    /// `POST /orders/{token}/payment-attempts/{attempt}/init` (A10).
    pub action: Option<NextAction>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PlacedOrder {
    pub order_id: Uuid,
    pub number: String,
    /// The order page: on the checkout origin `/o/<token>` (a read-only capability, A4), on a
    /// same-origin shop `/o/<order id>`.
    pub confirmation_url: String,
    pub payment: PaymentStart,
}

/// Initializes an attempt at its provider after the commit (A10). A failure is logged and
/// left to the client's retry through the init endpoint.
pub(crate) async fn start_payment(
    s: &AppState,
    shopper: &Shopper,
    headers: &HeaderMap,
    attempt_id: Uuid,
    page: &str,
) -> PaymentStart {
    let action = match init_payment(s, shopper, headers, attempt_id, page).await {
        Ok(a) => Some(a),
        Err(e) => {
            tracing::warn!(attempt = %attempt_id, error = %e, "payment init failed; the client retries");
            None
        }
    };
    PaymentStart { attempt_id, action }
}

pub(crate) async fn init_payment(
    s: &AppState,
    shopper: &Shopper,
    headers: &HeaderMap,
    attempt_id: Uuid,
    page: &str,
) -> Result<payments::NextAction, Error> {
    let links = with_ctx(s, shopper, commerce::storefront::links).await?;
    let payer = payments::Payer {
        checkout_origin: links.base(),
        order_page: page,
        ip: client_ip(headers),
    };
    let cfg = &s.checkout.payments;
    payments::init(&s.db, shopper.tenant_id, cfg, attempt_id, payer).await
}

/// Places the order (A12): one order per cart, `Idempotency-Key` required (a retry with the
/// same key answers the same order with `Idempotent-Replayed: true` and a fresh order token).
/// `version` and `total_minor` are what the customer saw: `409 cart_changed` /
/// `409 price_changed` when they no longer hold. Stock is reserved and the coupon redeemed in
/// the same transaction; then the payment attempt is initialized at the provider (A10).
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/place-order",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader, IdempotencyHeader),
    request_body = PlaceOrderInput,
    responses(
        (status = 201, body = PlacedOrder, headers(("X-Cart-Token" = String, description = "The replacing checkout capability when a same-origin placement wrote a note (C6; for the edge only)"))),
        (status = 202, description = "A same-origin checkout linked to an account: no order yet; confirm the placement through the account origin (A2.4)", body = PlacementState),
        (status = 400, description = "idempotency_key_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "No checkout cart", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "order_already_placed | pickup_point_gone | cod_not_at_this_point | cart_changed | price_changed | insufficient_stock | out_of_stock | cart_unavailable | coupon_* | idempotency_conflict", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "legal_consent_required | checkout_incomplete | ship_to_not_allowed | phone_required | phone_not_polish", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn place_order(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: PlaceOrderInput = parse_json(&body)?;
    let key = idempotency_key(&headers)?.ok_or(Error::BadRequest {
        code: "idempotency_key_required",
        detail: "placing an order needs an Idempotency-Key".into(),
    })?;
    let token = cart_token(&headers)?;
    let session = header_str(&headers, SESSION_HEADER);
    let hash = idempotency::request_hash(&body);
    check_listed_point(&s, &shopper, &token).await?;
    check_vat_number(&s, &shopper, &token, VatCheck::Placement).await?;
    let placing = with_ctx(&s, &shopper, async |tx, ctx| {
        let customer_id = match session {
            Some(t) => customers::authenticate(tx, t).await?.map(|s| s.customer_id),
            None => None,
        };
        let ip = ip_hash(tx, &headers).await?;
        let placer = Placer {
            customer_id,
            ip_hash: ip.as_deref(),
        };
        match checkout_identity::place(tx, ctx, &s.checkout, &token, &key, &hash, &input, &placer)
            .await?
        {
            Placing::Confirm(state) => Ok(Err(state)),
            Placing::Placed(placed) => {
                capture_purchase(tx, &headers, placed.order_id).await?;
                let page =
                    commerce::order_access::page(tx, ctx, placed.order_id, &placed.token).await?;
                Ok(Ok((placed, page)))
            }
        }
    })
    .await?;
    let (placed, page) = match placing {
        Ok(placed) => placed,
        Err(state) => {
            return Ok(no_store(
                (StatusCode::ACCEPTED, Json(PlacementState { state })).into_response(),
            ));
        }
    };
    link_after_commit(&s, &shopper, &headers, placed.order_id).await;
    let confirmation_url = page;
    let payment = start_payment(&s, &shopper, &headers, placed.attempt_id, &confirmation_url).await;
    let mut res = (
        StatusCode::CREATED,
        Json(PlacedOrder {
            order_id: placed.order_id,
            number: placed.number,
            confirmation_url,
            payment,
        }),
    )
        .into_response();
    if placed.replayed {
        res.headers_mut()
            .insert(REPLAYED, HeaderValue::from_static("true"));
    }
    if let Some(k) = &placed.rotated_capability {
        res.headers_mut().insert(
            CART_HEADER,
            HeaderValue::from_str(k).map_err(|e| Error::Internal(e.to_string()))?,
        );
    }
    Ok(no_store(res))
}

async fn capture_purchase(
    tx: &mut TenantTx,
    headers: &HeaderMap,
    order: Uuid,
) -> Result<(), Error> {
    if let Some(subject) = header_str(headers, CONSENT_SUBJECT_HEADER) {
        let ua = header_str(headers, CLIENT_UA_HEADER);
        commerce::adtracking::capture_purchase(tx, order, subject, ua).await?;
    }
    Ok(())
}

async fn link_after_commit(s: &AppState, shopper: &Shopper, headers: &HeaderMap, order: Uuid) {
    if let Some(subject) = header_str(headers, CONSENT_SUBJECT_HEADER) {
        link_purchase(s, shopper.tenant_id, order, subject).await;
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PlacementState {
    /// For the account origin round trip (`<account origin>/placement?state=…`).
    pub state: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlacementCallback {
    /// From the callback URL.
    #[serde(default)]
    pub state: String,
    /// The account origin's placement code, from the callback URL.
    #[serde(default)]
    pub code: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ConfirmedPlacement {
    pub order_id: Uuid,
    pub number: String,
    /// The account origin vouched for no account or another one: the order is a guest order.
    pub as_guest: bool,
}

/// A2.4, same-origin mode: consumes the placement `state` and the account origin's placement
/// code and places the order with the input reviewed when the state was created, in one
/// transaction. The order belongs to the linked account only when the code vouches for it;
/// otherwise it is a guest order (`as_guest`). A mismatched, unsolicited, reused or expired
/// callback, or a capability rotation since the place-order POST, is `404` (or the placement's
/// own `409`/`422`) and places nothing.
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/placement/callback",
    tag = "storefront",
    params(StorefrontHeaders, CartHeader),
    request_body = PlacementCallback,
    responses(
        (status = 201, body = ConfirmedPlacement, headers(("X-Cart-Token" = String, description = "The replacing checkout capability when the placement wrote a note (C6; for the edge only)"))),
        (status = 403, description = "shop_origin_required | shop_origin_mismatch", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "Rejected", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "checkout_mode_changed | pickup_point_gone | cod_not_at_this_point | cart_changed | price_changed | insufficient_stock | out_of_stock | cart_unavailable | coupon_*", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "checkout_incomplete | ship_to_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn placement_callback(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: PlacementCallback = parse_json(&body)?;
    let token = cart_token(&headers)?;
    check_listed_point(&s, &shopper, &token).await?;
    check_vat_number(&s, &shopper, &token, VatCheck::Placement).await?;
    let confirmed = with_ctx(&s, &shopper, async |tx, ctx| {
        let ip = ip_hash(tx, &headers).await?;
        let confirmed = checkout_identity::confirm_placement(
            tx,
            ctx,
            &s.checkout,
            &token,
            &input.state,
            &input.code,
            ip.as_deref(),
        )
        .await?;
        capture_purchase(tx, &headers, confirmed.placement.order_id).await?;
        Ok(confirmed)
    })
    .await?;
    let placed = &confirmed.placement;
    link_after_commit(&s, &shopper, &headers, placed.order_id).await;
    let res = (
        StatusCode::CREATED,
        Json(ConfirmedPlacement {
            order_id: placed.order_id,
            number: placed.number.clone(),
            as_guest: confirmed.as_guest,
        }),
    )
        .into_response();
    match &placed.rotated_capability {
        Some(k) => with_capability(res, k),
        None => Ok(no_store(res)),
    }
}

/// A20: a consented visitor's purchase joins their analytics session (the funnel's last
/// step). Best effort after the commit: the order stands regardless, and without an
/// `analytics` grant in the consent records nothing is linked.
async fn link_purchase(s: &AppState, tenant: Uuid, order: Uuid, subject: &str) {
    let linked: Result<bool, Error> = async {
        let mut tx = platform::db::tenant_tx(&s.db, tenant).await?;
        let linked =
            commerce::analytics::link_purchase(&mut tx, order, subject, Utc::now()).await?;
        tx.commit().await?;
        Ok(linked)
    }
    .await;
    if let Err(e) = linked {
        tracing::warn!(error = %e, "linking the purchase to analytics failed");
    }
}

// ---------------------------------------------------------------------------------------
// The fake gateway's "provider page" (`PAYMENTS_FAKE=1` only).

#[derive(Debug, Serialize, ToSchema)]
pub struct FakePayment {
    pub attempt_id: Uuid,
    pub order_number: String,
    pub amount: MoneyView,
    pub status: AttemptStatus,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FakePayInput {
    pub outcome: Outcome,
}

fn attempt_id(path: Result<Path<Uuid>, PathRejection>) -> Result<Uuid, Error> {
    path.map(|Path(id)| id).map_err(|_| Error::NotFound)
}

/// What the fake pay page shows. `404` unless `PAYMENTS_FAKE=1`.
#[utoipa::path(
    get,
    path = "/storefront/v1/checkout/fake-pay/{attempt}",
    tag = "storefront",
    params(StorefrontHeaders, super::orders::PayerHeaders, ("attempt" = Uuid, Path)),
    responses(
        (status = 200, body = FakePayment),
        (status = 403, description = "payment_not_allowed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn fake_pay_page(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    attempt: Result<Path<Uuid>, PathRejection>,
) -> Result<Response, Error> {
    let id = attempt_id(attempt)?;
    if s.checkout.payments.fake.is_none() {
        return Err(Error::NotFound);
    }
    let page = with_ctx(&s, &shopper, async |tx, ctx| {
        let a = payments::attempt(tx, id).await?;
        if a.method != payments::MethodKind::Fake {
            return Err(Error::NotFound);
        }
        // Like any payment: the order token alone is read-only (A4).
        if !super::orders::may_pay(tx, ctx, &headers, a.order_id).await? {
            return Err(Error::Forbidden {
                code: "payment_not_allowed",
            });
        }
        let o = commerce::orders::view(tx, a.order_id).await?;
        Ok(FakePayment {
            attempt_id: a.id,
            order_number: o.number,
            amount: commerce::money::Money::new(a.amount_minor, o.currency).view(ctx.fmt_locale()),
            status: a.status,
        })
    })
    .await?;
    Ok(no_store(Json(page).into_response()))
}

/// The fake pay page's Succeed/Fail: the fake provider signs an event and it is processed
/// exactly like `POST /webhooks/fake` (signature, amount and currency checked first).
#[utoipa::path(
    post,
    path = "/storefront/v1/checkout/fake-pay/{attempt}",
    tag = "storefront",
    params(StorefrontHeaders, super::orders::PayerHeaders, ("attempt" = Uuid, Path)),
    request_body = FakePayInput,
    responses(
        (status = 200, body = FakePayment),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "attempt_finished", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn fake_pay(
    shopper: Shopper,
    State(s): State<AppState>,
    headers: HeaderMap,
    attempt: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Response, Error> {
    let id = attempt_id(attempt)?;
    let input: FakePayInput = parse_json(&body)?;
    let Some(gateway) = s.checkout.payments.fake.as_ref() else {
        return Err(Error::NotFound);
    };
    let event = with_ctx(&s, &shopper, async |tx, ctx| {
        let a = payments::attempt(tx, id).await?;
        if a.method != payments::MethodKind::Fake {
            return Err(Error::NotFound);
        }
        // Like any payment: the order token alone is read-only (A4).
        if !super::orders::may_pay(tx, ctx, &headers, a.order_id).await? {
            return Err(Error::Forbidden {
                code: "payment_not_allowed",
            });
        }
        Ok(FakeEvent {
            id: Uuid::now_v7(),
            tenant_id: shopper.tenant_id,
            attempt_id: a.id,
            outcome: input.outcome,
            amount_minor: a.amount_minor,
            currency: a.currency,
        })
    })
    .await?;
    let raw = serde_json::to_vec(&event).map_err(|e| Error::Internal(e.to_string()))?;
    let signature = gateway.sign(&raw, Utc::now())?;
    crate::webhooks::fake_event(&s, &signature, &raw).await?;
    fake_pay_page(shopper, State(s), headers, Ok(Path(id))).await
}
