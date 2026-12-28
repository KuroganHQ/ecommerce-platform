//! Checkout and order placement (spec §8.2, §10.3, A3, A10, A12, A13, A15, A16, A20).
//!
//! The checkout state (contact, addresses, shipping method + pickup point, payment method)
//! lives on the cart, reached with the **checkout** capability; every change bumps the cart
//! `version`. [`view`] recomputes everything on every read: goods by `cart::priced`, live
//! shipping rates, the payment fee, and the totals by `pricing::price_cart`.
//!
//! [`place_order`] is one transaction (A12):
//! 1. `Idempotency-Key` per cart: a retry replays the stored result (with a fresh order token,
//!    tokens are never stored in plaintext);
//! 2. the cart row is locked; a converted cart is `409 order_already_placed` (one order per
//!    cart, backed by `orders_cart_unique`); the client's `version` and `total_minor` must
//!    match what it showed (`409 cart_changed` / `409 price_changed`);
//! 3. validation: legal checkboxes, email, addresses, ship-to country (A3), shipping method
//!    and pickup point, payment method (COD only with a COD shipping method, A16);
//! 4. re-price; unavailable lines or a coupon that no longer applies are `409`s;
//! 5. order number, order, lines and charges with their allocations (A15), addresses;
//! 6. stock reservations, in variant order so concurrent placements cannot deadlock (A13);
//! 7. coupon redemption (limits hold under the coupon row lock);
//! 8. the payment attempt (A10); COD orders are `confirmed` right away (A13/A16);
//! 9. optional consents that were ticked (A20), the answer about Heureka's review
//!    questionnaire (`heureka::capture`), the timeline, outbox `order.created`, the
//!    confirmation email; the cart becomes `converted`.
//!
//! Provider init runs after the commit (`payments::init`).

pub mod manual;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::mail::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::carriers::CarrierKind;
use crate::cart::{self, CartView, Priced, VatRow};
use crate::checkout_access;
use crate::company::{Company, CompanyInput, Sale, VatDecision, ViesAnswer, ViesCheck, ViesStatus};
use crate::consent::{self, ConsentChoice, ConsentPurpose, Purposes, Source, Subject};
use crate::content::{self, LegalType, PageKind};
use crate::customers::{self, AddressInput};
use crate::dispatch;
use crate::heureka;
use crate::idempotency;
use crate::inventory::{self, MovementRef};
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::money::MoneyView;
use crate::notifications::{self, Brand, Email, Template};
use crate::orders::status::{PaymentKind, order_on_placement};
use crate::orders::{self, MethodSnapshot, OrderView, PickupPoint};
use crate::payments::{self, MethodKind, Payments};
use crate::pricing::cart::{CartInput, ChargeKind, PricedCart, price_cart};
use crate::promotions::coupons;
use crate::shipping::{self, Carrier, PointList, ShippingMethod};
use crate::staff::normalize_email;
use crate::storefront::product::DeliveryEstimate;
use crate::storefront::{self, Context, PlatformLink, messages};
use crate::tax;
use crate::tenancy::CheckoutMode;

/// Idempotency operation of order placement (scoped to the cart).
const PLACE_OP: &str = "POST /checkout/place-order";
const VIES_ANSWER_HOLDS: chrono::Duration = chrono::Duration::hours(1);
const VIES_OUTAGE_HOLDS: chrono::Duration = chrono::Duration::minutes(5);
/// Order numbers start here (six digits; at most ten, they are the variable symbol, A25).
/// The first order number of a tenant.
pub const FIRST_NUMBER: i64 = 100_001;
const MAX_NOTE: usize = 1000;
pub(crate) const STAFF_ORDER_PAYMENT_DAYS: i64 = 7;

/// The Packeta pickup-point widget (spec §10.5): loaded on interaction on the checkout origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PacketaWidget {
    /// `library.js` of the widget (Packeta's, or the local mock).
    pub script_url: String,
    /// The widget's public API key.
    pub api_key: String,
}

/// Platform checkout settings.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub payments: Payments,
    pub packeta: Option<PacketaWidget>,
}

