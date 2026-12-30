//! Orders (spec §7.3, §10.6, A4, A10, A13, A15). Placement lives in `commerce::checkout`;
//! this module owns the order row's lifecycle (every status change goes through the WP9
//! machines in [`status`] and writes an `order_events` row), the order capability tokens and
//! the read models (the customer's order page, the account list, the admin list and detail).

pub mod export;
pub mod mail;
pub mod status;

use std::collections::HashMap;
use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::capability;
use crate::cart::VatRow;
use crate::company::{Company, VatDecision};
use crate::inventory::{self, MovementRef};
use crate::list_filter::{check_amounts, check_text, check_values, days, names};
use crate::markets::invalid;
use crate::money::{Currency, Locale, Money, MoneyView};
use crate::order_edits::{self, WaitingChange};
use crate::payments::deadline;
use crate::payments::{self, Attempt, AttemptStatus, MethodKind};
use crate::pricing::cart::{ChargeKind, VatRecapRow};
use crate::promotions::coupons;
use crate::shipping::Carrier;
use status::{
    FulfillmentStatus, OrderCommand, OrderStatus, PaymentCommand, PaymentEvent, PaymentStatus,
    order_transition, payment_transition,
};

/// A4: order capability tokens are valid for 90 days.
pub const TOKEN_DAYS: i64 = 90;

/// Outbox events (§8.5). Payload: `{order_id, number}` (+ `total_minor`, `currency`).
pub const CREATED_EVENT: &str = "order.created";
pub const PAID_EVENT: &str = "order.paid";
pub const CANCELLED_EVENT: &str = "order.cancelled";
/// Published by fulfillment (WP12) and refunds (WP11/12); webhooks already offer them.
pub const SHIPPED_EVENT: &str = "order.shipped";
pub const REFUNDED_EVENT: &str = "order.refunded";
/// A10: money arrived for an expired/cancelled order; a refund task for WP11/12.
pub const EXCEPTION_EVENT: &str = "order.exception";

