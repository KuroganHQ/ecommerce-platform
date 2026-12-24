use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::mail::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::cart::{self, CartRef, NewLine, VatRow};
use crate::checkout::{STAFF_ORDER_PAYMENT_DAYS, bank_vars, due, order_vars};
use crate::company::VatDecision;
use crate::inventory::{self, MovementRef};
use crate::invoicing::document::{DocumentKind, OrderSource, Reversed, SourceLine, reverse_units};
use crate::invoicing::{self, prague};
use crate::markets::invalid;
use crate::money::{Currency, Locale, Money, MoneyView};
use crate::notifications::{self, Brand, Email, Template};
use crate::orders::{
    self, OrderRow,
    status::{PaymentCommand, PaymentStatus},
};
use crate::payments::{self, MethodKind, Payments, RefundDetails, bank, stripe};
use crate::pricing::cart::{
    CartInput, ChargeKind, Fees, PricedCart, PricedCharge, PricedLine, ShippingFee, add_up,
    price_cart, price_fees,
};
use crate::storefront::{self, Context, PlatformLink, PublicUrls};
use crate::tax::TaxRate;
use crate::{audit, idempotency, refunds, shipping};

/// How many pieces of an order line the order should have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LineQuantity {
    pub order_line_id: Uuid,
    /// 0 removes the line. Pieces above the current quantity are added at today's price, on a
    /// line of their own.
    pub quantity: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemChanges {
    #[serde(default)]
    pub lines: Vec<LineQuantity>,
    #[serde(default)]
    pub add: Vec<NewLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OrderEditInput {
    pub changes: ItemChanges,
    /// `confirmation` of the preview staff confirmed.
    pub confirmation: String,
    /// Where the money of a paid bank transfer order goes back to, shown to the person paying it.
    #[serde(default)]
    pub iban: Option<String>,
}

/// Pieces a change adds or removes, with what the customer pays or paid for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ChangedItem {
    pub sku: String,
    pub name: String,
    pub options_label: String,
    pub quantity: i32,
    pub total: MoneyView,
}

/// An invoice or credit note the change will issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EditDocument {
    pub kind: DocumentKind,
    /// Negative for a credit note.
    pub total: MoneyView,
    /// Number of the invoice a credit note corrects.
    pub corrects: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderEditPreview {
    pub added: Vec<ChangedItem>,
    pub removed: Vec<ChangedItem>,
    /// VAT of the changed order per rate.
    pub vat: Vec<VatRow>,
    pub old_total: MoneyView,
    pub new_total: MoneyView,
    /// Negative when the order gets cheaper.
    pub difference: MoneyView,
    /// What the customer of a paid order gets back; only an admin can confirm such a change.
    pub refund: Option<MoneyView>,
    /// The refund is a bank transfer: confirming needs `iban`.
    pub needs_iban: bool,
    /// The documents of a change of an invoiced order.
    pub documents: Vec<EditDocument>,
    /// Send it back to apply exactly this change. Another change of the order or of a price makes
    /// it invalid.
    pub confirmation: String,
}