// ---------------------------------------------------------------------------------------
// Inputs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckoutAddress {
    pub name: String,
    #[serde(default)]
    pub company: Option<String>,
    pub street: String,
    pub city: String,
    pub postal_code: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
    #[serde(default)]
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactInput {
    pub email: String,
    #[serde(default)]
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddressesInput {
    pub billing: CheckoutAddress,
    /// Delivery address; `null` = the billing address.
    #[serde(default)]
    pub shipping: Option<CheckoutAddress>,
    /// Present when a company buys; the billing address then needs its `company` name.
    #[serde(default)]
    pub company: Option<CompanyInput>,
}

/// Customer details a checkout write adds or changes (C6). The order note is written with the
/// placement (`PlaceOrderInput::notes`, ruling P2-4), never here.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Details {
    Contact(ContactInput),
    Addresses(Box<AddressesInput>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ShippingInput {
    pub method_id: Uuid,
    /// Required for a method with `needs_pickup_point`.
    #[serde(default)]
    pub pickup_point: Option<PickupPoint>,
}

#[derive(Debug, Clone)]
pub enum PointCheck {
    Country(String),
    Listed(PickupPoint),
}

impl PointCheck {
    fn country(&self) -> &str {
        match self {
            Self::Country(country) => country,
            Self::Listed(point) => &point.country,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CouponChange {
    /// The code the customer typed; `null` removes the applied one.
    pub code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PaymentInput {
    pub method: MethodKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceOrderInput {
    /// The cart `version` the summary was shown for.
    pub version: i32,
    /// The total (minor units) the customer agreed to.
    pub total_minor: i64,
    /// Terms and conditions (required).
    pub accept_terms: bool,
    /// Information about the right of withdrawal (required).
    pub accept_withdrawal: bool,
    /// Optional, unchecked by default (A20).
    #[serde(default)]
    pub email_marketing: bool,
    /// Optional, unchecked by default (A20).
    #[serde(default)]
    pub review_invites: bool,
    /// The answer to `heureka` in the checkout: true = the buyer wants no questionnaire. Left out
    /// when the checkout did not offer the choice; the order is then not sent to Heureka.
    #[serde(default)]
    pub heureka_refused: Option<bool>,
    #[serde(default)]
    pub notes: Option<String>,
}

pub(crate) fn clean_address(a: &CheckoutAddress) -> Result<CheckoutAddress, Error> {
    let c = customers::clean(&AddressInput {
        name: a.name.clone(),
        company: a.company.clone(),
        street: a.street.clone(),
        city: a.city.clone(),
        postal_code: a.postal_code.clone(),
        country: a.country.clone(),
        phone: a.phone.clone(),
        is_default: false,
    })?;
    Ok(CheckoutAddress {
        name: c.name,
        company: c.company,
        street: c.street,
        city: c.city,
        postal_code: c.postal_code,
        country: c.country,
        phone: c.phone,
    })
}

fn clean_phone(phone: Option<&str>) -> Result<Option<String>, Error> {
    let Some(p) = phone.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    let ok = p.chars().count() <= 40
        && p.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')' | '/'))
        && p.chars().filter(char::is_ascii_digit).count() >= 6;
    if !ok {
        return Err(invalid("invalid_phone", "not a phone number"));
    }
    Ok(Some(p.to_owned()))
}

pub(crate) fn clean_pickup(p: &PickupPoint) -> Result<PickupPoint, Error> {
    let bad = || invalid("invalid_pickup_point", "the pickup point is incomplete");
    let text = |v: &str, max: usize| -> Result<String, Error> {
        let v = v.trim();
        if v.is_empty() || v.chars().count() > max || v.chars().any(char::is_control) {
            return Err(bad());
        }
        Ok(v.to_owned())
    };
    let id = p.id.trim();
    if !(1..=64).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(bad());
    }
    let country = p.country.trim().to_ascii_uppercase();
    if country.len() != 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(bad());
    }
    Ok(PickupPoint {
        id: id.to_owned(),
        name: text(&p.name, 200)?,
        street: text(&p.street, 200)?,
        city: text(&p.city, 100)?,
        zip: text(&p.zip, 20)?,
        country,
        takes_cash: None,
    })
}

// ---------------------------------------------------------------------------------------
// State

/// The checkout part of a cart row.
struct State {
    version: i32,
    email: Option<String>,
    phone: Option<String>,
    billing: Option<CheckoutAddress>,
    shipping: Option<CheckoutAddress>,
    shipping_method_id: Option<Uuid>,
    pickup_point: Option<PickupPoint>,
    payment_method: Option<MethodKind>,
    company: Option<Company>,
    vies_check: Option<ViesCheck>,
    pickup_country: Option<String>,
}

impl State {
    fn ship_to(&self) -> Option<&str> {
        let address = self.shipping.as_ref().or(self.billing.as_ref())?;
        Some(&address.country)
    }

    fn phone_refusal(&self, carrier: Carrier) -> Option<(&'static str, &'static str)> {
        let address = self.shipping.as_ref().or(self.billing.as_ref());
        let address = address.map_or(&None, |a| &a.phone);
        carrier.phone_refusal(carrier.phone_to_call([address, &self.phone]))
    }
}

async fn state(tx: &mut TenantTx, cart_id: Uuid) -> Result<State, Error> {
    let r = sqlx::query!(
        "SELECT version, email, phone, billing_address, shipping_address, shipping_method_id,
                pickup_point, payment_method, company, vies_check, pickup_country
         FROM carts WHERE id = $1",
        cart_id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(State {
        version: r.version,
        email: r.email,
        phone: r.phone,
        billing: from_json(r.billing_address)?,
        shipping: from_json(r.shipping_address)?,
        shipping_method_id: r.shipping_method_id,
        pickup_point: from_json(r.pickup_point)?,
        payment_method: r
            .payment_method
            .as_deref()
            .map(MethodKind::parse)
            .transpose()?,
        company: from_json(r.company)?,
        vies_check: from_json(r.vies_check)?,
        pickup_country: r.pickup_country,
    })
}

fn from_json<T: serde::de::DeserializeOwned>(v: Option<Value>) -> Result<Option<T>, Error> {
    v.map(serde_json::from_value)
        .transpose()
        .map_err(|e| Error::Internal(format!("stored checkout state: {e}")))
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, Error> {
    serde_json::to_value(v).map_err(|e| Error::Internal(e.to_string()))
}

/// The market's ship-to countries the tax profile covers (A3).
async fn ship_to_countries(tx: &mut TenantTx, ctx: &Context) -> Result<Vec<String>, Error> {
    let profile = tax::require(tx).await?;
    Ok(tax::destinations(&profile, &ctx.market.country_codes))
}

pub async fn set_isolated_details(
    tx: &mut TenantTx,
    ctx: &Context,
    token: &str,
    details: &Details,
) -> Result<cart::CartRef, Error> {
    let c = checkout_access::open_in(tx, ctx, token, CheckoutMode::Isolated).await?;
    write_details(tx, ctx, &c, details).await?;
    Ok(c)
}

pub async fn set_same_origin_details(
    tx: &mut TenantTx,
    ctx: &Context,
    token: &str,
    details: &Details,
) -> Result<String, Error> {
    let c = checkout_access::open_in(tx, ctx, token, CheckoutMode::SameOrigin).await?;
    write_details(tx, ctx, &c, details).await?;
    checkout_access::rotate(tx, ctx, token).await
}

async fn write_details(
    tx: &mut TenantTx,
    ctx: &Context,
    c: &cart::CartRef,
    details: &Details,
) -> Result<(), Error> {
    match details {
        Details::Contact(input) => set_contact(tx, c, input).await,
        Details::Addresses(input) => set_addresses(tx, ctx, c, input).await,
    }
}

async fn set_contact(
    tx: &mut TenantTx,
    cart: &cart::CartRef,
    input: &ContactInput,
) -> Result<(), Error> {
    let email = normalize_email(&input.email)?;
    let phone = clean_phone(input.phone.as_deref())?;
    sqlx::query!(
        "UPDATE carts SET email = $2, phone = $3, updated_at = now() WHERE id = $1",
        cart.id,
        email,
        phone
    )
    .execute(&mut **tx)
    .await?;
    cart::touch(tx, cart.id).await
}

/// Sets the addresses; the delivery country becomes the cart's ship-to country (VAT per
/// destination, A3) and must be one the market ships to.
async fn set_addresses(
    tx: &mut TenantTx,
    ctx: &Context,
    cart: &cart::CartRef,
    input: &AddressesInput,
) -> Result<(), Error> {
    let billing = clean_address(&input.billing)?;
    let shipping = input.shipping.as_ref().map(clean_address).transpose()?;
    let company = input
        .company
        .as_ref()
        .map(|c| Company::new(&billing.country, billing.company.as_deref(), c))
        .transpose()?;
    let ship_to = shipping.as_ref().unwrap_or(&billing).country.clone();
    let profile = tax::require(tx).await?;
    tax::check_ship_to(&profile, &ctx.market.country_codes, &ship_to)?;
    sqlx::query!(
        "UPDATE carts SET billing_address = $2, shipping_address = $3, ship_to_country = $4,
             company = $5,
             vies_check = CASE WHEN ship_to_country = $4 AND vies_check->>'vat_number' = $6
                               THEN vies_check END,
             updated_at = now()
         WHERE id = $1",
        cart.id,
        to_json(&billing)?,
        shipping.as_ref().map(to_json).transpose()?,
        ship_to,
        company.as_ref().map(to_json).transpose()?,
        company.as_ref().and_then(|c| c.vat_number.as_deref())
    )
    .execute(&mut **tx)
    .await?;
    cart::touch(tx, cart.id).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VatCheck {
    Addresses,
    Options,
    Placement,
}

pub async fn vat_number_to_check(
    tx: &mut TenantTx,
    ctx: &Context,
    cart_id: Uuid,
    when: VatCheck,
) -> Result<Option<String>, Error> {
    let st = state(tx, cart_id).await?;
    if st.company.is_none() {
        return Ok(None);
    }
    let method = selected_shipping(tx, ctx, &st).await?;
    let seller = tax::require(tx).await?;
    let Ok(number) = sale(&st, &seller, method.as_ref()).number_to_confirm() else {
        return Ok(None);
    };
    let known = st
        .vies_check
        .as_ref()
        .filter(|c| c.vat_number == number)
        .map(|c| &c.answer);
    let ask = match when {
        VatCheck::Addresses => known.is_none_or(|a| {
            a.status == ViesStatus::Unavailable && Utc::now() - a.checked_at > VIES_OUTAGE_HOLDS
        }),
        VatCheck::Options => known.is_none(),
        VatCheck::Placement => known.is_some_and(|a| {
            a.status == ViesStatus::Valid && Utc::now() - a.checked_at > VIES_ANSWER_HOLDS
        }),
    };
    Ok(ask.then(|| number.to_owned()))
}

pub async fn store_vies_answer(
    tx: &mut TenantTx,
    cart_id: Uuid,
    vat_number: &str,
    status: ViesStatus,
) -> Result<(), Error> {
    let check = ViesCheck {
        vat_number: vat_number.to_owned(),
        answer: ViesAnswer {
            status,
            checked_at: Utc::now(),
        },
    };
    sqlx::query!(
        "UPDATE carts SET vies_check = $2 WHERE id = $1 AND status = 'open'",
        cart_id,
        to_json(&check)?
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn sale<'a>(
    st: &'a State,
    seller: &'a tax::TaxProfile,
    method: Option<&ShippingMethod>,
) -> Sale<'a> {
    Sale {
        seller,
        company: st.company.as_ref(),
        ship_to: st
            .shipping
            .as_ref()
            .or(st.billing.as_ref())
            .map_or("", |a| a.country.as_str()),
        personal_pickup: method.is_some_and(|m| m.carrier == Carrier::PersonalPickup),
        pickup_point: method
            .filter(|m| m.carrier.needs_pickup_point())
            .map(|_| st.pickup_country.as_deref()),
    }
}

/// Selects a shipping method (and the pickup point for pickup carriers). A COD payment
/// selection is dropped when the new method does not allow COD.
pub async fn set_shipping(
    tx: &mut TenantTx,
    ctx: &Context,
    cart: &cart::CartRef,
    input: &ShippingInput,
    check: Option<&PointCheck>,
) -> Result<(), Error> {
    let st = state(tx, cart.id).await?;
    let chosen = input.pickup_point.as_ref();
    let method = offered_method(tx, ctx, input.method_id, st.ship_to(), chosen)
        .await?
        .ok_or_else(|| {
            invalid(
                "unknown_shipping_method",
                "this shipping method is not offered",
            )
        })?;
    let pickup = if method.carrier.needs_pickup_point() {
        let p = input.pickup_point.as_ref().ok_or_else(|| {
            invalid(
                "pickup_point_required",
                "choose a pickup point for this method",
            )
        })?;
        let mut p = match check {
            Some(PointCheck::Listed(listed)) => listed.clone(),
            Some(PointCheck::Country(_)) | None => clean_pickup(p)?,
        };
        if method.carrier.point_list().is_some() {
            p.takes_cash.get_or_insert(false);
        }
        if !ship_to_countries(tx, ctx).await?.contains(&p.country) {
            return Err(invalid(
                "ship_to_not_allowed",
                format!("the market does not ship to {}", p.country),
            ));
        }
        Some(p)
    } else {
        None
    };
    sqlx::query!(
        "UPDATE carts SET shipping_method_id = $2, pickup_point = $3,
             payment_method = CASE WHEN payment_method = 'cod' AND NOT $4 THEN NULL
                                   ELSE payment_method END,
             pickup_country = $5, updated_at = now()
         WHERE id = $1",
        cart.id,
        method.id,
        pickup.as_ref().map(to_json).transpose()?,
        cash_refusal(ctx, Some(&method), pickup.as_ref()).is_none(),
        check.filter(|_| pickup.is_some()).map(PointCheck::country)
    )
    .execute(&mut **tx)
    .await?;
    cart::touch(tx, cart.id).await
}

pub async fn set_payment(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    cart: &cart::CartRef,
    input: &PaymentInput,
) -> Result<(), Error> {
    let st = state(tx, cart.id).await?;
    let method = selected_shipping(tx, ctx, &st).await?;
    let option = payments::methods(tx, &settings.payments, ctx.market.id)
        .await?
        .into_iter()
        .find(|m| m.kind == input.method && m.enabled && m.available);
    if option.is_none() {
        return Err(invalid(
            "unknown_payment_method",
            "this payment method is not offered",
        ));
    }
    if input.method.is_cod()
        && let Some((code, detail)) = cash_refusal(ctx, method.as_ref(), st.pickup_point.as_ref())
    {
        return Err(invalid(code, detail));
    }
    sqlx::query!(
        "UPDATE carts SET payment_method = $2, updated_at = now() WHERE id = $1",
        cart.id,
        input.method.as_str()
    )
    .execute(&mut **tx)
    .await?;
    cart::touch(tx, cart.id).await
}

fn cash_refusal(
    ctx: &Context,
    method: Option<&ShippingMethod>,
    point: Option<&PickupPoint>,
) -> Option<(&'static str, &'static str)> {
    let Some(method) = method.filter(|m| m.cod_allowed) else {
        return Some((
            "cod_not_allowed",
            "cash on delivery is not possible with this shipping method",
        ));
    };
    let point = point.filter(|_| method.carrier.needs_pickup_point())?;
    let currency = ctx.market.currency.code();
    let collects =
        CarrierKind::of(method.carrier).is_none_or(|c| c.collects(&point.country, currency));
    (point.takes_cash == Some(false) || !collects).then_some((
        "cod_not_at_this_point",
        "this pickup point takes no cash on delivery",
    ))
}

pub async fn check_point_search(
    tx: &mut TenantTx,
    ctx: &Context,
    method_id: Uuid,
    country: &str,
) -> Result<PointList, Error> {
    let method = offered_method(tx, ctx, method_id, Some(country), None)
        .await?
        .ok_or_else(|| {
            invalid(
                "unknown_shipping_method",
                "this shipping method is not offered",
            )
        })?;
    let list = method.carrier.point_list().ok_or_else(|| {
        invalid(
            "no_point_list",
            "this shipping method has no list of pickup points",
        )
    })?;
    if !ship_to_countries(tx, ctx)
        .await?
        .iter()
        .any(|c| c == country)
    {
        return Err(invalid(
            "ship_to_not_allowed",
            "the market does not ship to this country",
        ));
    }
    Ok(list)
}

pub async fn listed_point(
    tx: &mut TenantTx,
    ctx: &Context,
    cart_id: Uuid,
) -> Result<Option<(PointList, PickupPoint)>, Error> {
    let st = state(tx, cart_id).await?;
    let method = selected_shipping(tx, ctx, &st).await?;
    let list = method.and_then(|m| m.carrier.point_list());
    Ok(list.zip(st.pickup_point))
}

pub async fn refresh_point_keeping_version(
    tx: &mut TenantTx,
    cart_id: Uuid,
    point: &PickupPoint,
) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE carts SET pickup_point = $2
         WHERE id = $1 AND status = 'open' AND pickup_point->>'id' = $3",
        cart_id,
        to_json(point)?,
        point.id
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn selected_shipping(
    tx: &mut TenantTx,
    ctx: &Context,
    st: &State,
) -> Result<Option<ShippingMethod>, Error> {
    let Some(id) = st.shipping_method_id else {
        return Ok(None);
    };
    offered_method(tx, ctx, id, st.ship_to(), st.pickup_point.as_ref()).await
}

async fn offered_method(
    tx: &mut TenantTx,
    ctx: &Context,
    id: Uuid,
    country: Option<&str>,
    point: Option<&PickupPoint>,
) -> Result<Option<ShippingMethod>, Error> {
    let offered = shipping::offered(tx, &ctx.market, country).await?;
    Ok(offered.into_iter().find(|m| m.id == id).map(|m| {
        let at_a_point = point.is_some() && m.carrier.needs_pickup_point();
        m.with_cash_in(ctx.market.currency, country.filter(|_| !at_a_point))
    }))
}

async fn offered(
    tx: &mut TenantTx,
    ctx: &Context,
    country: Option<&str>,
) -> Result<Vec<ShippingMethod>, Error> {
    let methods = shipping::offered(tx, &ctx.market, country).await?;
    Ok(methods
        .into_iter()
        .map(|m| m.with_cash_in(ctx.market.currency, country))
        .collect())
}

// ---------------------------------------------------------------------------------------
// The view

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShippingOption {
    pub id: Uuid,
    pub carrier: Carrier,
    pub name: String,
    pub description: Option<String>,
    /// The live rate for this cart; `null` when the cart cannot use the method (too heavy).
    pub price: Option<MoneyView>,
    pub cod_allowed: bool,
    pub cod_fee: MoneyView,
    /// A pickup point has to be chosen: from our list with `has_point_list`, else in the widget.
    pub needs_pickup_point: bool,
    /// The points are searched with `/checkout/pickup-points`.
    pub has_point_list: bool,
    /// When an order placed now arrives (or is ready to collect). `null` when the shop entered no
    /// days for the method, or when an item still has to come from the supplier.
    pub delivery: Option<DeliveryEstimate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PaymentOption {
    pub kind: MethodKind,
    pub name: String,
    /// The ways to pay behind an online payment, in words: `Card payment, Apple Pay, BLIK`.
    pub ways: Option<String>,
    /// The fee charged with this method (COD: the shipping method's COD fee).
    pub fee: MoneyView,
    /// False when it cannot be chosen with the current shipping method (COD).
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Totals {
    pub subtotal: MoneyView,
    pub discount: MoneyView,
    pub shipping: MoneyView,
    pub payment_fee: MoneyView,
    pub vat: Vec<VatRow>,
    pub vat_total: MoneyView,
    pub total: MoneyView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Legal {
    pub terms_url: String,
    pub withdrawal_url: String,
    pub privacy_url: String,
    /// Recorded with the optional consents (A20).
    pub text_version: String,
}

/// Everything the one-page checkout renders. Recomputed on every read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CheckoutView {
    pub cart: CartView,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub billing_address: Option<CheckoutAddress>,
    pub shipping_address: Option<CheckoutAddress>,
    /// The company that buys; `null` for a private buyer.
    pub company: Option<Company>,
    /// How this checkout is taxed and why. When exempt, the prices, fees and totals are without VAT.
    pub vat_decision: VatDecision,
    /// A3: where this market delivers.
    pub ship_to_countries: Vec<String>,
    pub shipping_methods: Vec<ShippingOption>,
    pub shipping_method_id: Option<Uuid>,
    pub pickup_point: Option<PickupPoint>,
    pub packeta: Option<PacketaWidget>,
    pub payment_methods: Vec<PaymentOption>,
    pub payment_method: Option<MethodKind>,
    pub totals: Totals,
    pub legal: Legal,
    /// The Heureka that asks the buyer for a review after the order, unless they refuse here;
    /// `null` while the service is off for the market.
    pub heureka: Option<heureka::Country>,
    /// What is still missing before the order can be placed (`email`, `billing_address`,
    /// `shipping_method`, `pickup_point`, `phone`, `payment_method`, `cart_unavailable`).
    pub missing: Vec<String>,
}

/// The priced checkout: goods, the selected method's rate and the payment fee.
struct Computed {
    priced: Priced,
    full: PricedCart,
    subtotal_minor: i64,
    method: Option<ShippingMethod>,
    shipping_minor: Option<i64>,
    vat: VatDecision,
}

impl Computed {
    fn fee(&self, gross_minor: i64) -> Result<i64, Error> {
        if self.vat.treatment.is_standard() {
            return Ok(gross_minor);
        }
        let priced = price_cart(&CartInput {
            payment_fee_minor: Some(gross_minor),
            ..self.priced.input.clone()
        })?;
        Ok(charge(&priced.without_vat(), ChargeKind::PaymentFee))
    }
}

async fn compute(
    tx: &mut TenantTx,
    ctx: &Context,
    cart_id: Uuid,
    st: &State,
) -> Result<Computed, Error> {
    let mut priced = cart::priced(tx, ctx, cart_id).await?;
    let method = selected_shipping(tx, ctx, st).await?;
    let mut vat =
        sale(st, &tax::require(tx).await?, method.as_ref()).decide(st.vies_check.as_ref());
    if vat.treatment.is_standard() {
        vat.country.clone_from(&priced.vat_country);
    }
    let shipping_minor = method
        .as_ref()
        .and_then(|m| m.quote(priced.goods_minor, priced.weight_g));
    let fee_minor = match (st.payment_method, &method) {
        (Some(MethodKind::Cod), Some(m)) if m.cod_allowed => Some(m.cod_fee_minor),
        _ => None,
    };
    let mut full = price_cart(&CartInput {
        shipping_minor,
        payment_fee_minor: fee_minor,
        ..priced.input.clone()
    })?;
    let mut subtotal_minor = priced.goods_before_coupon;
    if !vat.treatment.is_standard() {
        full = full.without_vat();
        subtotal_minor = full.lines.iter().map(|l| l.base_minor).sum();
        cart::show_without_vat(ctx, &mut priced)?;
    }
    let mut c = Computed {
        priced,
        full,
        subtotal_minor,
        method,
        shipping_minor: None,
        vat,
    };
    c.shipping_minor = shipping_minor.map(|s| c.fee(s)).transpose()?;
    Ok(c)
}

fn charge(full: &PricedCart, kind: ChargeKind) -> i64 {
    full.charges
        .iter()
        .find(|c| c.kind == kind)
        .map_or(0, |c| c.gross_minor)
}

fn goods_discount(full: &PricedCart) -> i64 {
    full.lines.iter().map(|l| l.discount_minor).sum()
}

async fn legal(tx: &mut TenantTx, ctx: &Context) -> Result<Legal, Error> {
    let published = storefront::content::legal_pages(tx, ctx).await?;
    let url = |kind: LegalType| match published.iter().find(|(k, _)| *k == kind) {
        Some((_, page)) => ctx.url(&page.href),
        None => ctx.page_url(&PageKind::Legal.path(content::legal::slug(&ctx.locale, kind))),
    };
    Ok(Legal {
        terms_url: url(LegalType::Terms),
        withdrawal_url: url(LegalType::Withdrawal),
        privacy_url: url(LegalType::Privacy),
        text_version: consent::TEXT_VERSION.into(),
    })
}

pub(crate) fn payment_name(ctx: &Context, m: &payments::PaymentMethod) -> String {
    let own = serde_json::to_value(&m.name_i18n)
        .ok()
        .and_then(|v| ctx.text(&v));
    own.unwrap_or_else(|| {
        messages::text(&ctx.locale, &format!("payment.{}", m.kind.as_str())).to_owned()
    })
}

pub(crate) fn i18n_text(ctx: &Context, v: &BTreeMap<String, String>) -> Option<String> {
    serde_json::to_value(v).ok().and_then(|v| ctx.text(&v))
}

/// The checkout of the cart behind `cart`.
pub async fn view(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    cart: &cart::CartRef,
) -> Result<CheckoutView, Error> {
    let st = state(tx, cart.id).await?;
    let c = compute(tx, ctx, cart.id, &st).await?;
    let methods = offered(tx, ctx, st.ship_to()).await?;
    let promises =
        methods.iter().any(|m| m.delivery_days.is_some()) && cart::all_on_hand(tx, cart.id).await?;
    let calendar = dispatch::get(tx).await?;
    let shipping_methods = methods
        .iter()
        .map(|m| {
            let quote = m.quote(c.priced.goods_minor, c.priced.weight_g);
            Ok(ShippingOption {
                id: m.id,
                carrier: m.carrier,
                name: i18n_text(ctx, &m.name_i18n).unwrap_or_default(),
                description: i18n_text(ctx, &m.description_i18n),
                price: quote.map(|p| c.fee(p).map(|p| ctx.money(p))).transpose()?,
                cod_allowed: m.cod_allowed,
                cod_fee: ctx.money(c.fee(m.cod_fee_minor)?),
                needs_pickup_point: m.carrier.needs_pickup_point(),
                has_point_list: m.carrier.point_list().is_some(),
                delivery: m
                    .delivery_days
                    .filter(|_| promises && quote.is_some())
                    .map(|d| d.ordered_at(ctx.now, &calendar)),
            })
        })
        .collect::<Result<_, Error>>()?;
    let cod_fee = c.fee(c.method.as_ref().map_or(0, |s| s.cod_fee_minor))?;
    let mut payment_methods = Vec::new();
    for m in payments::methods(tx, &settings.payments, ctx.market.id).await? {
        if !m.enabled || !m.available {
            continue;
        }
        let ways = m.kind.ways(tx, ctx.market.currency, &ctx.locale).await?;
        payment_methods.push(PaymentOption {
            kind: m.kind,
            name: payment_name(ctx, &m),
            ways: (!ways.is_empty()).then(|| ways.join(", ")),
            fee: ctx.money(if m.kind.is_cod() { cod_fee } else { 0 }),
            selectable: !m.kind.is_cod()
                || cash_refusal(ctx, c.method.as_ref(), st.pickup_point.as_ref()).is_none(),
        });
    }
    let mut missing = Vec::new();
    if st.email.is_none() {
        missing.push("email");
    }
    if st.billing.is_none() {
        missing.push("billing_address");
    }
    match &c.method {
        None => missing.push("shipping_method"),
        Some(m) if m.carrier.needs_pickup_point() && st.pickup_point.is_none() => {
            missing.push("pickup_point");
        }
        Some(_) if c.shipping_minor.is_none() => missing.push("shipping_method"),
        Some(_) => {}
    }
    if c.method
        .as_ref()
        .is_some_and(|m| st.phone_refusal(m.carrier).is_some())
    {
        missing.push("phone");
    }
    if st.payment_method.is_none() {
        missing.push("payment_method");
    }
    if c.priced.lines.iter().any(|l| !l.available) || c.priced.lines.is_empty() {
        missing.push("cart_unavailable");
    }
    let full = &c.full;
    // WP12: the tenant's own Packeta key replaces the platform's widget key.
    let tenant_key = crate::carriers::packeta_public_key(tx).await?;
    let packeta = settings.packeta.clone().map(|mut w| {
        if let Some(k) = tenant_key {
            w.api_key = k;
        }
        w
    });
    Ok(CheckoutView {
        cart: c.priced.view.clone(),
        email: st.email,
        phone: st.phone,
        billing_address: st.billing,
        shipping_address: st.shipping,
        company: st.company,
        vat_decision: c.vat,
        ship_to_countries: ship_to_countries(tx, ctx).await?,
        shipping_methods,
        shipping_method_id: c.method.as_ref().map(|m| m.id),
        pickup_point: st.pickup_point,
        packeta,
        payment_methods,
        payment_method: st.payment_method,
        totals: Totals {
            subtotal: ctx.money(c.subtotal_minor),
            discount: ctx.money(goods_discount(full)),
            shipping: ctx.money(charge(full, ChargeKind::Shipping)),
            payment_fee: ctx.money(charge(full, ChargeKind::PaymentFee)),
            vat: full
                .vat_recap
                .iter()
                .map(|r| VatRow {
                    rate: r.tax_rate.to_string(),
                    net: ctx.money(r.net_minor),
                    vat: ctx.money(r.vat_minor),
                    gross: ctx.money(r.gross_minor),
                })
                .collect(),
            vat_total: ctx.money(full.vat_minor),
            total: ctx.money(full.total_minor),
        },
        legal: legal(tx, ctx).await?,
        heureka: heureka::offered(tx, ctx.market.id).await?,
        missing: missing.into_iter().map(str::to_owned).collect(),
    })
}

// ---------------------------------------------------------------------------------------
// Placement

/// What the placement returns (and, without the token, what an idempotent replay replays).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPlacement {
    order_id: Uuid,
    number: String,
    attempt_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub order_id: Uuid,
    pub number: String,
    pub attempt_id: Uuid,
    /// Order capability for `/o/<token>` (fresh on every call, A4).
    pub token: String,
    /// True when this was an idempotent replay of an earlier placement.
    pub replayed: bool,
    pub rotated_capability: Option<String>,
}

/// Who places the order.
#[derive(Debug, Clone, Default)]
pub struct Placer<'a> {
    /// The signed-in customer (checkout-origin session), if any.
    pub customer_id: Option<Uuid>,
    /// Salted client IP hash (consent evidence).
    pub ip_hash: Option<&'a [u8]>,
}

fn conflict(code: &'static str, detail: &str) -> Error {
    Error::Conflict {
        code,
        detail: detail.into(),
    }
}

fn reviewed_notes(version: i32, input: &PlaceOrderInput) -> Result<Option<String>, Error> {
    if version != input.version {
        return Err(conflict(
            "cart_changed",
            "the cart changed; review the order again",
        ));
    }
    if !input.accept_terms || !input.accept_withdrawal {
        return Err(invalid(
            "legal_consent_required",
            "accept the terms and the withdrawal information",
        ));
    }
    let notes = input
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    if notes.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTE) {
        return Err(invalid(
            "invalid_notes",
            "notes are at most 1000 characters",
        ));
    }
    Ok(notes)
}

pub(crate) async fn check_review(
    tx: &mut TenantTx,
    cart_id: Uuid,
    input: &PlaceOrderInput,
) -> Result<(), Error> {
    reviewed_notes(state(tx, cart_id).await?.version, input).map(drop)
}

async fn hold_market(tx: &mut TenantTx, ctx: &Context, cart_id: Uuid) -> Result<(), Error> {
    let now = sqlx::query!(
        "SELECT m.currency, m.country_codes, c.currency AS shown_currency
         FROM markets m JOIN carts c ON c.market_id = m.id
         WHERE m.id = $1 AND c.id = $2 FOR KEY SHARE OF m",
        ctx.market.id,
        cart_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if now.currency != ctx.market.currency.code()
        || now.shown_currency != now.currency
        || now.country_codes != ctx.market.country_codes
    {
        return Err(conflict(
            "price_changed",
            "the market changed; review the order again",
        ));
    }
    Ok(())
}

/// Places the order for the cart behind the checkout capability `token` (A12). `key` is the
/// client's `Idempotency-Key`, `request_hash` the hash of the request body.
#[allow(clippy::too_many_arguments)]
pub async fn place_order(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    token: &str,
    key: &str,
    request_hash: &str,
    input: &PlaceOrderInput,
    placer: &Placer<'_>,
) -> Result<Placement, Error> {
    idempotency::validate_key(key)?;
    let (cart_ref, open) = checkout_access::open_for_order(tx, ctx, token).await?;
    let op = format!("{PLACE_OP} cart:{}", cart_ref.id);
    if let Some(stored) = idempotency::begin(tx, &op, key, request_hash).await? {
        let s: StoredPlacement = serde_json::from_value(stored.body)
            .map_err(|e| Error::Internal(format!("stored placement: {e}")))?;
        return Ok(Placement {
            token: orders::issue_token(tx, s.order_id).await?,
            order_id: s.order_id,
            number: s.number,
            attempt_id: s.attempt_id,
            replayed: true,
            rotated_capability: None,
        });
    }
    if !open {
        return Err(conflict(
            "order_already_placed",
            "an order was already placed from this cart",
        ));
    }
    let st = state(tx, cart_ref.id).await?;
    let notes = reviewed_notes(st.version, input)?;
    let note_written = notes.is_some();
    let (stored, token) = place(
        tx,
        ctx,
        settings,
        &cart_ref,
        &st,
        Placing {
            agreed_total_minor: input.total_minor,
            notes,
            customer_id: placer.customer_id,
            by: PlacedBy::Shopper,
        },
    )
    .await?;
    if let Some(email) = &st.email {
        record_consents(tx, input, email, placer).await?;
    }
    if let Some(refused) = input.heureka_refused {
        heureka::capture(tx, ctx.market.id, stored.order_id, refused).await?;
    }
    let rotated_capability = checkout_access::convert(tx, ctx, &cart_ref, note_written).await?;
    idempotency::finish(tx, &op, key, 201, &to_json(&stored)?).await?;
    Ok(Placement {
        order_id: stored.order_id,
        number: stored.number,
        attempt_id: stored.attempt_id,
        token,
        replayed: false,
        rotated_capability,
    })
}

struct Placing<'a> {
    agreed_total_minor: i64,
    notes: Option<String>,
    customer_id: Option<Uuid>,
    by: PlacedBy<'a>,
}

#[derive(Clone, Copy)]
enum PlacedBy<'a> {
    Shopper,
    Staff(&'a str),
}

impl PlacedBy<'_> {
    fn is_staff(self) -> bool {
        matches!(self, Self::Staff(_))
    }
}

async fn place(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    cart: &cart::CartRef,
    st: &State,
    placing: Placing<'_>,
) -> Result<(StoredPlacement, String), Error> {
    hold_market(tx, ctx, cart.id).await?;

    // Validation (A3, §10.3 step 1).
    let missing = |what: &str| invalid("checkout_incomplete", format!("{what} is missing"));
    let email = st.email.clone().ok_or_else(|| missing("email"))?;
    let billing = st
        .billing
        .clone()
        .ok_or_else(|| missing("billing_address"))?;
    let delivery = st.shipping.clone();
    let ship_to = delivery.as_ref().unwrap_or(&billing).country.clone();
    let profile = tax::require(tx).await?;
    tax::check_ship_to(&profile, &ctx.market.country_codes, &ship_to)?;
    let kind = st.payment_method.ok_or_else(|| missing("payment_method"))?;
    let pay = payments::methods(tx, &settings.payments, ctx.market.id)
        .await?
        .into_iter()
        .find(|m| m.kind == kind && m.enabled && m.available)
        .ok_or_else(|| {
            conflict(
                "payment_method_unavailable",
                "choose another payment method",
            )
        })?;

    // Re-price (step 2) with the selected method's live rate.
    let c = compute(tx, ctx, cart.id, st).await?;
    let method = c.method.clone().ok_or_else(|| missing("shipping_method"))?;
    if method.carrier.needs_pickup_point() {
        let point = st
            .pickup_point
            .as_ref()
            .ok_or_else(|| missing("pickup_point"))?;
        if point.country != ship_to {
            return Err(invalid(
                "pickup_point_country",
                "the pickup point is in another country than the address",
            ));
        }
    }
    if let Some((code, detail)) = st.phone_refusal(method.carrier) {
        return Err(invalid(code, detail));
    }
    if kind.is_cod()
        && let Some((code, detail)) = cash_refusal(ctx, Some(&method), st.pickup_point.as_ref())
    {
        return Err(conflict(code, detail));
    }
    let shipping_minor = c.shipping_minor.ok_or_else(|| {
        conflict(
            "shipping_unavailable",
            "the shipping method cannot carry this cart",
        )
    })?;
    if c.priced.lines.is_empty() {
        return Err(conflict("cart_empty", "the cart is empty"));
    }
    if c.priced.lines.iter().any(|l| !l.available) {
        return Err(conflict(
            "cart_unavailable",
            "some items are no longer available",
        ));
    }
    // The coupon's own reason (`coupon_exhausted`, `coupon_min_subtotal`, ...) as a 409.
    if let Some((_, Err(reason))) = &c.priced.coupon {
        return Err(conflict(
            reason,
            "the coupon no longer applies to this order",
        ));
    }
    let full = &c.full;
    if full.total_minor != placing.agreed_total_minor {
        return Err(conflict(
            "price_changed",
            "the total changed; review the order again",
        ));
    }

    // Stock and coupon first, number and rows after: the per-tenant number row lock is
    // held only for the rest of the transaction. Lock order everywhere: cart, stock levels
    // (by variant), coupon, order number, so concurrent placements cannot deadlock.
    let order_id = crate::id::new_id();
    let now = Utc::now();
    let coupon = match &c.priced.coupon {
        Some((id, Ok(()))) => Some((*id, full.coupon_code.clone())),
        _ => None,
    };
    // Stock (A13): variant order, one movement per variant and order (replays are no-ops).
    let mut units: BTreeMap<Uuid, i32> = BTreeMap::new();
    for l in &c.priced.lines {
        *units.entry(l.variant_id).or_default() += i32::try_from(l.quantity).unwrap_or(i32::MAX);
    }
    let ref_id = order_id.to_string();
    let movement = MovementRef {
        ref_type: "order",
        ref_id: &ref_id,
    };
    for (variant, qty) in units {
        inventory::reserve(tx, &movement, variant, qty).await?;
    }

    // Coupon (A12: limits checked under the coupon row lock). Per-customer limits count by
    // email, the identity every order has.
    if let Some((coupon_id, _)) = &coupon {
        coupons::redeem(tx, *coupon_id, &email, &ref_id, now).await?;
    }

    // The order (steps 5-6 of §10.3, A15 allocations persisted).
    let number = sqlx::query_scalar!(
        "INSERT INTO order_numbers (tenant_id, last) VALUES ($1, $2)
         ON CONFLICT (tenant_id) DO UPDATE SET last = order_numbers.last + 1
         RETURNING last",
        tx.tenant_id(),
        FIRST_NUMBER
    )
    .fetch_one(&mut **tx)
    .await?;
    let payment_kind = if kind.is_cod() {
        PaymentKind::CashOnDelivery
    } else {
        PaymentKind::Prepaid
    };
    let (status, _) = order_on_placement(payment_kind);
    let expires_at: Option<DateTime<Utc>> = if kind.is_cod() {
        None
    } else if placing.by.is_staff() {
        Some(now + chrono::Duration::days(STAFF_ORDER_PAYMENT_DAYS))
    } else {
        pay.timeout().map(|t| now + t)
    };
    let snapshot = MethodSnapshot {
        id: method.id,
        carrier: method.carrier,
        name: i18n_text(ctx, &method.name_i18n).unwrap_or_default(),
        price_minor: shipping_minor,
    };
    sqlx::query!(
        "INSERT INTO orders (id, tenant_id, number, market_id, cart_id, customer_id, email, phone,
             locale, currency, status, payment_status, fulfillment_status, ship_to_country,
             vat_payer, subtotal_minor, discount_minor, shipping_minor, payment_fee_minor,
             tax_minor, rounding_minor, total_minor, vat_recap, coupon_id, coupon_code,
             shipping_method_id, shipping_method_snapshot, payment_method, pickup_point, notes,
             payment_expires_at, placed_at, company, vat_decision)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'unpaid', 'unfulfilled', $12, $13,
                 $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29,
                 $30, $31, $32)",
        order_id,
        tx.tenant_id(),
        number,
        ctx.market.id,
        cart.id,
        placing.customer_id,
        email,
        st.phone,
        ctx.locale,
        ctx.market.currency.code(),
        status.as_str(),
        ship_to,
        c.priced.vat_country.is_some(),
        c.subtotal_minor,
        goods_discount(full),
        charge(full, ChargeKind::Shipping),
        charge(full, ChargeKind::PaymentFee),
        full.vat_minor,
        charge(full, ChargeKind::Rounding),
        full.total_minor,
        to_json(&full.vat_recap)?,
        coupon.as_ref().map(|c| c.0),
        coupon.as_ref().and_then(|c| c.1.clone()),
        method.id,
        to_json(&snapshot)?,
        kind.as_str(),
        st.pickup_point
            .as_ref()
            .filter(|_| method.carrier.needs_pickup_point())
            .map(to_json)
            .transpose()?,
        placing.notes,
        expires_at,
        now,
        st.company.as_ref().map(to_json).transpose()?,
        to_json(&c.vat)?
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        if crate::unique_violation(&e) {
            conflict(
                "order_already_placed",
                "an order was already placed from this cart",
            )
        } else {
            e.into()
        }
    })?;
    let by_line: BTreeMap<Uuid, &crate::pricing::cart::PricedLine> =
        full.lines.iter().map(|l| (l.id, l)).collect();
    for (position, meta) in c.priced.lines.iter().enumerate() {
        let pl = by_line
            .get(&meta.id)
            .ok_or_else(|| Error::Internal("priced line missing".into()))?;
        sqlx::query!(
            "INSERT INTO order_lines (id, tenant_id, order_id, position, variant_id, product_id,
                 sku, name, options_label, quantity, unit_gross_minor, base_minor, discount_minor,
                 total_minor, tax_rate, tax_minor, net_minor)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
            crate::id::new_id(),
            tx.tenant_id(),
            order_id,
            i32::try_from(position).unwrap_or(i32::MAX),
            meta.variant_id,
            meta.product_id,
            meta.sku,
            meta.name,
            meta.label,
            i32::try_from(pl.quantity).unwrap_or(i32::MAX),
            pl.unit_price_minor,
            pl.base_minor,
            pl.discount_minor,
            pl.gross_minor,
            pl.tax_rate.to_string(),
            pl.vat_minor,
            pl.net_minor
        )
        .execute(&mut **tx)
        .await?;
    }
    for ch in &full.charges {
        sqlx::query!(
            "INSERT INTO order_charges (tenant_id, order_id, kind, base_minor, discount_minor,
                 total_minor, tax_minor, net_minor, portions)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            tx.tenant_id(),
            order_id,
            match ch.kind {
                ChargeKind::Shipping => "shipping",
                ChargeKind::PaymentFee => "payment_fee",
                ChargeKind::Rounding => "rounding",
            },
            ch.base_minor,
            ch.discount_minor,
            ch.gross_minor,
            ch.vat_minor,
            ch.net_minor,
            to_json(&ch.portions)?
        )
        .execute(&mut **tx)
        .await?;
    }
    for (kind_name, a) in [("billing", Some(&billing)), ("shipping", delivery.as_ref())] {
        let Some(a) = a else { continue };
        sqlx::query!(
            "INSERT INTO order_addresses (tenant_id, order_id, kind, name, company, street, city,
                 postal_code, country, phone)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            tx.tenant_id(),
            order_id,
            kind_name,
            a.name,
            a.company,
            a.street,
            a.city,
            a.postal_code,
            a.country,
            a.phone
        )
        .execute(&mut **tx)
        .await?;
    }

    // Payment attempt (A10); a bank transfer gets its account, variable symbol and QR (A25).
    let bank = if kind == MethodKind::BankTransfer {
        Some(
            payments::bank::prepare(
                tx,
                ctx.market.id,
                number,
                full.total_minor,
                ctx.market.currency.code(),
                &ctx.shop_name,
            )
            .await?,
        )
    } else {
        None
    };
    let attempt_id = payments::create_attempt(
        tx,
        order_id,
        None,
        kind,
        full.total_minor,
        ctx.market.currency.code(),
        expires_at,
        bank.as_ref(),
    )
    .await?;

    // Timeline, consents, outbox, email.
    let (actor, terms_event) = match placing.by {
        PlacedBy::Shopper => ("customer", "legal_accepted"),
        PlacedBy::Staff(id) => (id, "terms_sent"),
    };
    orders::event(
        tx,
        order_id,
        "placed",
        &json!({ "number": number.to_string(), "total_minor": full.total_minor,
                 "payment_method": kind, "attempt_id": attempt_id, "status": status }),
        actor,
    )
    .await?;
    let terms = json!({ "terms": true, "withdrawal_information": true,
                        "text_version": consent::TEXT_VERSION });
    orders::event(tx, order_id, terms_event, &terms, actor).await?;
    platform::queue::publish(
        &mut **tx,
        orders::CREATED_EVENT,
        &json!({ "order_id": order_id, "number": number.to_string(),
                 "total_minor": full.total_minor, "currency": ctx.market.currency.code() }),
    )
    .await?;
    let token = if placing.by.is_staff() && kind.is_online() {
        orders::issue_payment_token(tx, order_id).await?
    } else {
        orders::issue_token(tx, order_id).await?
    };
    let view = orders::view(tx, order_id).await?;
    send_confirmation(tx, ctx, &view, &token, placing.by).await?;
    Ok((
        StoredPlacement {
            order_id,
            number: number.to_string(),
            attempt_id,
        },
        token,
    ))
}