/// Appends to the order's timeline.
pub async fn event(
    tx: &mut TenantTx,
    order_id: Uuid,
    kind: &str,
    data: &Value,
    actor: &str,
) -> Result<(), Error> {
    sqlx::query!(
        "INSERT INTO order_events (id, tenant_id, order_id, kind, data, actor)
         VALUES ($1, $2, $3, $4, $5, $6)",
        crate::id::new_id(),
        tx.tenant_id(),
        order_id,
        kind,
        data,
        actor
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The exact shop origin the order's checkout was bound to; `None` for orders placed before
/// checkouts recorded it.
pub async fn origin(
    tx: &mut TenantTx,
    order_id: Uuid,
) -> Result<Option<crate::checkout_access::ShopOrigin>, Error> {
    let origin = sqlx::query_scalar!(
        "SELECT c.checkout_origin FROM orders o JOIN carts c ON c.id = o.cart_id WHERE o.id = $1",
        order_id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(origin
        .as_deref()
        .and_then(crate::checkout_access::ShopOrigin::parse))
}

/// Mints a read-only capability for `/o/<token>` (A4).
pub async fn issue_token(tx: &mut TenantTx, order_id: Uuid) -> Result<String, Error> {
    mint_token(tx, order_id, false).await
}

pub async fn issue_payment_token(tx: &mut TenantTx, order_id: Uuid) -> Result<String, Error> {
    mint_token(tx, order_id, true).await
}

async fn mint_token(tx: &mut TenantTx, order_id: Uuid, can_pay: bool) -> Result<String, Error> {
    let minted = capability::mint();
    sqlx::query!(
        "INSERT INTO order_tokens (token_hash, tenant_id, order_id, expires_at, can_pay)
         VALUES ($1, $2, $3, $4, $5)",
        minted.hash,
        tx.tenant_id(),
        order_id,
        Utc::now() + Duration::days(TOKEN_DAYS),
        can_pay
    )
    .execute(&mut **tx)
    .await?;
    Ok(minted.token)
}

pub(crate) async fn link_pays(
    tx: &mut TenantTx,
    order_id: Uuid,
    link_hash: &[u8],
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM order_tokens t JOIN orders o ON o.id = t.order_id
               WHERE t.token_hash = $1 AND t.order_id = $2 AND t.can_pay AND t.expires_at > now()
                 AND (o.status = 'pending' AND o.payment_expires_at > now()
                      OR EXISTS (SELECT FROM order_edits e WHERE e.order_id = o.id
                                 AND e.status = 'waiting' AND e.expires_at > now()))) AS "pays!""#,
        link_hash,
        order_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// The order behind a capability token, `404` for unknown or expired tokens.
pub async fn by_token(tx: &mut TenantTx, token: &str) -> Result<Uuid, Error> {
    if !capability::well_formed(token) {
        return Err(Error::NotFound);
    }
    sqlx::query_scalar!(
        "SELECT order_id FROM order_tokens WHERE token_hash = $1 AND expires_at > now()",
        capability::hash(token)
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)
}

// ---------------------------------------------------------------------------------------
// Lifecycle

/// The mutable part of an order, locked for the transaction.
#[derive(Debug, Clone)]
pub(crate) struct OrderRow {
    pub id: Uuid,
    pub number: i64,
    pub currency: String,
    pub status: String,
    pub payment_status: String,
    pub payment_method: String,
    pub total_minor: i64,
    pub coupon_id: Option<Uuid>,
    pub payment_expires_at: Option<DateTime<Utc>>,
}

/// Locks the order row: every change to an order and its payment attempts happens under it.
pub(crate) async fn lock(tx: &mut TenantTx, id: Uuid) -> Result<OrderRow, Error> {
    sqlx::query_as!(
        OrderRow,
        "SELECT id, number, currency, status, payment_status, payment_method, total_minor,
                coupon_id, payment_expires_at
         FROM orders WHERE id = $1 FOR UPDATE",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)
}

pub(crate) fn stored<T: FromStr>(v: &str) -> Result<T, Error> {
    v.parse()
        .map_err(|_| Error::Internal(format!("unknown stored state {v}")))
}

fn publish_payload(o: &OrderRow) -> Value {
    json!({ "order_id": o.id, "number": o.number.to_string(), "total_minor": o.total_minor,
            "currency": o.currency })
}

pub(crate) async fn apply_order(
    tx: &mut TenantTx,
    o: &mut OrderRow,
    command: OrderCommand,
    actor: &str,
) -> Result<(), Error> {
    let from: OrderStatus = stored(&o.status)?;
    let (next, events) = order_transition(from, command)?;
    sqlx::query!(
        "UPDATE orders SET status = $2, updated_at = now() WHERE id = $1",
        o.id,
        next.as_str()
    )
    .execute(&mut **tx)
    .await?;
    for e in events {
        event(
            tx,
            o.id,
            "status_changed",
            &json!({ "from": from, "to": next, "event": e }),
            actor,
        )
        .await?;
    }
    o.status = next.as_str().to_owned();
    if next == OrderStatus::Delivered {
        platform::queue::publish(&mut **tx, "order.delivered", &json!({ "order_id": o.id }))
            .await?;
    }
    Ok(())
}

pub(crate) async fn apply_payment(
    tx: &mut TenantTx,
    o: &mut OrderRow,
    command: PaymentCommand,
    actor: &str,
) -> Result<Vec<PaymentEvent>, Error> {
    let from: PaymentStatus = stored(&o.payment_status)?;
    let (next, events) = payment_transition(from, command, stored(&o.status)?)?;
    sqlx::query!(
        "UPDATE orders SET payment_status = $2, updated_at = now() WHERE id = $1",
        o.id,
        next.as_str()
    )
    .execute(&mut **tx)
    .await?;
    event(
        tx,
        o.id,
        "payment_status_changed",
        &json!({ "from": from, "to": next, "events": events }),
        actor,
    )
    .await?;
    o.payment_status = next.as_str().to_owned();
    Ok(events)
}

/// The money for the order arrived: `paid`, and a pending order is confirmed. After expiry or
/// cancellation it is a late payment instead (A10): the order gets the `late_payment`
/// exception and a refund task event; its stock stays released.
pub(crate) async fn payment_succeeded(
    tx: &mut TenantTx,
    o: &mut OrderRow,
    attempt_id: Uuid,
    actor: &str,
) -> Result<(), Error> {
    // The payment the order keeps; refunds of any other attempt return extra money (A10).
    sqlx::query!(
        "UPDATE orders SET paid_attempt_id = $2 WHERE id = $1 AND paid_attempt_id IS NULL",
        o.id,
        attempt_id
    )
    .execute(&mut **tx)
    .await?;
    let events = apply_payment(tx, o, PaymentCommand::Succeed, actor).await?;
    if events.contains(&PaymentEvent::LatePayment) {
        return flag_exception(tx, o, "late_payment", actor).await;
    }
    if o.status == OrderStatus::Pending.as_str() {
        apply_order(tx, o, OrderCommand::Confirm, actor).await?;
    }
    platform::queue::publish(&mut **tx, PAID_EVENT, &publish_payload(o)).await?;
    Ok(())
}

/// Money the order cannot keep (A10): `late_payment` (after expiry or cancellation) or
/// `duplicate_payment` (a second attempt succeeded). Recorded with a refund task event; stock
/// is never touched.
pub(crate) async fn flag_exception(
    tx: &mut TenantTx,
    o: &OrderRow,
    exception: &str,
    actor: &str,
) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE orders SET exception = $2, exception_resolved_at = NULL, exception_note = NULL,
             updated_at = now()
         WHERE id = $1",
        o.id,
        exception
    )
    .execute(&mut **tx)
    .await?;
    event(
        tx,
        o.id,
        "exception",
        &json!({ "exception": exception, "action": "refund_required" }),
        actor,
    )
    .await?;
    platform::queue::publish(&mut **tx, EXCEPTION_EVENT, &publish_payload(o)).await?;
    Ok(())
}

/// A person settled an order's exception (refunded the money, or decided to keep it and ship):
/// it leaves the refund work list (audited). `409 no_open_exception` otherwise.
pub async fn resolve_exception(
    tx: &mut TenantTx,
    actor: &str,
    order_id: Uuid,
    note: &str,
) -> Result<(), Error> {
    let note = note.trim();
    if note.is_empty() || note.chars().count() > 500 {
        return Err(invalid(
            "invalid_resolution",
            "a note of 1-500 characters is required",
        ));
    }
    let o = lock(tx, order_id).await?;
    let open = sqlx::query_scalar!(
        "SELECT exception FROM orders WHERE id = $1 AND exception IS NOT NULL
             AND exception_resolved_at IS NULL",
        o.id
    )
    .fetch_optional(&mut **tx)
    .await?
    .flatten()
    .ok_or_else(|| Error::Conflict {
        code: "no_open_exception",
        detail: "the order has no open exception".into(),
    })?;
    sqlx::query!(
        "UPDATE orders SET exception_resolved_at = now(), exception_note = $2, updated_at = now()
         WHERE id = $1",
        o.id,
        note
    )
    .execute(&mut **tx)
    .await?;
    let data = json!({ "exception": open, "note": note });
    event(tx, o.id, "exception_resolved", &data, actor).await?;
    crate::audit::record(
        tx,
        actor,
        "order.exception_resolved",
        "order",
        Some(&o.id.to_string()),
        &data,
    )
    .await?;
    Ok(())
}

/// Cancels an unpaid order whose payment window closed (A10, A13): open attempts expire, the
/// payment becomes `expired`, the stock reservations and the coupon redemption are released.
pub(crate) async fn expire_unpaid(
    tx: &mut TenantTx,
    o: &mut OrderRow,
    actor: &str,
) -> Result<(), Error> {
    let closed = json!({ "expired_at": o.payment_expires_at });
    event(tx, o.id, "payment_window_closed", &closed, actor).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET status = 'expired', completed_at = now(), updated_at = now()
         WHERE order_id = $1 AND status = 'pending'",
        o.id
    )
    .execute(&mut **tx)
    .await?;
    if matches!(
        o.payment_status.as_str(),
        "unpaid" | "authorized" | "failed"
    ) {
        apply_payment(tx, o, PaymentCommand::Expire, actor).await?;
    }
    apply_order(tx, o, OrderCommand::Cancel, actor).await?;
    release_stock_and_coupon(tx, o).await?;
    platform::queue::publish(&mut **tx, CANCELLED_EVENT, &publish_payload(o)).await?;
    Ok(())
}

/// A13: a cancelled order's reservations and coupon redemption are released (idempotent).
pub(crate) async fn release_stock_and_coupon(tx: &mut TenantTx, o: &OrderRow) -> Result<(), Error> {
    let lines = sqlx::query!(
        "SELECT variant_id AS \"variant_id!\", sum(quantity)::int AS \"quantity!\"
         FROM order_lines WHERE order_id = $1 AND variant_id IS NOT NULL
         GROUP BY variant_id ORDER BY variant_id",
        o.id
    )
    .fetch_all(&mut **tx)
    .await?;
    let ref_id = o.id.to_string();
    let r = MovementRef {
        ref_type: "order",
        ref_id: &ref_id,
    };
    for l in lines {
        inventory::release(tx, &r, l.variant_id, l.quantity).await?;
    }
    if let Some(coupon) = o.coupon_id {
        coupons::release(tx, coupon, &ref_id).await?;
    }
    Ok(())
}

/// A5: links the guest orders placed with the customer's (verified) email to the account.
pub async fn link_guest_orders(tx: &mut TenantTx, customer_id: Uuid) -> Result<u64, Error> {
    Ok(sqlx::query!(
        "UPDATE orders o SET customer_id = c.id, updated_at = now()
         FROM customers c
         WHERE c.id = $1 AND c.email_verified_at IS NOT NULL
           AND o.customer_id IS NULL AND o.email = c.email",
        customer_id
    )
    .execute(&mut **tx)
    .await?
    .rows_affected())
}

/// The customer an order belongs to (`None` for a guest order), `404` for unknown orders.
pub async fn customer_of(tx: &mut TenantTx, id: Uuid) -> Result<Option<Uuid>, Error> {
    sqlx::query_scalar!("SELECT customer_id FROM orders WHERE id = $1", id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)
}

// ---------------------------------------------------------------------------------------
// Read models

/// The chosen pickup point (snapshot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PickupPoint {
    /// The carrier's point id.
    pub id: String,
    pub name: String,
    pub street: String,
    pub city: String,
    pub zip: String,
    /// ISO 3166-1 alpha-2, upper case.
    pub country: String,
    /// Whether the point takes cash on delivery; missing where the carrier does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takes_cash: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct OrderAddress {
    pub name: String,
    pub company: Option<String>,
    pub street: String,
    pub city: String,
    pub postal_code: String,
    pub country: String,
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderLineView {
    /// The order line (refunds and withdrawals name lines by it).
    pub id: Uuid,
    pub variant_id: Option<Uuid>,
    pub sku: String,
    pub name: String,
    pub options_label: String,
    pub quantity: i32,
    pub unit_price: MoneyView,
    /// This line's share of the coupon (A15).
    pub discount: MoneyView,
    pub total: MoneyView,
    pub tax_rate: String,
    pub tax: MoneyView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderChargeView {
    pub kind: ChargeKind,
    pub total: MoneyView,
    pub tax: MoneyView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShippingSummary {
    pub carrier: Carrier,
    /// The method's name in the order's locale, as it was at placement.
    pub name: String,
    pub pickup_point: Option<PickupPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AttemptView {
    pub id: Uuid,
    pub status: AttemptStatus,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AtBank {
    /// The payment was accepted and the money is on its way.
    pub accepted: bool,
    /// From when a customer who left without paying may start a new payment; absent once accepted.
    pub again_from: Option<DateTime<Utc>>,
    /// Until when the order waits for accepted money; absent before that.
    pub expected_until: Option<DateTime<Utc>>,
}

impl AtBank {
    fn undecided(a: &Attempt) -> Option<Self> {
        let again = payments::tatrapay::questions::again_from(a.chosen_at?);
        Some(Self {
            accepted: false,
            again_from: Some(again),
            expected_until: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PaymentView {
    pub method: MethodKind,
    /// What the customer paid with, as the provider calls it (`blik`, `p24`, `card`,
    /// `apple_pay`, ...); absent until it says so.
    pub paid_with: Option<String>,
    pub status: PaymentStatus,
    /// The latest attempt.
    pub attempt: Option<AttemptView>,
    /// Whether a new attempt can be started now (A10); only for a viewer who may pay.
    pub can_retry: bool,
    /// Whether this viewer may start or continue payments: the order token alone is read-only
    /// (A4); the browser that placed the order, its signed-in customer or the holder of a link
    /// that asked for the payment may pay.
    pub can_pay: bool,
    /// Whether the right to pay comes from the emailed link alone.
    pub pays_by_link: bool,
    /// Unpaid orders are cancelled after this.
    pub expires_at: Option<DateTime<Utc>>,
    /// Set after `expires_at` while the provider is asked about a started payment: no new payment
    /// can start, and the order or change expires at this time at the latest.
    pub checking_until: Option<DateTime<Utc>>,
    /// Set while the latest payment is at the customer's bank: its link no longer works.
    pub at_bank: Option<AtBank>,
    /// A change of a paid order's items that takes effect once the customer pays the difference.
    /// While it waits, `attempt`, `can_retry`, `expires_at`, `checking_until` and
    /// `bank_transfer` are about it.
    pub change: Option<WaitingChange>,
    /// Bank transfer: account, variable symbol, amount and the QR code (A25).
    pub bank_transfer: Option<payments::bank::BankTransferView>,
}

/// An order as its customer sees it (`/o/<token>`, the account).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderView {
    pub id: Uuid,
    pub number: String,
    pub placed_at: DateTime<Utc>,
    pub status: OrderStatus,
    pub fulfillment_status: FulfillmentStatus,
    /// `late_payment` (A10) when money arrived for an expired or cancelled order.
    pub exception: Option<String>,
    pub email: String,
    pub phone: Option<String>,
    pub locale: String,
    pub currency: Currency,
    pub lines: Vec<OrderLineView>,
    pub charges: Vec<OrderChargeView>,
    pub subtotal: MoneyView,
    pub discount: MoneyView,
    pub coupon_code: Option<String>,
    pub shipping_total: MoneyView,
    pub payment_fee: MoneyView,
    pub rounding: MoneyView,
    pub vat: Vec<VatRow>,
    pub vat_total: MoneyView,
    pub total: MoneyView,
    pub shipping: ShippingSummary,
    pub billing_address: Option<OrderAddress>,
    pub shipping_address: Option<OrderAddress>,
    /// The company that bought; `null` for a private buyer.
    pub company: Option<Company>,
    /// How the order was taxed and why; `null` on orders placed before this was recorded.
    pub vat_decision: Option<VatDecision>,
    pub payment: PaymentView,
    pub notes: Option<String>,
}

/// The shipping method as it was at placement (`orders.shipping_method_snapshot`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MethodSnapshot {
    pub id: Uuid,
    pub carrier: Carrier,
    pub name: String,
    pub price_minor: i64,
}

fn money(minor: i64, currency: Currency, locale: Locale) -> MoneyView {
    Money::new(minor, currency).view(locale)
}

/// The customer-facing view of an order.
pub async fn view(tx: &mut TenantTx, id: Uuid) -> Result<OrderView, Error> {
    view_in(tx, id, None).await
}

pub(crate) async fn view_in(
    tx: &mut TenantTx,
    id: Uuid,
    locale: Option<&str>,
) -> Result<OrderView, Error> {
    let o = sqlx::query!(
        "SELECT id, number, placed_at, status, payment_status, fulfillment_status, exception, email,
                phone, locale, currency, subtotal_minor, discount_minor, shipping_minor,
                payment_fee_minor, tax_minor, rounding_minor, total_minor, vat_recap, coupon_code,
                shipping_method_snapshot, payment_method, pickup_point, notes, payment_expires_at,
                company, vat_decision
         FROM orders WHERE id = $1",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    let currency = Currency::parse(&o.currency)
        .ok_or_else(|| Error::Internal(format!("stored currency {}", o.currency)))?;
    let tag = locale.map_or(o.locale, str::to_owned);
    let locale = Locale::from_tag(&tag);
    let m = |minor: i64| money(minor, currency, locale);
    let bad = |e: serde_json::Error| Error::Internal(format!("stored order: {e}"));

    let lines = sqlx::query!(
        "SELECT id, variant_id, sku, name, options_label, quantity, unit_gross_minor,
                discount_minor, total_minor, tax_rate, tax_minor
         FROM order_lines WHERE order_id = $1 ORDER BY position",
        id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|l| OrderLineView {
        id: l.id,
        variant_id: l.variant_id,
        sku: l.sku,
        name: l.name,
        options_label: l.options_label,
        quantity: l.quantity,
        unit_price: m(l.unit_gross_minor),
        discount: m(l.discount_minor),
        total: m(l.total_minor),
        tax_rate: l.tax_rate,
        tax: m(l.tax_minor),
    })
    .collect();
    let charges = sqlx::query!(
        "SELECT kind, total_minor, tax_minor FROM order_charges WHERE order_id = $1
         ORDER BY CASE kind WHEN 'shipping' THEN 0 WHEN 'payment_fee' THEN 1 ELSE 2 END",
        id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|c| {
        Ok(OrderChargeView {
            kind: serde_json::from_value(json!(c.kind)).map_err(bad)?,
            total: m(c.total_minor),
            tax: m(c.tax_minor),
        })
    })
    .collect::<Result<Vec<_>, Error>>()?;
    let mut billing = None;
    let mut shipping = None;
    for a in sqlx::query!(
        "SELECT kind, name, company, street, city, postal_code, country, phone
         FROM order_addresses WHERE order_id = $1",
        id
    )
    .fetch_all(&mut **tx)
    .await?
    {
        let addr = OrderAddress {
            name: a.name,
            company: a.company,
            street: a.street,
            city: a.city,
            postal_code: a.postal_code,
            country: a.country,
            phone: a.phone,
        };
        if a.kind == "billing" {
            billing = Some(addr);
        } else {
            shipping = Some(addr);
        }
    }
    let recap: Vec<VatRecapRow> = serde_json::from_value(o.vat_recap).map_err(bad)?;
    let snapshot: MethodSnapshot =
        serde_json::from_value(o.shipping_method_snapshot).map_err(bad)?;
    let pickup: Option<PickupPoint> = o
        .pickup_point
        .map(serde_json::from_value)
        .transpose()
        .map_err(bad)?;
    let method = MethodKind::parse(&o.payment_method)?;
    let status: OrderStatus = stored(&o.status)?;
    let payment_status: PaymentStatus = stored(&o.payment_status)?;
    let mut attempts = payments::attempts(tx, id).await?;
    let paid_with = attempts.iter().rev().find_map(|a| a.paid_with.clone());
    let latest = attempts.pop();
    let bank_transfer = match latest
        .as_ref()
        .filter(|a| a.method == MethodKind::BankTransfer)
    {
        Some(a) => sqlx::query_scalar!(
            "SELECT instructions FROM payment_attempts WHERE id = $1",
            a.id
        )
        .fetch_one(&mut **tx)
        .await?
        .map(|i| payments::bank::view(&i, locale))
        .transpose()?,
        None => None,
    };
    let change = order_edits::waiting(tx, id).await?;
    let expires_at = change
        .as_ref()
        .map_or(o.payment_expires_at, |c| Some(c.expires_at));
    let edit_id = change.as_ref().map(|c| c.id);
    let owed = edit_id.is_some() || status == OrderStatus::Pending;
    let mut checking_until = None;
    if let Some(e) = expires_at.filter(|e| owed && *e <= Utc::now()) {
        let started = payments::open_payments(tx, id, edit_id).await?;
        if !started.is_empty() {
            checking_until = Some(deadline::last_call(tx, id, edit_id, e).await?);
        }
    }
    let change = change.map(|w| w.view(currency, locale));
    let owes = status == OrderStatus::Pending
        && matches!(
            payment_status,
            PaymentStatus::Failed | PaymentStatus::Unpaid
        );
    let pending = latest
        .as_ref()
        .filter(|a: &&Attempt| a.status == AttemptStatus::Pending);
    let on_its_way = owed
        && payments::money_on_its_way(tx, id, edit_id, None)
            .await?
            .is_some();
    let at_bank = if on_its_way {
        let expected_until = match expires_at {
            Some(e) => Some(deadline::last_call(tx, id, edit_id, e).await?),
            None => None,
        };
        Some(AtBank {
            accepted: true,
            again_from: None,
            expected_until,
        })
    } else {
        pending.and_then(AtBank::undecided)
    };
    let left = at_bank
        .as_ref()
        .is_some_and(|b| b.again_from.is_some_and(|from| from <= Utc::now()));
    let can_retry = (owes || change.is_some())
        && !method.is_cod()
        && (pending.is_none() || left)
        && !on_its_way
        && expires_at.is_none_or(|e| e > Utc::now());
    Ok(OrderView {
        id: o.id,
        number: o.number.to_string(),
        placed_at: o.placed_at,
        status,
        fulfillment_status: stored(&o.fulfillment_status)?,
        exception: o.exception,
        email: o.email,
        phone: o.phone,
        locale: tag,
        currency,
        lines,
        charges,
        subtotal: m(o.subtotal_minor),
        discount: m(o.discount_minor),
        coupon_code: o.coupon_code,
        shipping_total: m(o.shipping_minor),
        payment_fee: m(o.payment_fee_minor),
        rounding: m(o.rounding_minor),
        vat: recap
            .iter()
            .map(|r| VatRow {
                rate: r.tax_rate.to_string(),
                net: m(r.net_minor),
                vat: m(r.vat_minor),
                gross: m(r.gross_minor),
            })
            .collect(),
        vat_total: m(o.tax_minor),
        total: m(o.total_minor),
        shipping: ShippingSummary {
            carrier: snapshot.carrier,
            name: snapshot.name,
            pickup_point: pickup,
        },
        billing_address: billing,
        shipping_address: shipping,
        company: o
            .company
            .map(serde_json::from_value)
            .transpose()
            .map_err(bad)?,
        vat_decision: o
            .vat_decision
            .map(serde_json::from_value)
            .transpose()
            .map_err(bad)?,
        payment: PaymentView {
            method,
            paid_with,
            status: payment_status,
            attempt: latest.map(|a| AttemptView {
                id: a.id,
                status: a.status,
                created_at: a.created_at,
            }),
            can_retry,
            can_pay: true,
            pays_by_link: false,
            expires_at,
            checking_until,
            at_bank,
            change,
            bank_transfer,
        },
        notes: o.notes,
    })
}

/// One row of an order list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderSummary {
    pub id: Uuid,
    pub number: String,
    pub placed_at: DateTime<Utc>,
    pub email: String,
    pub status: OrderStatus,
    pub payment_status: PaymentStatus,
    pub fulfillment_status: FulfillmentStatus,
    pub exception: Option<String>,
    pub payment_method: MethodKind,
    pub total: MoneyView,
    pub carrier: Carrier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderPage {
    pub items: Vec<OrderSummary>,
    /// Pass as `cursor` for the next page; `null` on the last page.
    pub next_cursor: Option<Uuid>,
}

/// Money an order cannot keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrderException {
    LatePayment,
    DuplicatePayment,
}

impl OrderException {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LatePayment => "late_payment",
            Self::DuplicatePayment => "duplicate_payment",
        }
    }
}

/// Which orders to list or export. Different fields combine with AND, the values of one field
/// with OR.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct OrderFilter {
    pub customer_id: Option<Uuid>,
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub status: Vec<OrderStatus>,
    /// Only orders with an unresolved exception (`late_payment`, `duplicate_payment`): money to
    /// refund (A10).
    #[serde(default)]
    pub exception: bool,
    #[serde(skip)]
    #[param(ignore)]
    pub exception_kind: Vec<OrderException>,
    /// Only orders staff still have to send or hand over: status `confirmed` (paid, or cash on delivery) or
    /// `processing`, and not fully refunded.
    #[serde(default)]
    pub to_ship: bool,
    /// Only orders whose payment needs follow-up: `unpaid` or `failed`, and neither cancelled nor
    /// returned. Cash on delivery counts from the delivery on.
    #[serde(default)]
    pub unpaid: bool,
    /// The start of an order number, or part of the customer's email or name
    /// (case-insensitive), at most 100 characters.
    pub q: Option<String>,
    /// The first day the order was placed on, in Czech/Slovak time.
    pub placed_from: Option<NaiveDate>,
    /// The last day the order was placed on (included), in Czech/Slovak time.
    pub placed_to: Option<NaiveDate>,
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub market_id: Vec<Uuid>,
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub payment_status: Vec<PaymentStatus>,
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub payment_method: Vec<MethodKind>,
    pub currency: Option<Currency>,
    /// The smallest total in minor units of `currency`, which it requires.
    pub total_min: Option<i64>,
    /// The largest total (included) in minor units of `currency`, which it requires.
    pub total_max: Option<i64>,
}

impl OrderFilter {
    fn check(&self) -> Result<(), Error> {
        check_text(self.q.as_deref())?;
        check_values(&[
            self.status.len(),
            self.market_id.len(),
            self.payment_status.len(),
            self.payment_method.len(),
        ])?;
        check_amounts(self.currency, self.total_min, self.total_max)
    }
}

macro_rules! matching_orders {
    ($select:literal, $filter:expr, $tail:literal $(, $arg:expr)*) => {{
        let filter: &OrderFilter = $filter;
        let contains = crate::marketing::subscribers::like_pattern(filter.q.as_deref());
        let starts_with = contains.as_deref().and_then(|p| p.strip_prefix('%'));
        let (placed_from, placed_before) = days(filter.placed_from, filter.placed_to);
        sqlx::query!(
            $select
                + " FROM orders
         WHERE ($1::uuid IS NULL OR customer_id = $1)
           AND (cardinality($2::text[]) = 0 OR status = ANY($2))
           AND (NOT $3 OR (exception IS NOT NULL AND exception_resolved_at IS NULL))
           AND (NOT $4 OR (status IN ('confirmed', 'processing') AND payment_status <> 'refunded'
                           AND NOT EXISTS (SELECT FROM order_edits e
                               WHERE e.order_id = orders.id AND e.status = 'waiting')))
           AND ($5::text IS NULL OR email LIKE $5 OR number::text LIKE $6
                OR EXISTS (SELECT FROM order_addresses a
                           WHERE a.order_id = orders.id AND lower(a.name) LIKE $5))
           AND (NOT $7 OR (payment_status IN ('unpaid', 'failed')
                           AND status NOT IN ('cancelled', 'returned')
                           AND (payment_method <> 'cod' OR status = 'delivered')))
           AND ($8::timestamptz IS NULL OR placed_at >= $8)
           AND ($9::timestamptz IS NULL OR placed_at < $9)
           AND (cardinality($10::uuid[]) = 0 OR market_id = ANY($10))
           AND (cardinality($11::text[]) = 0 OR payment_status = ANY($11))
           AND (cardinality($12::text[]) = 0 OR payment_method = ANY($12))
           AND ($13::text IS NULL OR currency = $13)
           AND ($14::bigint IS NULL OR total_minor >= $14)
           AND ($15::bigint IS NULL OR total_minor <= $15)
           AND (cardinality($16::text[]) = 0 OR exception = ANY($16)) "
                + $tail,
            filter.customer_id,
            names(&filter.status, OrderStatus::as_str) as Vec<&str>,
            filter.exception,
            filter.to_ship,
            contains,
            starts_with,
            filter.unpaid,
            placed_from,
            placed_before,
            &filter.market_id,
            names(&filter.payment_status, PaymentStatus::as_str) as Vec<&str>,
            names(&filter.payment_method, MethodKind::as_str) as Vec<&str>,
            filter.currency.map(Currency::code),
            filter.total_min,
            filter.total_max,
            names(&filter.exception_kind, OrderException::as_str) as Vec<&str>
            $(, $arg)*
        )
    }};
}

pub async fn count(
    tx: &mut TenantTx,
    filter: &OrderFilter,
) -> Result<(i64, Option<DateTime<Utc>>), Error> {
    let r = matching_orders!(
        "SELECT count(*) AS \"count!\", min(placed_at) AS oldest",
        filter,
        ""
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((r.count, r.oldest))
}

macro_rules! page_of {
    ($rows:expr, $limit:expr) => {{
        let more = $rows.len() > usize::try_from($limit).unwrap_or(100);
        let items = $rows
            .into_iter()
            .take(usize::try_from($limit).unwrap_or(100))
            .map(|r| {
                let currency = Currency::parse(&r.currency)
                    .ok_or_else(|| Error::Internal(format!("stored currency {}", r.currency)))?;
                Ok(OrderSummary {
                    id: r.id,
                    number: r.number.to_string(),
                    placed_at: r.placed_at,
                    email: r.email,
                    status: stored(&r.status)?,
                    payment_status: stored(&r.payment_status)?,
                    fulfillment_status: stored(&r.fulfillment_status)?,
                    exception: r.exception,
                    payment_method: MethodKind::parse(&r.payment_method)?,
                    total: money(r.total_minor, currency, Locale::from_tag(&r.locale)),
                    carrier: Carrier::parse(&r.carrier)?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(OrderPage {
            next_cursor: if more {
                items.last().map(|o| o.id)
            } else {
                None
            },
            items,
        })
    }};
}

/// Orders newest first; keyset-paginated by id (UUIDv7, so id order is placement order).
pub async fn list(
    tx: &mut TenantTx,
    filter: &OrderFilter,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<OrderPage, Error> {
    let limit = limit.clamp(1, 100);
    filter.check()?;
    let rows = matching_orders!(
        "SELECT id, number, placed_at, email, status, payment_status, fulfillment_status,
                exception, payment_method, total_minor, currency, locale,
                shipping_method_snapshot->>'carrier' AS \"carrier!\"",
        filter,
        "AND ($17::uuid IS NULL OR id < $17) ORDER BY id DESC LIMIT $18",
        cursor,
        limit + 1
    )
    .fetch_all(&mut **tx)
    .await?;
    page_of!(rows, limit)
}

pub async fn of_customer(tx: &mut TenantTx, customer_id: Uuid) -> Result<OrderPage, Error> {
    const LIMIT: i64 = 50;
    let rows = sqlx::query!(
        "SELECT id, number, placed_at, email, status, payment_status, fulfillment_status,
                exception, payment_method, total_minor, currency, locale,
                shipping_method_snapshot->>'carrier' AS \"carrier!\"
         FROM orders WHERE customer_id = $1 ORDER BY id DESC LIMIT $2",
        customer_id,
        LIMIT + 1
    )
    .fetch_all(&mut **tx)
    .await?;
    page_of!(rows, LIMIT)
}

async fn matching_ids(
    tx: &mut TenantTx,
    filter: &OrderFilter,
    only: Option<&[Uuid]>,
    limit: usize,
) -> Result<Vec<Uuid>, Error> {
    filter.check()?;
    let rows = matching_orders!(
        "SELECT id",
        filter,
        "AND ($17::uuid[] IS NULL OR id = ANY($17)) ORDER BY id DESC LIMIT $18",
        only,
        i64::try_from(limit).unwrap_or(i64::MAX)
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(|r| r.id).collect())
}

/// Money of an open exception (A10) in the order's currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ExceptionMoney {
    /// What really came in late or once too often.
    pub amount: MoneyView,
    /// The part no refund covers yet.
    pub to_return: MoneyView,
    /// The part in refunds the card processor has not confirmed yet.
    pub on_its_way: MoneyView,
    /// A bank transfer brought another amount than the order asked for: send it back at the bank.
    pub by_hand: bool,
}

/// One row of the admin's order lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AdminOrderSummary {
    #[serde(flatten)]
    pub order: OrderSummary,
    /// The name on the billing address.
    pub customer_name: Option<String>,
    /// Pieces, not lines.
    pub item_count: i64,
    pub line_count: i64,
    /// Public-bucket keys of small pictures, one for each of its first three lines; `null` for a
    /// line without one.
    pub pictures: Vec<Option<String>>,
    /// Added goods wait for the customer's payment; nothing can be sent until then.
    pub change_waits: bool,
    /// A refund the card processor has not confirmed yet.
    pub refund_on_its_way: bool,
    /// A withdrawal of it is not settled yet.
    pub open_return: bool,
    /// The goods of such a withdrawal, or a proof of dispatch, are here: the merchant refunds now.
    pub return_to_refund: bool,
    /// Goods of a withdrawal, refunded or not, have not arrived yet.
    pub return_awaited: bool,
    /// The soonest refund deadline of its open withdrawals money is still owed for.
    pub return_due_at: Option<DateTime<Utc>>,
    /// Only while nobody settled the exception.
    pub exception_money: Option<ExceptionMoney>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AdminOrderPage {
    pub items: Vec<AdminOrderSummary>,
    /// Pass as `cursor` for the next page; `null` on the last page.
    pub next_cursor: Option<Uuid>,
    /// All matching orders; only on the first page.
    pub total: Option<i64>,
}

pub async fn admin_list(
    tx: &mut TenantTx,
    filter: &OrderFilter,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<(Vec<AdminOrderSummary>, Option<Uuid>), Error> {
    let page = list(tx, filter, cursor, limit).await?;
    let ids: Vec<Uuid> = page.items.iter().map(|o| o.id).collect();
    let mut money = crate::refunds::exception_money(tx, &ids).await?;
    let returns = crate::withdrawals::open_returns(tx, Some(&ids)).await?;
    let mut facts: HashMap<Uuid, _> = sqlx::query!(
        "SELECT o.id,
                (SELECT a.name FROM order_addresses a WHERE a.order_id = o.id
                 ORDER BY a.kind LIMIT 1) AS customer_name,
                (SELECT coalesce(sum(l.quantity), 0) FROM order_lines l
                 WHERE l.order_id = o.id) AS \"item_count!\",
                (SELECT count(*) FROM order_lines l WHERE l.order_id = o.id) AS \"line_count!\",
                ARRAY(SELECT l.id FROM order_lines l WHERE l.order_id = o.id
                      ORDER BY l.position LIMIT 3) AS \"first_lines!\",
                EXISTS (SELECT FROM order_edits e
                        WHERE e.order_id = o.id AND e.status = 'waiting') AS \"change_waits!\",
                EXISTS (SELECT FROM refunds r
                        WHERE r.order_id = o.id AND r.status = 'pending')
                    AS \"refund_on_its_way!\",
                EXISTS (SELECT FROM withdrawals w
                        WHERE w.order_id = o.id AND w.goods_received_at IS NULL)
                    AS \"return_awaited!\"
         FROM orders o WHERE o.id = ANY($1)",
        &ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.id, r))
    .collect();
    let shown: Vec<Uuid> = facts.values().flat_map(|f| f.first_lines.clone()).collect();
    let mut pictures: HashMap<Uuid, Option<String>> = line_products(tx, &shown)
        .await?
        .into_iter()
        .map(|line| (line.order_line_id, line.image))
        .collect();
    let items = page
        .items
        .into_iter()
        .map(|order| {
            let f = facts.remove(&order.id).ok_or(Error::NotFound)?;
            let of_order = || returns.iter().filter(|r| r.order_id == order.id);
            Ok(AdminOrderSummary {
                customer_name: f.customer_name,
                item_count: f.item_count,
                line_count: f.line_count,
                pictures: f
                    .first_lines
                    .iter()
                    .map(|line| pictures.remove(line).flatten())
                    .collect(),
                change_waits: f.change_waits,
                refund_on_its_way: f.refund_on_its_way,
                open_return: of_order().next().is_some(),
                return_to_refund: of_order().any(|r| r.to_refund),
                return_awaited: f.return_awaited,
                return_due_at: of_order().filter_map(|r| r.refund_due_at).min(),
                exception_money: money.remove(&order.id),
                order,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok((items, page.next_cursor))
}

/// Orders with an exception whose money somebody still has to send back.
pub(crate) async fn undecided_exceptions(tx: &mut TenantTx) -> Result<i64, Error> {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM orders WHERE exception IS NOT NULL AND exception_resolved_at IS NULL"
    )
    .fetch_all(&mut **tx)
    .await?;
    let money = crate::refunds::exception_money(tx, &ids).await?;
    let open = money.values().filter(|m| m.to_return.amount_minor > 0);
    Ok(open.count() as i64)
}

/// The product behind an order line, for the admin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LineProduct {
    pub order_line_id: Uuid,
    /// `null` once the product is deleted.
    pub product_id: Option<Uuid>,
    /// Public-bucket key of a small picture.
    pub image: Option<String>,
}

pub(crate) async fn line_products(
    tx: &mut TenantTx,
    lines: &[Uuid],
) -> Result<Vec<LineProduct>, Error> {
    Ok(sqlx::query!(
        "SELECT l.id, l.product_id,
                (SELECT a.variants FROM product_media pm JOIN assets a ON a.id = pm.asset_id
                 WHERE pm.product_id = l.product_id AND a.status = 'ready'
                   AND (pm.variant_id IS NULL OR pm.variant_id = l.variant_id)
                 ORDER BY (pm.variant_id IS NULL), pm.position LIMIT 1) AS variants
         FROM order_lines l WHERE l.id = ANY($1)",
        lines
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| LineProduct {
        order_line_id: r.id,
        product_id: r.product_id,
        image: r.variants.and_then(crate::media::thumbnail),
    })
    .collect())
}

/// One `order_events` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderEventView {
    pub kind: String,
    pub data: Value,
    pub actor: String,
    /// The name of the API key behind `actor`.
    pub actor_key: Option<String>,
    pub at: DateTime<Utc>,
}

/// The admin's order detail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AdminOrder {
    pub order: OrderView,
    pub line_products: Vec<LineProduct>,
    /// Only while nobody settled the exception.
    pub exception_money: Option<ExceptionMoney>,
    /// When a person settled the exception (it then leaves the work list), and how.
    pub exception_resolved_at: Option<DateTime<Utc>>,
    pub exception_note: Option<String>,
    pub customer_id: Option<Uuid>,
    pub market_id: Uuid,
    pub ship_to_country: String,
    pub attempts: Vec<Attempt>,
    pub transfers: Vec<payments::bank::AttemptTransfers>,
    pub events: Vec<OrderEventView>,
    /// WP12: shipments (labels, tracking), invoices and credit notes, refunds, withdrawals and
    /// what an admin can do now.
    pub shipments: Vec<crate::fulfillment::ShipmentView>,
    pub label_cash: Option<crate::fulfillment::LabelCash>,
    pub invoices: Vec<crate::invoicing::InvoiceSummary>,
    pub refunds: Vec<crate::refunds::RefundView>,
    pub withdrawals: Vec<crate::withdrawals::Withdrawal>,
    /// Absent when the checkout did not offer Heureka's review questionnaire.
    pub heureka: Option<crate::heureka::OrderReport>,
    pub actions: crate::fulfillment::OrderActions,
}

pub async fn admin_detail(tx: &mut TenantTx, id: Uuid) -> Result<AdminOrder, Error> {
    let order = view(tx, id).await?;
    let o = sqlx::query!(
        "SELECT customer_id, market_id, ship_to_country, exception_resolved_at, exception_note
         FROM orders WHERE id = $1",
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    let events = sqlx::query_as!(
        OrderEventView,
        r#"SELECT e.kind, e.data, e.actor, k.name AS "actor_key?", e.at
           FROM order_events e LEFT JOIN api_keys k ON 'key:' || k.id = e.actor
           WHERE e.order_id = $1 ORDER BY e.at, e.id"#,
        id
    )
    .fetch_all(&mut **tx)
    .await?;
    let line_ids: Vec<Uuid> = order.lines.iter().map(|l| l.id).collect();
    let attempts = payments::attempts(tx, id).await?;
    let attempt_ids: Vec<Uuid> = attempts.iter().map(|a| a.id).collect();
    Ok(AdminOrder {
        line_products: line_products(tx, &line_ids).await?,
        exception_money: crate::refunds::exception_money(tx, &[id])
            .await?
            .remove(&id),
        order,
        exception_resolved_at: o.exception_resolved_at,
        exception_note: o.exception_note,
        customer_id: o.customer_id,
        market_id: o.market_id,
        ship_to_country: o.ship_to_country,
        attempts,
        transfers: payments::bank::received(tx, &attempt_ids).await?,
        events,
        shipments: crate::fulfillment::shipments(tx, id).await?,
        label_cash: crate::fulfillment::label_cash(tx, id).await?,
        invoices: crate::invoicing::list_for_order(tx, id).await?,
        refunds: crate::refunds::list(tx, id).await?,
        withdrawals: crate::withdrawals::for_order(tx, id).await?,
        heureka: crate::heureka::for_order(tx, id).await?,
        actions: crate::fulfillment::actions(tx, id).await?,
    })
}
