use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::status::{FulfillmentStatus, OrderStatus, PaymentStatus};
use super::{OrderFilter, matching_ids, stored};
use crate::audit;
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::money::Locale;
use crate::payments::MethodKind;
use crate::portability::product_file::{CsvFormat, csv_writer, guard};

pub const MAX_ROWS: usize = 50_000;
const BATCH: usize = 1000;
const FORMAT: CsvFormat = CsvFormat::Semicolon;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct OrderExport {
    /// The language of the headers, the states, the payment methods and the file name.
    pub locale: Locale,
    pub orders: ExportedOrders,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportedOrders {
    /// Every order the list shows with the same filter.
    Filter(Box<OrderFilter>),
    /// These orders only.
    Ids(Vec<Uuid>),
}

struct Row {
    number: i64,
    placed_at: DateTime<Utc>,
    status: String,
    payment_status: String,
    payment_method: String,
    fulfillment_status: String,
    market: String,
    email: String,
    phone: Option<String>,
    name: Option<String>,
    company: Option<String>,
    registration_number: Option<String>,
    tax_number: Option<String>,
    vat_number: Option<String>,
    street: Option<String>,
    city: Option<String>,
    postal_code: Option<String>,
    country: Option<String>,
    delivery_name: Option<String>,
    delivery_street: Option<String>,
    delivery_city: Option<String>,
    delivery_postal_code: Option<String>,
    delivery_country: Option<String>,
    delivery_method: Option<String>,
    item_count: i64,
    currency: String,
    subtotal_minor: i64,
    discount_minor: i64,
    shipping_minor: i64,
    payment_fee_minor: i64,
    rounding_minor: i64,
    tax_minor: i64,
    total_minor: i64,
}

#[derive(Clone, Copy)]
struct Words {
    cs: &'static str,
    sk: &'static str,
    en: &'static str,
}

const fn words(cs: &'static str, sk: &'static str, en: &'static str) -> Words {
    Words { cs, sk, en }
}

impl Words {
    fn text(self, locale: Locale) -> &'static str {
        match locale {
            Locale::Cs => self.cs,
            Locale::Sk => self.sk,
            Locale::En => self.en,
        }
    }
}

const FILE: Words = words("objednavky", "objednavky", "orders");

fn order_status(value: OrderStatus) -> Words {
    match value {
        OrderStatus::Pending => words("Čeká na potvrzení", "Čaká na potvrdenie", "Pending"),
        OrderStatus::Confirmed => words("Potvrzená", "Potvrdená", "Confirmed"),
        OrderStatus::Processing => words("Zpracovává se", "Spracúva sa", "Processing"),
        OrderStatus::Shipped => words("Odeslaná", "Odoslaná", "Shipped"),
        OrderStatus::Delivered => words("Doručená", "Doručená", "Delivered"),
        OrderStatus::Cancelled => words("Zrušená", "Zrušená", "Cancelled"),
        OrderStatus::Returned => words("Vrácená", "Vrátená", "Returned"),
    }
}

fn payment_status(value: PaymentStatus) -> Words {
    match value {
        PaymentStatus::Unpaid => words("Nezaplaceno", "Nezaplatené", "Unpaid"),
        PaymentStatus::Authorized => {
            words("Peníze na cestě", "Peniaze na ceste", "Money on its way")
        }
        PaymentStatus::Paid => words("Zaplaceno", "Zaplatené", "Paid"),
        PaymentStatus::PartiallyRefunded => {
            words("Částečně vráceno", "Čiastočne vrátené", "Partly refunded")
        }
        PaymentStatus::Refunded => words("Peníze vráceny", "Peniaze vrátené", "Refunded"),
        PaymentStatus::Failed => words("Platba selhala", "Platba zlyhala", "Payment failed"),
        PaymentStatus::Expired => words("Nezaplaceno včas", "Nezaplatené včas", "Not paid in time"),
    }
}

fn payment_method(value: MethodKind) -> Words {
    match value {
        MethodKind::Stripe => words(
            "Online platba (Stripe)",
            "Online platba (Stripe)",
            "Online payment (Stripe)",
        ),
        MethodKind::Payu => words("PayU", "PayU", "PayU"),
        MethodKind::Tatrapay => words("TatraPay", "TatraPay", "TatraPay"),
        MethodKind::Paypal => words("PayPal", "PayPal", "PayPal"),
        MethodKind::Besteron => words("Besteron", "Besteron", "Besteron"),
        MethodKind::Gopay => words("GoPay", "GoPay", "GoPay"),
        MethodKind::BankTransfer => words("Bankovní převod", "Bankový prevod", "Bank transfer"),
        MethodKind::Cod => words("Dobírka", "Dobierka", "Cash on delivery"),
        MethodKind::Fake => words("Testovací platba", "Testovacia platba", "Test payment"),
    }
}