/// A20: the optional checkboxes are unchecked by default; only a ticked one is a choice, so
/// only those are recorded (for the email address and the signed-in customer).
async fn record_consents(
    tx: &mut TenantTx,
    input: &PlaceOrderInput,
    email: &str,
    placer: &Placer<'_>,
) -> Result<(), Error> {
    let purposes = Purposes {
        email_marketing: input.email_marketing.then_some(true),
        review_invites: input.review_invites.then_some(true),
        ..Purposes::default()
    };
    if purposes.get(ConsentPurpose::EmailMarketing).is_none()
        && purposes.get(ConsentPurpose::ReviewInvites).is_none()
    {
        return Ok(());
    }
    let choice = ConsentChoice {
        purposes,
        text_version: consent::TEXT_VERSION.into(),
        source: Source::Checkout,
    };
    consent::record(
        tx,
        &Subject::Email(email.to_owned()),
        &choice,
        placer.ip_hash,
    )
    .await?;
    if let Some(customer) = placer.customer_id {
        consent::record(tx, &Subject::Customer(customer), &choice, placer.ip_hash).await?;
    }
    Ok(())
}

pub(crate) fn mail_text(locale: &str, key: &str) -> String {
    notifications::label(locale, key)
}

/// The order summary every order email shows (`order.mjml`).
pub(crate) fn order_vars(o: &OrderView, url: String) -> Value {
    let l = o.locale.as_str();
    let mut totals = vec![
        json!({ "label": mail_text(l, "order_confirmation.subtotal"), "amount": o.subtotal.formatted }),
    ];
    if o.discount.amount_minor > 0 {
        totals.push(json!({ "label": mail_text(l, "order_confirmation.discount"), "amount": format!("−{}", o.discount.formatted) }));
    }
    totals.push(json!({ "label": mail_text(l, "order_confirmation.shipping"), "amount": o.shipping_total.formatted }));
    if o.payment_fee.amount_minor != 0 {
        totals.push(json!({ "label": mail_text(l, "order_confirmation.payment_fee"), "amount": o.payment_fee.formatted }));
    }
    if o.rounding.amount_minor != 0 {
        totals.push(json!({ "label": mail_text(l, "order_confirmation.rounding"), "amount": o.rounding.formatted }));
    }
    json!({
        "number": o.number,
        "lines": o.lines.iter().map(|x| json!({
            "name": x.name, "detail": x.options_label, "quantity": x.quantity,
            "total": x.total.formatted,
        })).collect::<Vec<_>>(),
        "totals": totals,
        "total": o.total.formatted,
        "url": url,
    })
}

