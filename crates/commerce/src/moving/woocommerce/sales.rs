//! Customers, orders, coupons and reviews.

use serde_json::Value;

use super::answer::{id, list, number, text, time, yes};
use super::{note, plain};
use crate::moving::decimal::Decimal;
use crate::moving::record::{
    Address, At, Benefit, Charge, Coupon, Customer, Data, Line, Note, Order, Record, Refund, Review,
};

fn joined(v: &Value, keys: [&str; 2], between: &str) -> Option<String> {
    let parts: Vec<String> = keys.iter().filter_map(|k| text(v, k)).collect();
    (!parts.is_empty()).then(|| parts.join(between))
}

fn address(v: &Value, key: &str) -> Option<Address> {
    let v = v.get(key)?;
    let found = Address {
        name: joined(v, ["first_name", "last_name"], " "),
        company: text(v, "company"),
        company_id: None,
        vat_id: None,
        street: joined(v, ["address_1", "address_2"], ", "),
        city: text(v, "city"),
        postal_code: text(v, "postcode"),
        country: text(v, "country"),
        phone: text(v, "phone"),
    };
    let has_place = found.street.is_some() || found.city.is_some() || found.postal_code.is_some();
    has_place.then_some(found)
}

pub(super) fn customer(v: &Value) -> Result<Record, Note> {
    let source = id(v, "id").ok_or_else(|| note("no_id", None, ""))?;
    let email = text(v, "email").ok_or_else(|| note("no_email", None, &source))?;
    let billing = address(v, "billing");
    let delivery = address(v, "shipping").filter(|d| {
        let same = |b: &Address| {
            Address {
                phone: d.phone.clone(),
                ..b.clone()
            } == *d
        };
        !billing.as_ref().is_some_and(same)
    });
    let of_billing = v.get("billing").unwrap_or(&Value::Null);
    Ok(Record {
        id: source,
        old_urls: Vec::new(),
        notes: Vec::new(),
        data: Data::Customer(Customer {
            email,
            name: joined(v, ["first_name", "last_name"], " ")
                .or_else(|| joined(of_billing, ["first_name", "last_name"], " ")),
            phone: text(of_billing, "phone"),
            locale: None,
            addresses: billing.into_iter().chain(delivery).collect(),
        }),
    })
}

/// A cart that was never sent, which WooCommerce keeps among the orders.
pub(super) fn is_cart(v: &Value) -> bool {
    matches!(
        text(v, "status").as_deref(),
        Some("checkout-draft" | "auto-draft")
    )
}

fn is_open(status: &str) -> bool {
    matches!(status, "pending" | "processing" | "on-hold")
}

/// An amount with its VAT, which WooCommerce keeps apart.
fn with_tax(v: &Value, net: &str, tax: &str) -> Option<Decimal> {
    let net = number(v, net)?;
    number(v, tax).map_or(Some(net), |tax| net.plus(tax))
}

/// `refunds` are the details of an order that has some.
pub(super) fn order(v: &Value, refunds: &[Value]) -> Result<Record, Note> {
    let source = id(v, "id").ok_or_else(|| note("no_id", None, ""))?;
    let shown = text(v, "number").unwrap_or_else(|| source.clone());
    let status = text(v, "status");
    if let Some(open) = status.as_deref().filter(|s| is_open(s)) {
        return Err(note("open_order", Some(open), &shown));
    }
    let missing = |field: &str| note("incomplete_order", Some(field), &shown);
    let placed_at = time(v, "date_created_gmt").ok_or_else(|| missing("date"))?;
    let total = number(v, "total").ok_or_else(|| missing("total"))?;
    let currency = text(v, "currency").ok_or_else(|| missing("currency"))?;
    let (fees, reductions): (Vec<Decimal>, Vec<Decimal>) = list(v, "fee_lines")
        .iter()
        .filter_map(|fee| with_tax(fee, "total", "total_tax"))
        .partition(|amount| !amount.is_negative());
    let sum = |first: Option<Decimal>, rest: Vec<Decimal>| {
        let all = rest.into_iter().map(Decimal::abs);
        first
            .into_iter()
            .chain(all)
            .reduce(|a, b| a.plus(b).unwrap_or(a))
    };
    let shipping: Vec<String> = list(v, "shipping_lines")
        .iter()
        .filter_map(|s| text(s, "method_title"))
        .map(|name| plain(&name))
        .collect();
    let billing = address(v, "billing");
    let contact = v.get("billing").unwrap_or(&Value::Null);
    let lines = list(v, "line_items").iter().filter_map(|line| {
        Some(Line {
            product: id(line, "product_id"),
            sku: text(line, "sku"),
            name: plain(&text(line, "name")?),
            quantity: number(line, "quantity")?,
            total: with_tax(line, "total", "total_tax"),
            unit_price: None,
        })
    });
    let refund = |r: &Value| {
        Some(Refund {
            at: time(r, "date_created_gmt"),
            amount: number(r, "amount").or_else(|| number(r, "total"))?.abs(),
            reason: text(r, "reason"),
        })
    };
    Ok(Record {
        id: source,
        old_urls: Vec::new(),
        notes: Vec::new(),
        data: Data::Order(Box::new(Order {
            number: shown,
            placed_at,
            customer: id(v, "customer_id"),
            email: text(contact, "email"),
            phone: text(contact, "phone"),
            status,
            currency,
            total,
            tax: number(v, "total_tax"),
            discount: sum(with_tax(v, "discount_total", "discount_tax"), reductions)
                .filter(|d| !d.is_zero()),
            shipping: (!shipping.is_empty()).then(|| Charge {
                name: shipping.join(", "),
                amount: with_tax(v, "shipping_total", "shipping_tax"),
            }),
            payment: text(v, "payment_method_title").map(|name| Charge {
                name: plain(&name),
                amount: sum(None, fees),
            }),
            lines: lines.collect(),
            refunds: refunds.iter().filter_map(refund).collect(),
            billing,
            delivery: address(v, "shipping"),
            note: text(v, "customer_note"),
        })),
    })
}