fn fulfillment_status(value: FulfillmentStatus) -> Words {
    match value {
        FulfillmentStatus::Unfulfilled => words("Neodesláno", "Neodoslané", "Not shipped"),
        FulfillmentStatus::LabelCreated => {
            words("Štítek připraven", "Štítok pripravený", "Label ready")
        }
        FulfillmentStatus::Shipped => words("Odesláno", "Odoslané", "Shipped"),
        FulfillmentStatus::Delivered => words("Doručeno", "Doručené", "Delivered"),
        FulfillmentStatus::Returned => words("Vráceno", "Vrátené", "Returned"),
    }
}

enum Cell {
    Value(fn(&Row) -> String),
    Word(fn(&Row) -> Result<Words, Error>),
}
use Cell::{Value, Word};

impl Cell {
    fn text(&self, row: &Row, locale: Locale) -> Result<String, Error> {
        match self {
            Value(value) => Ok(value(row)),
            Word(word) => word(row).map(|words| words.text(locale).to_owned()),
        }
    }
}

fn text(value: &Option<String>) -> String {
    guard(value.as_deref().unwrap_or_default())
}

const COLUMNS: &[(Words, Cell)] = &[
    (
        words("Číslo objednávky", "Číslo objednávky", "Order number"),
        Value(|r| r.number.to_string()),
    ),
    (
        words("Datum objednávky", "Dátum objednávky", "Order date"),
        Value(|r| {
            let local = prague::local(r.placed_at);
            local.format("%d.%m.%Y %H:%M").to_string()
        }),
    ),
    (
        words("Stav objednávky", "Stav objednávky", "Order status"),
        Word(|r| stored(&r.status).map(order_status)),
    ),
    (
        words("Stav platby", "Stav platby", "Payment status"),
        Word(|r| stored(&r.payment_status).map(payment_status)),
    ),
    (
        words("Způsob platby", "Spôsob platby", "Payment method"),
        Word(|r| MethodKind::parse(&r.payment_method).map(payment_method)),
    ),
    (
        words("Stav doručení", "Stav doručenia", "Delivery status"),
        Word(|r| stored(&r.fulfillment_status).map(fulfillment_status)),
    ),
    (words("Trh", "Trh", "Market"), Value(|r| guard(&r.market))),
    (
        words("E-mail", "E-mail", "Email"),
        Value(|r| guard(&r.email)),
    ),
    (
        words("Telefon", "Telefón", "Phone"),
        Value(|r| text(&r.phone)),
    ),
    (words("Jméno", "Meno", "Name"), Value(|r| text(&r.name))),
    (
        words("Firma", "Firma", "Company"),
        Value(|r| text(&r.company)),
    ),
    (
        words("IČO", "IČO", "Company ID (IČO)"),
        Value(|r| text(&r.registration_number)),
    ),
    (
        words("DIČ (SK)", "DIČ (SK)", "Tax ID (DIČ)"),
        Value(|r| text(&r.tax_number)),
    ),
    (
        words("DIČ (CZ) / IČ DPH", "DIČ (CZ) / IČ DPH", "VAT ID"),
        Value(|r| text(&r.vat_number)),
    ),
    (
        words("Ulice", "Ulica", "Street"),
        Value(|r| text(&r.street)),
    ),
    (words("Město", "Mesto", "City"), Value(|r| text(&r.city))),
    (
        words("PSČ", "PSČ", "Postal code"),
        Value(|r| text(&r.postal_code)),
    ),
    (
        words("Země", "Krajina", "Country"),
        Value(|r| text(&r.country)),
    ),
    (
        words("Doručení: jméno", "Doručenie: meno", "Delivery: name"),
        Value(|r| text(&r.delivery_name)),
    ),
    (
        words("Doručení: ulice", "Doručenie: ulica", "Delivery: street"),
        Value(|r| text(&r.delivery_street)),
    ),
    (
        words("Doručení: město", "Doručenie: mesto", "Delivery: city"),
        Value(|r| text(&r.delivery_city)),
    ),
    (
        words("Doručení: PSČ", "Doručenie: PSČ", "Delivery: postal code"),
        Value(|r| text(&r.delivery_postal_code)),
    ),
    (
        words("Doručení: země", "Doručenie: krajina", "Delivery: country"),
        Value(|r| text(&r.delivery_country)),
    ),
    (
        words("Způsob dopravy", "Spôsob dopravy", "Shipping method"),
        Value(|r| text(&r.delivery_method)),
    ),
    (
        words("Kusů", "Kusov", "Items"),
        Value(|r| r.item_count.to_string()),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|r| r.currency.clone()),
    ),
    (
        words("Mezisoučet", "Medzisúčet", "Subtotal"),
        Value(|r| FORMAT.amount(r.subtotal_minor)),
    ),
    (
        words("Sleva", "Zľava", "Discount"),
        Value(|r| FORMAT.amount(r.discount_minor)),
    ),
    (
        words("Doprava", "Doprava", "Shipping"),
        Value(|r| FORMAT.amount(r.shipping_minor)),
    ),
    (
        words("Poplatek za platbu", "Poplatok za platbu", "Payment fee"),
        Value(|r| FORMAT.amount(r.payment_fee_minor)),
    ),
    (
        words("Zaokrouhlení", "Zaokrúhlenie", "Rounding"),
        Value(|r| FORMAT.amount(r.rounding_minor)),
    ),
    (
        words("DPH celkem", "DPH spolu", "VAT total"),
        Value(|r| FORMAT.amount(r.tax_minor)),
    ),
    (
        words("Celkem", "Spolu", "Total"),
        Value(|r| FORMAT.amount(r.total_minor)),
    ),
];