pub(crate) fn due(o: &OrderView) -> Option<String> {
    o.payment
        .expires_at
        .map(prague::date)
        .map(|d| match o.locale.as_str() {
            "en" => d.format("%Y-%m-%d").to_string(),
            _ => d.format("%-d. %-m. %Y").to_string(),
        })
}

/// Bank-transfer instructions for `bank_transfer.mjml` (null for other methods).
pub(crate) fn bank_vars(o: &OrderView) -> Value {
    let Some(b) = &o.payment.bank_transfer else {
        return Value::Null;
    };
    json!({
        "iban": b.iban, "bic": b.bic, "account_name": b.account_name,
        "variable_symbol": b.variable_symbol, "amount": b.amount.formatted,
        "message": b.message, "qr_svg": b.qr_svg, "due": due(o),
    })
}

/// The order confirmation (lines, totals, VAT recap, delivery, payment), in the order's
/// locale. `sensitive`: the body carries the order capability link, so it is dropped once the
/// message is final (like sign-in links).
async fn send_confirmation(
    tx: &mut TenantTx,
    ctx: &Context,
    o: &OrderView,
    token: &str,
    by: PlacedBy<'_>,
) -> Result<(), Error> {
    let l = o.locale.as_str();
    let point = o
        .shipping
        .pickup_point
        .as_ref()
        .map(|p| format!("{}, {}, {} {}", p.name, p.street, p.zip, p.city));
    let address = o
        .shipping_address
        .as_ref()
        .or(o.billing_address.as_ref())
        .map(|a| {
            format!(
                "{}, {}, {} {}, {}",
                a.name, a.street, a.postal_code, a.city, a.country
            )
        });
    let links = storefront::links(tx, ctx).await?;
    let legal = if by.is_staff() {
        Some(legal(tx, ctx).await?)
    } else {
        None
    };
    let vars = json!({
        "order": order_vars(o, links.href(PlatformLink::Order(token))),
        "vat": o.vat.iter().map(|r| json!({
            "rate": r.rate, "net": r.net.formatted, "vat": r.vat.formatted,
        })).collect::<Vec<_>>(),
        "vat_exempt": o.vat_decision.as_ref().is_some_and(|d| !d.treatment.is_standard()),
        "shipping": {
            "method": o.shipping.name,
            "pickup_point": point,
            "address": if point.is_some() { None } else { address },
        },
        "payment": {
            "method": mail_text(l, &format!("payment.{}", o.payment.method.as_str())),
            "bank_transfer": o.payment.method == MethodKind::BankTransfer,
            "cod": o.payment.method == MethodKind::Cod,
        },
        "bank": bank_vars(o),
        "pay_until": due(o).filter(|_| by.is_staff() && o.payment.method.is_online()),
        "legal": legal,
    });
    let brand = Brand::load(tx, ctx.base_url.clone()).await?;
    notifications::enqueue(
        tx,
        &brand,
        Email {
            template: Template::OrderConfirmation,
            stream: Stream::Transactional,
            to: &o.email,
            locale: l,
            vars,
            idempotency_key: format!("order_confirmation:{}", o.id),
            sensitive: true,
        },
    )
    .await?;
    Ok(())
}