pub enum Answer {
    Applied(Value),
    Outdated(Box<OrderEditPreview>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Item {
    position: i32,
    variant_id: Option<Uuid>,
    product_id: Option<Uuid>,
    sku: String,
    name: String,
    options_label: String,
    #[serde(flatten)]
    price: PricedLine,
}

struct Edit {
    items: Vec<Item>,
    priced: PricedCart,
    added: Vec<Item>,
    removed: Vec<Item>,
}

fn conflict(code: &'static str, detail: &str) -> Error {
    Error::Conflict {
        code,
        detail: detail.into(),
    }
}

enum Charges {
    Anew(Fees),
    AsPaid {
        currency: Currency,
        vat_payer: bool,
        charges: Vec<PricedCharge>,
    },
}

fn price_edit(
    old: &[Item],
    removed: &BTreeMap<Uuid, i32>,
    refunded: &HashMap<Uuid, Reversed>,
    added: Vec<Item>,
    charges: Charges,
) -> Result<Edit, Error> {
    let mut items = Vec::new();
    let mut gone = Vec::new();
    for item in old {
        let k = removed.get(&item.price.id).copied().unwrap_or(0);
        if k == 0 {
            items.push(item.clone());
            continue;
        }
        let done = refunded.get(&item.price.id).copied().unwrap_or_default();
        let (back, rest) = split(item, done, k);
        gone.push(back);
        items.extend(rest);
    }
    let next = old.iter().map(|i| i.position + 1).max().unwrap_or(0);
    for (position, mut item) in (next..).zip(added.iter().cloned()) {
        item.position = position;
        items.push(item);
    }
    let lines = items.iter().map(|i| i.price.clone()).collect();
    let priced = match charges {
        Charges::Anew(fees) => price_fees(lines, fees)?,
        Charges::AsPaid {
            currency,
            vat_payer,
            charges,
        } => add_up(currency, vat_payer, lines, charges),
    };
    Ok(Edit {
        items,
        priced,
        added,
        removed: gone,
    })
}

fn split(item: &Item, done: Reversed, k: i32) -> (Item, Option<Item>) {
    let p = &item.price;
    let q = i32::try_from(p.quantity).unwrap_or(i32::MAX);
    let (gross, vat) = reverse_units(q, p.gross_minor, p.vat_minor, done, k);
    let none = Reversed::default();
    let done = Reversed {
        gross_minor: reverse_units(q, p.base_minor, 0, none, done.quantity).0,
        ..done
    };
    let (base, _) = reverse_units(q, p.base_minor, 0, done, k);
    let base = base.clamp(gross, gross + p.discount_minor);
    let part = |quantity: i32, base: i64, gross: i64, vat: i64| Item {
        price: PricedLine {
            quantity: quantity.unsigned_abs(),
            base_minor: base,
            discount_minor: base - gross,
            gross_minor: gross,
            vat_minor: vat,
            net_minor: gross - vat,
            ..p.clone()
        },
        ..item.clone()
    };
    let rest = (k < q).then(|| {
        part(
            q - k,
            p.base_minor - base,
            p.gross_minor - gross,
            p.vat_minor - vat,
        )
    });
    (part(k, base, gross, vat), rest)
}

struct Settlement {
    attempt: Uuid,
    refund_minor: i64,
    kept: OrderSource,
    documents: Vec<EditDocument>,
    own_invoice: bool,
}

struct Prepared {
    order: OrderRow,
    ctx: Context,
    old: Vec<Item>,
    edit: Edit,
    settlement: Option<Settlement>,
}

impl Prepared {
    fn new_total(&self) -> i64 {
        self.edit.priced.total_minor
    }

    fn refund_minor(&self) -> i64 {
        self.settlement.as_ref().map_or(0, |s| s.refund_minor)
    }

    fn needs_iban(&self) -> bool {
        self.refund_minor() > 0 && self.order.payment_method == MethodKind::BankTransfer.as_str()
    }

    fn documents(&self) -> &[EditDocument] {
        self.settlement.as_ref().map_or(&[], |s| &s.documents)
    }

    fn confirmation(&self) -> String {
        let priced = |i: &Item| {
            let p = &i.price;
            json!([
                i.variant_id,
                i.sku,
                p.quantity,
                p.unit_price_minor,
                p.gross_minor,
                p.tax_rate,
                p.vat_minor
            ])
        };
        let seen = |items: &[Item]| items.iter().map(priced).collect::<Vec<_>>();
        let ids: Vec<Uuid> = self.old.iter().map(|i| i.price.id).collect();
        let shown = json!([
            ids,
            seen(&self.old),
            self.order.total_minor,
            seen(&self.edit.items),
            self.new_total(),
            self.refund_minor(),
            self.documents()
        ]);
        idempotency::request_hash(shown.to_string().as_bytes())
    }

    fn preview(&self) -> OrderEditPreview {
        let locale = Locale::from_tag(&self.ctx.locale);
        let money = |minor| Money::new(minor, self.edit.priced.currency).view(locale);
        let changed = |items: &[Item]| {
            items
                .iter()
                .map(|i| ChangedItem {
                    sku: i.sku.clone(),
                    name: i.name.clone(),
                    options_label: i.options_label.clone(),
                    quantity: i.quantity(),
                    total: money(i.price.gross_minor),
                })
                .collect()
        };
        OrderEditPreview {
            added: changed(&self.edit.added),
            removed: changed(&self.edit.removed),
            vat: self
                .edit
                .priced
                .vat_recap
                .iter()
                .map(|r| VatRow {
                    rate: r.tax_rate.to_string(),
                    net: money(r.net_minor),
                    vat: money(r.vat_minor),
                    gross: money(r.gross_minor),
                })
                .collect(),
            old_total: money(self.order.total_minor),
            new_total: money(self.new_total()),
            difference: money(self.new_total() - self.order.total_minor),
            refund: Some(self.refund_minor()).filter(|m| *m > 0).map(money),
            needs_iban: self.needs_iban(),
            documents: self.documents().to_vec(),
            confirmation: self.confirmation(),
        }
    }
}

fn is_paid(o: &OrderRow) -> bool {
    matches!(o.payment_status.as_str(), "paid" | "partially_refunded")
}

impl Item {
    fn quantity(&self) -> i32 {
        i32::try_from(self.price.quantity).unwrap_or(i32::MAX)
    }
}

struct Agreed {
    market_id: Uuid,
    locale: String,
    ship_to_country: String,
    vat_payer: bool,
    vat_decision: Option<Value>,
    shipping_method_id: Option<Uuid>,
    open_exception: bool,
}

async fn agreed(tx: &mut TenantTx, order_id: Uuid) -> Result<Agreed, Error> {
    Ok(sqlx::query_as!(
        Agreed,
        r#"SELECT market_id, locale, ship_to_country, vat_payer, vat_decision, shipping_method_id,
                  exception IS NOT NULL AND exception_resolved_at IS NULL AS "open_exception!"
           FROM orders WHERE id = $1"#,
        order_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn check_editable(tx: &mut TenantTx, o: &OrderRow, agreed: &Agreed) -> Result<(), Error> {
    match o.status.as_str() {
        "cancelled" => return Err(conflict("order_cancelled", "the order is cancelled")),
        "shipped" | "delivered" | "returned" => {
            return Err(conflict("order_shipped", "the order has already shipped"));
        }
        _ => {}
    }
    let paid = is_paid(o);
    if !paid && !matches!(o.payment_status.as_str(), "unpaid" | "failed") {
        return Err(conflict("order_refunded", "the money already went back"));
    }
    if paid && MethodKind::parse(&o.payment_method)?.is_cod() {
        return Err(conflict(
            "cash_collected",
            "the cash was already collected; refund or cancel the order instead",
        ));
    }
    if agreed.open_exception {
        return Err(conflict(
            "payment_exception",
            "the order holds money it cannot keep; settle that first",
        ));
    }
    if !paid && o.payment_expires_at.is_some_and(|e| e <= Utc::now()) {
        return Err(conflict(
            "payment_window_closed",
            "the time to pay this order ran out",
        ));
    }
    if crate::fulfillment::live(tx, o.id).await?.is_some() {
        return Err(conflict(
            "label_exists",
            "the order has a parcel label; cancel the label first",
        ));
    }
    if paid {
        invoicing::ensure_no_invoice_pending(tx, o.id).await?;
        if refunds::edit_refund_pending(tx, o.id).await? {
            return Err(conflict(
                "refund_pending",
                "the refund of the last change is still on its way; wait until it is done",
            ));
        }
    }
    Ok(())
}

async fn items(tx: &mut TenantTx, order_id: Uuid) -> Result<Vec<Item>, Error> {
    sqlx::query!(
        "SELECT id, position, variant_id, product_id, sku, name, options_label, quantity,
                unit_gross_minor, base_minor, discount_minor, total_minor, tax_rate, tax_minor,
                net_minor
         FROM order_lines WHERE order_id = $1 ORDER BY position",
        order_id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|l| {
        Ok(Item {
            position: l.position,
            variant_id: l.variant_id,
            product_id: l.product_id,
            sku: l.sku,
            name: l.name,
            options_label: l.options_label,
            price: PricedLine {
                id: l.id,
                quantity: l.quantity.unsigned_abs(),
                unit_price_minor: l.unit_gross_minor,
                tax_rate: orders::stored(&l.tax_rate)?,
                base_minor: l.base_minor,
                discount_minor: l.discount_minor,
                gross_minor: l.total_minor,
                vat_minor: l.tax_minor,
                net_minor: l.net_minor,
            },
        })
    })
    .collect()
}

async fn todays_items(
    tx: &mut TenantTx,
    ctx: &Context,
    agreed: &Agreed,
    add: &[NewLine],
) -> Result<Vec<Item>, Error> {
    if add.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query("SAVEPOINT todays_items")
        .execute(&mut **tx)
        .await?;
    let (id, _) = cart::create(tx, ctx).await?;
    sqlx::query!(
        "UPDATE carts SET ship_to_country = $2 WHERE id = $1",
        id,
        agreed.ship_to_country
    )
    .execute(&mut **tx)
    .await?;
    let cart = CartRef {
        id,
        market_id: ctx.market.id,
    };
    for line in add {
        cart::add_line(tx, ctx, &cart, line).await?;
    }
    let mut today = cart::priced(tx, ctx, id).await?;
    today
        .lines
        .sort_by_key(|l| add.iter().position(|a| a.variant_id == l.variant_id));
    sqlx::query("ROLLBACK TO SAVEPOINT todays_items")
        .execute(&mut **tx)
        .await?;
    let decision: Option<VatDecision> = agreed
        .vat_decision
        .clone()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| Error::Internal(format!("stored VAT decision: {e}")))?;
    let mut priced = price_cart(&CartInput {
        vat_payer: agreed.vat_payer,
        ..today.input
    })?;
    if decision.is_some_and(|d| !d.treatment.is_standard()) {
        priced = priced.without_vat();
    }
    let mut lines: BTreeMap<Uuid, PricedLine> =
        priced.lines.into_iter().map(|l| (l.id, l)).collect();
    today
        .lines
        .into_iter()
        .map(|meta| {
            let price = lines
                .remove(&meta.id)
                .ok_or_else(|| conflict("cart_unavailable", "an added item is not for sale"))?;
            Ok(Item {
                position: 0,
                variant_id: Some(meta.variant_id),
                product_id: Some(meta.product_id),
                sku: meta.sku,
                name: meta.name,
                options_label: meta.label,
                price: PricedLine {
                    id: crate::id::new_id(),
                    ..price
                },
            })
        })
        .collect()
}

async fn fees(tx: &mut TenantTx, order: &OrderRow, vat_payer: bool) -> Result<Fees, Error> {
    let mut fees = Fees {
        currency: Currency::parse(&order.currency)
            .ok_or_else(|| Error::Internal(format!("stored currency {}", order.currency)))?,
        vat_payer,
        shipping: None,
        payment_fee_minor: None,
        fallback_rate: TaxRate::ZERO,
        cash_rounding: None,
    };
    for c in sqlx::query!(
        r#"SELECT kind, base_minor, discount_minor, portions->0->>'tax_rate' AS rate
           FROM order_charges WHERE order_id = $1"#,
        order.id
    )
    .fetch_all(&mut **tx)
    .await?
    {
        if let Some(rate) = c.rate {
            fees.fallback_rate = orders::stored(&rate)?;
        }
        match c.kind.as_str() {
            "shipping" => {
                fees.shipping = Some(ShippingFee {
                    base_minor: c.base_minor,
                    discount_minor: c.discount_minor,
                });
            }
            "payment_fee" => fees.payment_fee_minor = Some(c.base_minor),
            _ => {
                return Err(conflict(
                    "charge_not_supported",
                    "the order has a charge that a change of the items cannot price",
                ));
            }
        }
    }
    Ok(fees)
}

async fn charges(tx: &mut TenantTx, order: &OrderRow, vat_payer: bool) -> Result<Charges, Error> {
    let fees = fees(tx, order, vat_payer).await?;
    if !is_paid(order) {
        return Ok(Charges::Anew(fees));
    }
    let bad = |e: serde_json::Error| Error::Internal(format!("stored charge: {e}"));
    let charges = sqlx::query!(
        "SELECT kind, base_minor, discount_minor, total_minor, tax_minor, net_minor, portions
         FROM order_charges WHERE order_id = $1 ORDER BY kind DESC",
        order.id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|c| {
        Ok(PricedCharge {
            kind: serde_json::from_value(json!(c.kind)).map_err(bad)?,
            base_minor: c.base_minor,
            discount_minor: c.discount_minor,
            gross_minor: c.total_minor,
            vat_minor: c.tax_minor,
            net_minor: c.net_minor,
            portions: serde_json::from_value(c.portions).map_err(bad)?,
        })
    })
    .collect::<Result<_, Error>>()?;
    Ok(Charges::AsPaid {
        currency: fees.currency,
        vat_payer,
        charges,
    })
}

async fn settle(tx: &mut TenantTx, order: &OrderRow, edit: &Edit) -> Result<Settlement, Error> {
    let less = order.total_minor - edit.priced.total_minor;
    if less < 0 {
        return Err(conflict(
            "total_higher",
            "the order is paid and the change makes it more expensive; make a second order for \
             the added items",
        ));
    }
    let payment = payments::refundable(tx, &[order.id])
        .await?
        .into_iter()
        .find(|p| p.retained)
        .ok_or_else(|| Error::Internal(format!("paid order {} without payment", order.id)))?;
    let mut kept = invoicing::order_source(tx, order.id).await?;
    kept.lines = edit
        .items
        .iter()
        .map(|i| SourceLine {
            id: i.price.id,
            name: i.name.clone(),
            options_label: i.options_label.clone(),
            sku: i.sku.clone(),
            quantity: i.quantity(),
            unit_gross_minor: i.price.unit_price_minor,
            total_minor: i.price.gross_minor,
            tax_rate: i.price.tax_rate,
            tax_minor: i.price.vat_minor,
        })
        .collect();
    refunds::leave_out_refunded(tx, order.id, &mut kept, None).await?;
    let locale = Locale::from_tag(&kept.locale);
    let money = |minor| Money::new(minor, edit.priced.currency).view(locale);
    let mut documents: Vec<EditDocument> = invoicing::credits(tx, order.id, &kept)
        .await?
        .into_iter()
        .map(|c| EditDocument {
            kind: DocumentKind::CreditNote,
            total: money(-c.lines.iter().map(|l| l.gross_minor).sum::<i64>()),
            corrects: Some(c.original.number),
        })
        .collect();
    let invoiced = invoicing::invoice_of(tx, order.id).await?.is_some();
    let own_invoice = invoiced && !edit.added.is_empty();
    if own_invoice {
        documents.push(EditDocument {
            kind: DocumentKind::Invoice,
            total: money(edit.added.iter().map(|i| i.price.gross_minor).sum()),
            corrects: None,
        });
    }
    Ok(Settlement {
        attempt: payment.attempt_id,
        refund_minor: less.min(payment.left()),
        kept,
        documents,
        own_invoice,
    })
}

async fn check_weight(tx: &mut TenantTx, method: Option<Uuid>, edit: &Edit) -> Result<(), Error> {
    let Some(method) = method.filter(|_| !edit.added.is_empty()) else {
        return Ok(());
    };
    let (variants, pieces): (Vec<Uuid>, Vec<i32>) = pieces(&edit.items).into_iter().unzip();
    let weight = sqlx::query_scalar!(
        r#"SELECT coalesce(sum(coalesce(v.weight_g, 0)::bigint * p.n), 0)::bigint AS "w!"
           FROM unnest($1::uuid[], $2::int[]) AS p (id, n) JOIN variants v ON v.id = p.id"#,
        &variants,
        &pieces
    )
    .fetch_one(&mut **tx)
    .await?;
    let method = shipping::get(tx, method).await?;
    if method.quote(edit.priced.goods_minor, weight).is_none() {
        return Err(conflict(
            "shipping_unavailable",
            "the shipping method cannot carry this order",
        ));
    }
    Ok(())
}

fn pieces(items: &[Item]) -> BTreeMap<Uuid, i32> {
    let mut out = BTreeMap::new();
    for i in items {
        if let Some(v) = i.variant_id {
            *out.entry(v).or_default() += i.quantity();
        }
    }
    out
}

async fn prepare(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    order_id: Uuid,
    changes: &ItemChanges,
) -> Result<Prepared, Error> {
    let order = orders::lock(tx, order_id).await?;
    let agreed = agreed(tx, order_id).await?;
    check_editable(tx, &order, &agreed).await?;
    let old = items(tx, order_id).await?;
    let (refunded, _) = refunds::reversed(tx, order_id).await?;
    let mut removed = BTreeMap::new();
    let mut add = Vec::new();
    for line in &changes.add {
        add_pieces(&mut add, line)?;
    }
    let mut seen = HashSet::new();
    for c in &changes.lines {
        if c.quantity < 0 || !seen.insert(c.order_line_id) {
            return Err(invalid(
                "invalid_quantity",
                "name each line once, with 0 or more pieces",
            ));
        }
        let item = old
            .iter()
            .find(|i| i.price.id == c.order_line_id)
            .ok_or_else(|| conflict("order_changed", "an item is no longer in the order"))?;
        let more = c.quantity - item.quantity();
        if more < 0 {
            let refunded = refunded.get(&c.order_line_id).map_or(0, |r| r.quantity);
            if c.quantity < refunded {
                return Err(conflict(
                    "already_refunded",
                    "some of these pieces were already refunded and cannot be removed",
                ));
            }
            removed.insert(c.order_line_id, -more);
        } else if more > 0 {
            let line = NewLine {
                variant_id: item
                    .variant_id
                    .ok_or_else(|| invalid("unknown_variant", "this variant is not for sale"))?,
                quantity: more,
            };
            add_pieces(&mut add, &line)?;
        }
    }
    if removed.is_empty() && add.is_empty() {
        return Err(invalid(
            "nothing_to_change",
            "the order already has these items",
        ));
    }
    let locale = Some(agreed.locale.as_str());
    let mut ctx = storefront::context(tx, urls, agreed.market_id, locale, Utc::now()).await?;
    ctx.origin = orders::origin(tx, order_id).await?;
    if !add.is_empty() && ctx.market.currency.code() != order.currency {
        return Err(conflict(
            "currency_changed",
            "the market now sells in another currency than this order",
        ));
    }
    let added = todays_items(tx, &ctx, &agreed, &add).await?;
    let charges = charges(tx, &order, agreed.vat_payer).await?;
    let edit = price_edit(&old, &removed, &refunded, added, charges)?;
    if edit.items.is_empty() {
        return Err(conflict(
            "last_item",
            "an order needs at least one item; cancel the order instead",
        ));
    }
    check_weight(tx, agreed.shipping_method_id, &edit).await?;
    let settlement = if is_paid(&order) {
        Some(settle(tx, &order, &edit).await?)
    } else {
        None
    };
    Ok(Prepared {
        order,
        ctx,
        old,
        edit,
        settlement,
    })
}

fn add_pieces(add: &mut Vec<NewLine>, line: &NewLine) -> Result<(), Error> {
    cart::check_quantity(line.quantity, false)?;
    if let Some(same) = add.iter_mut().find(|l| l.variant_id == line.variant_id) {
        same.quantity = same.quantity.saturating_add(line.quantity);
        return Ok(());
    }
    if add.len() >= usize::try_from(cart::MAX_LINES).unwrap_or(usize::MAX) {
        return Err(cart::too_many_lines());
    }
    add.push(line.clone());
    Ok(())
}

pub async fn preview(
    db: &PgPool,
    urls: &PublicUrls,
    tenant_id: Uuid,
    order_id: Uuid,
    changes: &ItemChanges,
) -> Result<OrderEditPreview, Error> {
    let mut tx = tenant_tx(db, tenant_id).await?;
    let shown = prepare(&mut tx, urls, order_id, changes).await?.preview();
    tx.rollback().await?;
    Ok(shown)
}

#[allow(clippy::too_many_arguments)]
pub async fn apply(
    db: &PgPool,
    cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    may_refund: bool,
    order_id: Uuid,
    key: &str,
    input: &OrderEditInput,
) -> Result<Answer, Error> {
    let request = Request {
        urls,
        actor,
        may_refund,
        order_id,
        key,
        input,
    };
    let mut step = price_and_write(db, tenant_id, &request, &[]).await?;
    if let Step::CancelFirst { account, intents } = &step {
        let stripe = cfg
            .stripe
            .as_ref()
            .ok_or_else(|| Error::Unavailable("stripe is not configured".into()))?;
        for intent in intents {
            stripe.ensure_intent_cancelled(account, intent).await?;
        }
        step = price_and_write(db, tenant_id, &request, intents).await?;
    }
    match step {
        Step::Answered(answer) => Ok(answer),
        Step::PayOut { answer, refund } => {
            if let Err(e) = refunds::resume(db, cfg, urls, tenant_id, refund).await {
                tracing::warn!(%refund, error = %e, "refund of an order change not final yet");
            }
            Ok(answer)
        }
        Step::CancelFirst { .. } => Err(payments::in_progress()),
    }
}

struct Request<'a> {
    urls: &'a PublicUrls,
    actor: &'a str,
    may_refund: bool,
    order_id: Uuid,
    key: &'a str,
    input: &'a OrderEditInput,
}

enum Step {
    Answered(Answer),
    PayOut {
        answer: Answer,
        refund: Uuid,
    },
    CancelFirst {
        account: String,
        intents: Vec<String>,
    },
}

async fn price_and_write(
    db: &PgPool,
    tenant_id: Uuid,
    r: &Request<'_>,
    cancelled: &[String],
) -> Result<Step, Error> {
    let bad = |e: serde_json::Error| Error::Internal(e.to_string());
    let op = format!("POST /admin/v1/orders/{}/edits", r.order_id);
    let hash = idempotency::request_hash(&serde_json::to_vec(r.input).map_err(bad)?);
    let mut tx = tenant_tx(db, tenant_id).await?;
    if let Some(stored) = idempotency::begin(&mut tx, &op, r.key, &hash).await? {
        return Ok(Step::Answered(Answer::Applied(stored.body)));
    }
    let mut p = prepare(&mut tx, r.urls, r.order_id, &r.input.changes).await?;
    if p.confirmation() != r.input.confirmation {
        tx.rollback().await?;
        return Ok(Step::Answered(Answer::Outdated(Box::new(p.preview()))));
    }
    if p.refund_minor() > 0 && !r.may_refund {
        return Err(Error::Forbidden {
            code: "insufficient_role",
        });
    }
    let iban = refunds::clean_iban(r.input.iban.as_deref())?;
    if p.needs_iban() && iban.is_none() {
        return Err(invalid(
            "iban_required",
            "enter the account the money goes back to",
        ));
    }
    let intents = payable_intents(&mut tx, &p).await?;
    if intents.iter().any(|i| !cancelled.contains(i)) {
        let account = stripe::account(&mut tx).await?.ok_or(Error::NotFound)?;
        tx.rollback().await?;
        return Ok(Step::CancelFirst {
            account: account.account_id,
            intents,
        });
    }
    let shown = p.preview();
    let refund = write(&mut tx, &mut p, &shown, r.actor, iban).await?;
    let body = serde_json::to_value(shown).map_err(bad)?;
    idempotency::finish(&mut tx, &op, r.key, 200, &body).await?;
    tx.commit().await?;
    let answer = Answer::Applied(body);
    Ok(match refund {
        Some(refund) => Step::PayOut { answer, refund },
        None => Step::Answered(answer),
    })
}

async fn payable_intents(tx: &mut TenantTx, p: &Prepared) -> Result<Vec<String>, Error> {
    if p.settlement.is_some() || p.new_total() == p.order.total_minor {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar!(
        r#"SELECT provider_ref AS "provider_ref!" FROM payment_attempts
           WHERE order_id = $1 AND method = 'stripe' AND status IN ('pending', 'failed')
             AND provider_ref IS NOT NULL ORDER BY id"#,
        p.order.id
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn write(
    tx: &mut TenantTx,
    p: &mut Prepared,
    shown: &OrderEditPreview,
    actor: &str,
    iban: Option<String>,
) -> Result<Option<Uuid>, Error> {
    let id = crate::id::new_id();
    move_stock(tx, id, &p.old, &p.edit.items).await?;
    write_items(tx, p).await?;
    write_totals(tx, p).await?;
    let json = |v: &[Item], total: i64| json!({ "lines": v, "total_minor": total });
    let (old_total, new_total) = (p.order.total_minor, p.new_total());
    let now = Utc::now();
    let own_invoice = p.settlement.as_ref().is_some_and(|s| s.own_invoice);
    sqlx::query!(
        "INSERT INTO order_edits (id, tenant_id, order_id, before, after, actor, taxed_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        tx.tenant_id(),
        p.order.id,
        json(&p.old, old_total),
        json(&p.edit.items, new_total),
        actor,
        own_invoice.then(|| prague::date(now))
    )
    .execute(&mut **tx)
    .await?;
    let refund = match p.settlement.take() {
        Some(s) => settle_paid(tx, p, s, id, actor, iban.clone(), now).await?,
        None => {
            ask_for_payment(tx, p, actor).await?;
            None
        }
    };
    let data = json!({ "edit_id": id, "added": shown.added, "removed": shown.removed,
                       "old_total_minor": old_total, "new_total_minor": new_total,
                       "currency": p.order.currency, "refund": shown.refund,
                       "documents": shown.documents });
    orders::event(tx, p.order.id, "items_changed", &data, actor).await?;
    audit::record(
        tx,
        actor,
        "order.items_changed",
        "order",
        Some(&p.order.id.to_string()),
        &data,
    )
    .await?;
    tell_customer(tx, p, id, shown, iban).await?;
    Ok(refund)
}

async fn settle_paid(
    tx: &mut TenantTx,
    p: &mut Prepared,
    s: Settlement,
    edit_id: Uuid,
    actor: &str,
    iban: Option<String>,
    now: DateTime<Utc>,
) -> Result<Option<Uuid>, Error> {
    let order_id = p.order.id;
    let reason = match Locale::from_tag(&s.kept.locale) {
        Locale::Cs => "změna objednávky",
        Locale::Sk => "zmena objednávky",
        Locale::En => "order changed",
    };
    let (edit, why) = (Some(edit_id), Some(reason));
    let notes = invoicing::issue_credit_notes(tx, order_id, &s.kept, edit, why, actor, now).await?;
    if s.own_invoice {
        invoicing::queue_edit_invoice(tx, order_id, edit_id).await?;
    }
    if s.refund_minor == 0 {
        return Ok(None);
    }
    p.order.total_minor = p.new_total();
    let details = RefundDetails {
        iban,
        credit_note_id: notes.first().copied(),
        edit_id: Some(edit_id),
        ..RefundDetails::default()
    };
    let (attempt, amount) = (s.attempt, s.refund_minor);
    refunds::record_edit_refund(tx, &mut p.order, attempt, amount, reason, actor, &details)
        .await
        .map(Some)
}

async fn tell_customer(
    tx: &mut TenantTx,
    p: &Prepared,
    edit_id: Uuid,
    shown: &OrderEditPreview,
    iban: Option<String>,
) -> Result<(), Error> {
    let (ctx, order_id) = (&p.ctx, p.order.id);
    let o = orders::view(tx, order_id).await?;
    let method = o.payment.method;
    let unpaid = matches!(
        o.payment.status,
        PaymentStatus::Unpaid | PaymentStatus::Failed
    );
    let refund = shown.refund.as_ref().map(|back| {
        let amount = Money::new(back.amount_minor, o.currency).format(Locale::from_tag(&o.locale));
        json!({ "amount": amount, "iban": iban.as_deref().unwrap_or_default(),
                "method": match (method, &iban) {
                    (MethodKind::Stripe, _) => "card",
                    (_, Some(_)) => "bank",
                    _ => "other",
                } })
    });
    let pays_online = unpaid && method.is_online();
    let token = if pays_online {
        orders::issue_payment_token(tx, order_id).await?
    } else {
        orders::issue_token(tx, order_id).await?
    };
    let links = storefront::links(tx, ctx).await?;
    let brand = Brand::load(tx, ctx.base_url.clone()).await?;
    notifications::enqueue(
        tx,
        &brand,
        Email {
            template: Template::OrderChanged,
            stream: Stream::Transactional,
            to: &o.email,
            locale: &o.locale,
            vars: json!({
                "order": order_vars(&o, links.href(PlatformLink::Order(&token))),
                "bank": if unpaid { bank_vars(&o) } else { Value::Null },
                "cod": method.is_cod(),
                "pay_until": due(&o).filter(|_| pays_online),
                "replaced": unpaid && !method.is_cod() && shown.difference.amount_minor != 0,
                "refund": refund,
            }),
            idempotency_key: format!("order_changed:{edit_id}"),
            sensitive: true,
        },
    )
    .await?;
    Ok(())
}

async fn move_stock(
    tx: &mut TenantTx,
    edit_id: Uuid,
    old: &[Item],
    new: &[Item],
) -> Result<(), Error> {
    let mut delta = pieces(new);
    for (variant, n) in pieces(old) {
        *delta.entry(variant).or_default() -= n;
    }
    let ref_id = edit_id.to_string();
    let r = MovementRef {
        ref_type: "order_edit",
        ref_id: &ref_id,
    };
    for (variant, n) in delta {
        if n > 0 {
            inventory::reserve(tx, &r, variant, n).await?;
        } else if n < 0 {
            inventory::release(tx, &r, variant, -n).await?;
        }
    }
    Ok(())
}

async fn write_items(tx: &mut TenantTx, p: &Prepared) -> Result<(), Error> {
    let kept: Vec<Uuid> = p.edit.items.iter().map(|i| i.price.id).collect();
    sqlx::query!(
        "DELETE FROM order_lines WHERE order_id = $1 AND id <> ALL($2)",
        p.order.id,
        &kept
    )
    .execute(&mut **tx)
    .await?;
    for i in &p.edit.items {
        sqlx::query!(
            "INSERT INTO order_lines (id, tenant_id, order_id, position, variant_id, product_id,
                 sku, name, options_label, quantity, unit_gross_minor, base_minor, discount_minor,
                 total_minor, tax_rate, tax_minor, net_minor)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
             ON CONFLICT (id) DO UPDATE SET quantity = EXCLUDED.quantity,
                 base_minor = EXCLUDED.base_minor, discount_minor = EXCLUDED.discount_minor,
                 total_minor = EXCLUDED.total_minor, tax_minor = EXCLUDED.tax_minor,
                 net_minor = EXCLUDED.net_minor",
            i.price.id,
            tx.tenant_id(),
            p.order.id,
            i.position,
            i.variant_id,
            i.product_id,
            i.sku,
            i.name,
            i.options_label,
            i.quantity(),
            i.price.unit_price_minor,
            i.price.base_minor,
            i.price.discount_minor,
            i.price.gross_minor,
            i.price.tax_rate.to_string(),
            i.price.vat_minor,
            i.price.net_minor
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn write_totals(tx: &mut TenantTx, p: &Prepared) -> Result<(), Error> {
    let bad = |e: serde_json::Error| Error::Internal(e.to_string());
    let priced = &p.edit.priced;
    for c in &priced.charges {
        sqlx::query!(
            "UPDATE order_charges SET tax_minor = $3, net_minor = $4, portions = $5
             WHERE order_id = $1 AND kind = $2",
            p.order.id,
            match c.kind {
                ChargeKind::Shipping => "shipping",
                ChargeKind::PaymentFee => "payment_fee",
                ChargeKind::Rounding => "rounding",
            },
            c.vat_minor,
            c.net_minor,
            serde_json::to_value(&c.portions).map_err(bad)?
        )
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query!(
        "UPDATE orders SET subtotal_minor = $2, discount_minor = $3, tax_minor = $4,
             total_minor = $5, vat_recap = $6, updated_at = now()
         WHERE id = $1",
        p.order.id,
        priced.lines.iter().map(|l| l.base_minor).sum::<i64>(),
        priced.lines.iter().map(|l| l.discount_minor).sum::<i64>(),
        priced.vat_minor,
        priced.total_minor,
        serde_json::to_value(&priced.vat_recap).map_err(bad)?
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn ask_for_payment(tx: &mut TenantTx, p: &mut Prepared, actor: &str) -> Result<(), Error> {
    let total = p.new_total();
    let same_total = total == p.order.total_minor;
    let method = MethodKind::parse(&p.order.payment_method)?;
    let expires_at =
        (!method.is_cod()).then(|| Utc::now() + Duration::days(STAFF_ORDER_PAYMENT_DAYS));
    sqlx::query!(
        "UPDATE orders SET payment_expires_at = $2 WHERE id = $1",
        p.order.id,
        expires_at
    )
    .execute(&mut **tx)
    .await?;
    if method.is_online() && !same_total {
        sqlx::query!(
            "UPDATE payment_attempts SET status = 'expired', updated_at = now(),
                 completed_at = coalesce(completed_at, now())
             WHERE order_id = $1 AND status IN ('pending', 'failed')",
            p.order.id
        )
        .execute(&mut **tx)
        .await?;
        if p.order.payment_status == "failed" {
            orders::apply_payment(tx, &mut p.order, PaymentCommand::Retry, actor).await?;
        }
        let currency = p.order.currency.clone();
        payments::create_attempt(tx, p.order.id, method, total, &currency, expires_at, None)
            .await?;
        return Ok(());
    }
    let Some(open) = sqlx::query!(
        "SELECT id, instructions FROM payment_attempts WHERE order_id = $1 AND status = 'pending'",
        p.order.id
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(());
    };
    sqlx::query!(
        "UPDATE payment_attempts SET amount_minor = $2, instructions = $3, expires_at = $4,
             updated_at = now()
         WHERE id = $1",
        open.id,
        total,
        open.instructions
            .map(|i| bank::for_amount(i, total))
            .transpose()?,
        expires_at
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::cart::LineInput;

    fn item(position: i32, price: PricedLine) -> Item {
        Item {
            position,
            variant_id: None,
            product_id: None,
            sku: String::new(),
            name: String::new(),
            options_label: String::new(),
            price,
        }
    }

    fn today(unit: i64, rate: u32) -> Item {
        let priced = price_cart(&CartInput {
            currency: Currency::Czk,
            vat_payer: true,
            lines: vec![LineInput {
                id: Uuid::from_u128(9),
                quantity: 1,
                unit_price_minor: unit,
                tax_rate: TaxRate(rate),
            }],
            coupon: None,
            shipping_minor: None,
            payment_fee_minor: None,
            fallback_rate: TaxRate(2100),
            cash_rounding: None,
        })
        .unwrap();
        item(0, priced.lines[0].clone())
    }

    fn fees(shipping: i64) -> Fees {
        Fees {
            currency: Currency::Czk,
            vat_payer: true,
            shipping: Some(ShippingFee {
                base_minor: shipping,
                discount_minor: 0,
            }),
            payment_fee_minor: None,
            fallback_rate: TaxRate(2100),
            cash_rounding: None,
        }
    }

    #[test]
    fn kept_pieces_keep_their_coupon_and_shipping_follows_the_new_vat_rates() {
        let line = PricedLine {
            id: Uuid::from_u128(1),
            quantity: 3,
            unit_price_minor: 12_100,
            tax_rate: TaxRate(2100),
            base_minor: 36_300,
            discount_minor: 3_630,
            gross_minor: 32_670,
            vat_minor: 5_670,
            net_minor: 27_000,
        };
        let edit = price_edit(
            &[item(0, line.clone())],
            &[(line.id, 1)].into(),
            &HashMap::new(),
            vec![today(11_200, 1200)],
            Charges::Anew(fees(9_900)),
        )
        .unwrap();
        let removed = &edit.removed[0].price;
        assert_eq!((removed.gross_minor, removed.vat_minor), (10_890, 1_890));
        let [kept, added] = &edit.priced.lines[..] else {
            panic!("two lines");
        };
        assert_eq!((kept.quantity, kept.discount_minor), (2, 2_420));
        assert_eq!((kept.gross_minor, kept.vat_minor), (21_780, 3_780));
        assert_eq!((added.discount_minor, added.gross_minor), (0, 11_200));
        assert_eq!(edit.priced.total_minor, 42_880);
        let recap: Vec<_> = edit
            .priced
            .vat_recap
            .iter()
            .map(|r| (r.tax_rate, r.gross_minor, r.vat_minor))
            .collect();
        assert_eq!(
            recap,
            [
                (TaxRate(1200), 14_562, 1_560),
                (TaxRate(2100), 28_318, 4_915)
            ]
        );
        assert_eq!(edit.items[1].position, 1);
    }

    #[test]
    fn a_piece_refunded_before_and_the_invoiced_shipping_stay_as_they_were() {
        let line = PricedLine {
            id: Uuid::from_u128(1),
            quantity: 3,
            unit_price_minor: 4_000,
            tax_rate: TaxRate(2100),
            base_minor: 12_000,
            discount_minor: 2_000,
            gross_minor: 10_000,
            vat_minor: 1_736,
            net_minor: 8_264,
        };
        let refunded = Reversed {
            quantity: 1,
            gross_minor: 3_333,
            vat_minor: 579,
        };
        let shipping = price_fees(vec![line.clone()], fees(9_900)).unwrap().charges;
        let edit = price_edit(
            &[item(0, line.clone())],
            &[(line.id, 1)].into(),
            &[(line.id, refunded)].into(),
            vec![today(11_200, 1200)],
            Charges::AsPaid {
                currency: Currency::Czk,
                vat_payer: true,
                charges: shipping.clone(),
            },
        )
        .unwrap();
        let (gone, kept) = (&edit.removed[0].price, &edit.priced.lines[0]);
        assert_eq!((gone.gross_minor, gone.vat_minor), (3_333, 578));
        assert_eq!((gone.base_minor, gone.discount_minor), (4_000, 667));
        assert_eq!((kept.quantity, kept.gross_minor), (2, 6_667));
        assert_eq!(kept.gross_minor - refunded.gross_minor, 3_334);
        assert_eq!(kept.vat_minor - refunded.vat_minor, 579);
        assert_eq!(edit.priced.charges, shipping);
        assert_eq!(edit.priced.total_minor, 6_667 + 11_200 + 9_900);
    }

    #[test]
    fn an_order_without_vat_gives_back_exactly_what_was_paid() {
        let line = PricedLine {
            id: Uuid::from_u128(1),
            quantity: 3,
            unit_price_minor: 83,
            tax_rate: TaxRate::ZERO,
            base_minor: 248,
            discount_minor: 0,
            gross_minor: 248,
            vat_minor: 0,
            net_minor: 248,
        };
        let edit = price_edit(
            &[item(0, line.clone())],
            &[(line.id, 1)].into(),
            &HashMap::new(),
            vec![],
            Charges::Anew(fees(100)),
        )
        .unwrap();
        let (gone, kept) = (&edit.removed[0].price, &edit.priced.lines[0]);
        assert_eq!((gone.gross_minor, gone.discount_minor), (82, 0));
        assert_eq!((kept.gross_minor, kept.discount_minor), (166, 0));
        assert_eq!((edit.priced.total_minor, edit.priced.vat_minor), (266, 0));
    }
}