pub fn file_name(locale: Locale) -> String {
    let today = prague::local(Utc::now()).date();
    format!("{}-{today}.csv", FILE.text(locale))
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &OrderExport,
) -> Result<Vec<u8>, Error> {
    let internal = |e: csv::Error| Error::Internal(format!("order export: {e}"));
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    let ids = match &request.orders {
        ExportedOrders::Filter(filter) => matching_ids(&mut tx, filter, None, MAX_ROWS + 1).await?,
        ExportedOrders::Ids(ids) => {
            let any = OrderFilter::default();
            matching_ids(&mut tx, &any, Some(ids), MAX_ROWS + 1).await?
        }
    };
    if ids.len() > MAX_ROWS {
        return Err(invalid(
            "too_many_orders",
            format!("an export holds at most {MAX_ROWS} orders"),
        ));
    }
    let mut out = csv_writer(FORMAT);
    out.write_record(
        COLUMNS
            .iter()
            .map(|(header, _)| header.text(request.locale)),
    )
    .map_err(internal)?;
    for batch in ids.chunks(BATCH) {
        let rows = sqlx::query_as!(
            Row,
            r#"SELECT o.number, o.placed_at, o.status, o.payment_status, o.payment_method,
                      o.fulfillment_status, m.name AS market, o.email, o.phone,
                      b.name AS "name?", coalesce(o.company->>'name', b.company) AS company,
                      o.company->>'registration_number' AS registration_number,
                      o.company->>'tax_number' AS tax_number,
                      o.company->>'vat_number' AS vat_number,
                      b.street AS "street?", b.city AS "city?", b.postal_code AS "postal_code?",
                      b.country AS "country?", d.name AS "delivery_name?",
                      d.street AS "delivery_street?", d.city AS "delivery_city?",
                      d.postal_code AS "delivery_postal_code?", d.country AS "delivery_country?",
                      o.shipping_method_snapshot->>'name' AS delivery_method,
                      (SELECT coalesce(sum(l.quantity), 0) FROM order_lines l
                       WHERE l.order_id = o.id) AS "item_count!",
                      o.currency, o.subtotal_minor, o.discount_minor, o.shipping_minor,
                      o.payment_fee_minor, o.rounding_minor, o.tax_minor, o.total_minor
               FROM orders o
               JOIN markets m ON m.id = o.market_id
               LEFT JOIN order_addresses b ON b.order_id = o.id AND b.kind = 'billing'
               LEFT JOIN order_addresses d ON d.order_id = o.id AND d.kind = 'shipping'
               WHERE o.id = ANY($1) ORDER BY o.id DESC"#,
            batch
        )
        .fetch_all(&mut *tx)
        .await?;
        for row in &rows {
            let cells = COLUMNS
                .iter()
                .map(|(_, cell)| cell.text(row, request.locale));
            out.write_record(cells.collect::<Result<Vec<_>, _>>()?)
                .map_err(internal)?;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "order.exported",
        "order",
        None,
        &json!({ "rows": ids.len() }),
    )
    .await?;
    tx.commit().await?;
    out.into_inner()
        .map_err(|e| Error::Internal(format!("order export: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_says_what_the_admin_shows() {
        let admin = [
            (
                Locale::Cs,
                include_str!("../../../../apps/admin/src/i18n/cs.ts"),
            ),
            (
                Locale::Sk,
                include_str!("../../../../apps/admin/src/i18n/sk.ts"),
            ),
            (
                Locale::En,
                include_str!("../../../../apps/admin/src/i18n/en.ts"),
            ),
        ];
        let orders = OrderStatus::ALL
            .iter()
            .map(|s| (s.as_str(), order_status(*s)));
        let payments = PaymentStatus::ALL
            .iter()
            .map(|s| (s.as_str(), payment_status(*s)));
        let methods = MethodKind::ALL
            .iter()
            .map(|m| (m.as_str(), payment_method(*m)));
        let parcels = FulfillmentStatus::ALL
            .iter()
            .filter(|s| **s != FulfillmentStatus::Unfulfilled)
            .map(|s| (s.as_str(), fulfillment_status(*s)));
        let expected: Vec<_> = (orders.map(|w| ("orderStatuses", w)))
            .chain(payments.map(|w| ("paymentStatuses", w)))
            .chain(methods.map(|w| ("paymentKinds", w)))
            .chain(parcels.map(|w| ("shippingStates", w)))
            .collect();
        for (locale, texts) in admin {
            for (section, (key, words)) in &expected {
                let start = texts.find(&format!("\n  {section}: {{")).expect(section);
                let end = start + texts[start..].find("\n  },").expect(section);
                let line = format!("\n    {key}: \"{}\",", words.text(locale));
                assert!(
                    texts[start..end].contains(&line),
                    "{locale:?} {section}{line}"
                );
            }
        }
    }
}
