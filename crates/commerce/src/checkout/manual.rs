use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    AddressesInput, CheckoutView, ContactInput, PaymentInput, PlacedBy, Placing, Settings,
    ShippingInput, VatCheck, conflict, place, set_addresses, set_contact, set_payment,
    set_shipping, state, store_vies_answer, vat_number_to_check, view,
};
use crate::cart::{self, CartRef, NewLine};
use crate::company::ViesStatus;
use crate::markets::invalid;
use crate::payments::MethodKind;
use crate::storefront::Context;
use crate::{audit, checkout_access, orders};

/// The order as far as staff filled it in. Prices, languages and VAT come from the market.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ManualOrder {
    pub market_id: Uuid,
    pub lines: Vec<NewLine>,
    /// An existing account the order belongs to; the contact still says where the emails go.
    #[serde(default)]
    pub customer_id: Option<Uuid>,
    #[serde(default)]
    pub contact: Option<ContactInput>,
    #[serde(default)]
    pub addresses: Option<AddressesInput>,
    #[serde(default)]
    pub shipping: Option<ShippingInput>,
    #[serde(default)]
    pub payment: Option<PaymentInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewManualOrder {
    pub order: ManualOrder,
    /// The total of the preview staff confirmed.
    pub total_minor: i64,
    /// The currency of that total.
    pub currency: String,
}

/// A line the stock does not cover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShortLine {
    pub variant_id: Uuid,
    pub requested: i32,
    pub available: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ManualOrderPreview {
    /// The priced order, what can be chosen and what is still missing.
    pub checkout: CheckoutView,
    /// Lines that `checkout` holds only as far as the stock goes; the order cannot be created
    /// with them.
    pub short: Vec<ShortLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CreatedOrder {
    pub order_id: Uuid,
    pub number: String,
}

#[derive(Debug, Clone, Default)]
pub struct Answers {
    pub pickup_country: Option<String>,
    pub vies: Option<(String, ViesStatus)>,
}

async fn build(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    order: &ManualOrder,
    answers: &Answers,
) -> Result<(CartRef, Vec<ShortLine>), Error> {
    if let Some(id) = order.customer_id {
        sqlx::query_scalar!("SELECT id FROM customers WHERE id = $1", id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| invalid("unknown_customer", "this customer does not exist"))?;
    }
    let cart = CartRef {
        id: cart::create(tx, ctx).await?.0,
        market_id: ctx.market.id,
    };
    let mut lines: Vec<NewLine> = Vec::new();
    for line in &order.lines {
        cart::check_quantity(line.quantity, false)?;
        match lines.iter_mut().find(|l| l.variant_id == line.variant_id) {
            Some(same) => same.quantity = same.quantity.saturating_add(line.quantity),
            None => lines.push(line.clone()),
        }
    }
    let mut short = Vec::new();
    for line in &lines {
        match cart::add_line(tx, ctx, &cart, line).await {
            Err(Error::Conflict { .. }) => {
                let available = cart::sellable(tx, line.variant_id).await?.unwrap_or(0);
                short.push(ShortLine {
                    variant_id: line.variant_id,
                    requested: line.quantity,
                    available,
                });
                if available > 0 {
                    let in_stock = NewLine {
                        variant_id: line.variant_id,
                        quantity: available,
                    };
                    cart::add_line(tx, ctx, &cart, &in_stock).await?;
                }
            }
            added => added?,
        }
    }
    if let Some(contact) = &order.contact {
        set_contact(tx, &cart, contact).await?;
    }
    if let Some(addresses) = &order.addresses {
        set_addresses(tx, ctx, &cart, addresses).await?;
    }
    if let Some(shipping) = &order.shipping {
        let country = answers.pickup_country.as_deref();
        set_shipping(tx, ctx, &cart, shipping, country).await?;
    }
    if let Some((number, status)) = &answers.vies {
        store_vies_answer(tx, cart.id, number, *status).await?;
    }
    if let Some(payment) = &order.payment {
        if payment.method == MethodKind::Fake {
            return Err(invalid(
                "unknown_payment_method",
                "the test gateway takes payments only from the browser that ordered",
            ));
        }
        set_payment(tx, ctx, settings, &cart, payment).await?;
    }
    Ok((cart, short))
}

pub async fn vat_number(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    order: &ManualOrder,
    answers: &Answers,
) -> Result<Option<String>, Error> {
    let (cart, _) = build(tx, ctx, settings, order, answers).await?;
    vat_number_to_check(tx, ctx, cart.id, VatCheck::Options).await
}

pub async fn preview(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    order: &ManualOrder,
    answers: &Answers,
) -> Result<ManualOrderPreview, Error> {
    let (cart, short) = build(tx, ctx, settings, order, answers).await?;
    let mut checkout = view(tx, ctx, settings, &cart).await?;
    checkout
        .payment_methods
        .retain(|m| m.kind != MethodKind::Fake);
    Ok(ManualOrderPreview { checkout, short })
}

pub async fn create(
    tx: &mut TenantTx,
    ctx: &Context,
    settings: &Settings,
    actor: &str,
    new: &NewManualOrder,
    answers: &Answers,
) -> Result<CreatedOrder, Error> {
    let (cart, short) = build(tx, ctx, settings, &new.order, answers).await?;
    if !short.is_empty() {
        return Err(conflict(
            "insufficient_stock",
            "the stock does not cover this order",
        ));
    }
    if new.currency != ctx.market.currency.code() {
        return Err(conflict(
            "price_changed",
            "the currency changed; review the order again",
        ));
    }
    let st = state(tx, cart.id).await?;
    let (placed, _) = place(
        tx,
        ctx,
        settings,
        &cart,
        &st,
        Placing {
            agreed_total_minor: new.total_minor,
            notes: None,
            customer_id: new.order.customer_id,
            by: PlacedBy::Staff(actor),
        },
    )
    .await?;
    checkout_access::convert(tx, ctx, &cart, false).await?;
    let order = orders::view(tx, placed.order_id).await?;
    audit::record(
        tx,
        actor,
        "order.created",
        "order",
        Some(&placed.order_id.to_string()),
        &json!({
            "number": placed.number,
            "total_minor": order.total.amount_minor,
            "currency": order.currency,
            "items": order.lines.iter()
                .map(|l| json!({ "name": l.name, "sku": l.sku, "quantity": l.quantity }))
                .collect::<Vec<_>>(),
        }),
    )
    .await?;
    Ok(CreatedOrder {
        order_id: placed.order_id,
        number: placed.number,
    })
}