/// Only a code whose whole rule fits [`Coupon`]. That a code excludes others is no condition
/// here: a cart takes one code.
pub(super) fn coupon(v: &Value, currency: &str, net: bool, now: At) -> Result<Record, Note> {
    let code = text(v, "code").unwrap_or_default();
    let left_out = |why: &str| note("coupon_left_out", Some(why), &code);
    let source = id(v, "id").ok_or_else(|| note("no_id", None, &code))?;
    let above_zero = |key: &str| number(v, key).filter(|n| !n.is_zero());
    let ends_at = time(v, "date_expires_gmt");
    let used = number(v, "usage_count")
        .and_then(Decimal::whole)
        .unwrap_or(0);
    let uses_left = above_zero("usage_limit").map(|n| n.whole().unwrap_or(0) - used);
    let amount = above_zero("amount").filter(|n| !n.is_negative());
    let conditions = [
        ("product_ids", "products"),
        ("excluded_product_ids", "products"),
        ("product_categories", "categories"),
        ("excluded_product_categories", "categories"),
        ("product_brands", "brands"),
        ("exclude_product_brands", "brands"),
        ("email_restrictions", "customers"),
    ];
    let limited = conditions.iter().find(|(key, _)| !list(v, key).is_empty());
    let minimum = above_zero("minimum_amount");
    let why = if text(v, "status").is_some_and(|s| s != "publish") {
        Some("switched_off")
    } else if ends_at.is_some_and(|t| t <= now) {
        Some("expired")
    } else if uses_left.is_some_and(|n| n <= 0) {
        Some("used_up")
    } else if let Some((_, what)) = limited {
        Some(*what)
    } else if above_zero("usage_limit_per_user").is_some() {
        Some("per_customer")
    } else if above_zero("limit_usage_to_x_items").is_some() {
        Some("number_of_items")
    } else if above_zero("maximum_amount").is_some() {
        Some("maximum")
    } else if yes(v, "exclude_sale_items") {
        Some("sale_items")
    } else {
        None
    };
    if let Some(why) = why {
        return Err(left_out(why));
    }
    let kind = text(v, "discount_type").unwrap_or_default();
    let benefit = match (kind.as_str(), amount, yes(v, "free_shipping")) {
        (_, None, true) => Benefit::FreeShipping,
        ("percent", Some(n), false) => Benefit::Percent(n),
        ("fixed_cart", Some(n), false) => Benefit::Fixed(n),
        (_, Some(_), true) => return Err(left_out("free_shipping")),
        _ => return Err(left_out("kind")),
    };
    if net && (minimum.is_some() || matches!(benefit, Benefit::Fixed(_))) {
        return Err(left_out("without_vat"));
    }
    let in_money = minimum.is_some() || matches!(benefit, Benefit::Fixed(_));
    Ok(Record {
        id: source,
        old_urls: Vec::new(),
        notes: Vec::new(),
        data: Data::Coupon(Coupon {
            code: code.clone(),
            benefit,
            currency: in_money.then(|| currency.to_owned()),
            minimum,
            starts_at: None,
            ends_at,
            uses_left: uses_left.and_then(|n| u32::try_from(n).ok()),
        }),
    })
}

pub(super) fn review(v: &Value, locale: &str) -> Result<Record, Note> {
    let author = plain(&text(v, "reviewer").unwrap_or_default());
    let missing = |field: &str| note("incomplete_review", Some(field), &author);
    let rating = number(v, "rating").and_then(Decimal::whole);
    Ok(Record {
        id: id(v, "id").ok_or_else(|| missing("id"))?,
        old_urls: Vec::new(),
        notes: Vec::new(),
        data: Data::Review(Review {
            product: id(v, "product_id").ok_or_else(|| missing("product"))?,
            rating: rating
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| (1..=5).contains(n))
                .ok_or_else(|| missing("rating"))?,
            title: None,
            body: text(v, "review").ok_or_else(|| missing("text"))?,
            written_at: time(v, "date_created_gmt").ok_or_else(|| missing("date"))?,
            locale: Some(locale.to_owned()),
            author: author.clone(),
        }),
    })
}