/// Bank-transfer reminders (spec §10.3: day 3 and day 6 of the default 7-day window): each
/// due reminder is claimed under the order lock and its email enqueued in the same
/// transaction, with a fresh order link. Returns how many were sent.
pub async fn send_payment_reminders(
    db: &sqlx::PgPool,
    urls: &crate::storefront::PublicUrls,
    max: i32,
) -> Result<usize, Error> {
    let mut sent = 0;
    for due in payments::bank::due_reminders(db, max).await? {
        let mut tx = platform::db::tenant_tx(db, due.tenant_id).await?;
        let Some((order_id, n)) =
            payments::bank::claim_reminder(&mut tx, due.attempt_id, Utc::now()).await?
        else {
            continue;
        };
        let o = match orders::view(&mut tx, order_id).await {
            Err(Error::Internal(error)) => {
                tracing::warn!(%order_id, %error, "payment reminder left out");
                continue;
            }
            o => o?,
        };
        let market = sqlx::query_scalar!("SELECT market_id FROM orders WHERE id = $1", order_id)
            .fetch_one(&mut *tx)
            .await?;
        let mut ctx =
            storefront::context(&mut tx, urls, market, Some(&o.locale), Utc::now()).await?;
        ctx.origin = orders::origin(&mut tx, order_id).await?;
        let links = storefront::links(&mut tx, &ctx).await?;
        let token = orders::issue_token(&mut tx, order_id).await?;
        let brand = Brand::load(&mut tx, ctx.base_url.clone()).await?;
        notifications::enqueue(
            &mut tx,
            &brand,
            Email {
                template: Template::PaymentReminder,
                stream: Stream::Transactional,
                to: &o.email,
                locale: &o.locale,
                vars: json!({
                    "order": order_vars(&o, links.href(PlatformLink::Order(&token))),
                    "bank": bank_vars(&o),
                    "reminder": n,
                }),
                idempotency_key: format!("payment_reminder:{}:{n}", due.attempt_id),
                sensitive: true,
            },
        )
        .await?;
        tx.commit().await?;
        sent += 1;
    }
    Ok(sent)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CheckoutReceipt {
    /// Selects the clean order page `/o/<order id>`; not a credential.
    pub order_id: Uuid,
    pub number: String,
    /// The checkout's own confirmation email, frozen at placement.
    pub email: String,
    /// An online payment (Stripe, the fake gateway) is not completed yet.
    pub payment_due: bool,
    /// The checkout was linked to an account, but the account origin vouched for no account or
    /// another one, so the order belongs to no account (A2.4).
    pub placed_as_guest: bool,
}

pub async fn receipt(
    tx: &mut TenantTx,
    ctx: &Context,
    token: &str,
) -> Result<CheckoutReceipt, Error> {
    let c = checkout_access::converted(tx, ctx, token).await?;
    let online = MethodKind::ALL.into_iter().filter(|m| m.is_online());
    let online: Vec<String> = online.map(|m| m.as_str().to_owned()).collect();
    sqlx::query_as!(
        CheckoutReceipt,
        r#"SELECT o.id AS order_id, o.number::text AS "number!", c.email AS "email!",
                  (o.payment_method = ANY($2)
                   AND o.payment_status IN ('unpaid', 'failed', 'expired')) AS "payment_due!",
                  EXISTS (SELECT 1 FROM checkout_placements p
                          WHERE p.cart_id = c.id AND p.as_guest) AS "placed_as_guest!"
           FROM orders o JOIN carts c ON c.id = o.cart_id
           WHERE o.cart_id = $1 AND c.email IS NOT NULL"#,
        c.id,
        &online
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)
}

/// The order behind a capability token (the `/o/<token>` page).
pub async fn order_by_token(tx: &mut TenantTx, token: &str) -> Result<OrderView, Error> {
    let id = orders::by_token(tx, token).await?;
    orders::view(tx, id).await
}

pub(crate) async fn due_orders(db: &sqlx::PgPool, max: i32) -> Result<Vec<(Uuid, Uuid)>, Error> {
    let due = sqlx::query!(
        r#"SELECT tenant_id AS "tenant_id!", order_id AS "order_id!"
           FROM platform.due_payment_expiries($1)"#,
        max
    )
    .fetch_all(db)
    .await?;
    Ok(due.into_iter().map(|d| (d.tenant_id, d.order_id)).collect())
}

pub(crate) async fn expire(
    tx: &mut TenantTx,
    o: &mut orders::OrderRow,
    urls: &crate::storefront::PublicUrls,
) -> Result<(), Error> {
    orders::expire_unpaid(tx, o, "system").await?;
    orders::mail::send(
        tx,
        urls,
        o.id,
        Template::OrderCancelled,
        json!({ "reason": "expired", "refund": false }),
        format!("order_cancelled:{}", o.id),
        &[],
    )
    .await
}
