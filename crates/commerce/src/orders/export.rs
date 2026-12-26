use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{OrderFilter, matching_ids};
use crate::audit;
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::portability::product_file::{CsvFormat, csv_writer, guard};

pub const MAX_ROWS: usize = 50_000;
const BATCH: usize = 1000;
const FORMAT: CsvFormat = CsvFormat::Semicolon;

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrderExport {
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

type Cell = fn(&Row) -> String;

fn text(value: &Option<String>) -> String {
    guard(value.as_deref().unwrap_or_default())
}

const COLUMNS: &[(&str, Cell)] = &[
    ("order_number", |r| r.number.to_string()),
    ("placed_at", |r| {
        let local = prague::local(r.placed_at);
        local.format("%Y-%m-%d %H:%M").to_string()
    }),
    ("status", |r| r.status.clone()),
    ("payment_status", |r| r.payment_status.clone()),
    ("payment_method", |r| r.payment_method.clone()),
    ("fulfillment_status", |r| r.fulfillment_status.clone()),
    ("market", |r| guard(&r.market)),
    ("email", |r| guard(&r.email)),
    ("phone", |r| text(&r.phone)),
    ("name", |r| text(&r.name)),
    ("company", |r| text(&r.company)),
    ("registration_number", |r| text(&r.registration_number)),
    ("tax_number", |r| text(&r.tax_number)),
    ("vat_number", |r| text(&r.vat_number)),
    ("street", |r| text(&r.street)),
    ("city", |r| text(&r.city)),
    ("postal_code", |r| text(&r.postal_code)),
    ("country", |r| text(&r.country)),
    ("delivery_name", |r| text(&r.delivery_name)),
    ("delivery_street", |r| text(&r.delivery_street)),
    ("delivery_city", |r| text(&r.delivery_city)),
    ("delivery_postal_code", |r| text(&r.delivery_postal_code)),
    ("delivery_country", |r| text(&r.delivery_country)),
    ("delivery_method", |r| text(&r.delivery_method)),
    ("item_count", |r| r.item_count.to_string()),
    ("currency", |r| r.currency.clone()),
    ("subtotal", |r| FORMAT.amount(r.subtotal_minor)),
    ("discount", |r| FORMAT.amount(r.discount_minor)),
    ("shipping", |r| FORMAT.amount(r.shipping_minor)),
    ("payment_fee", |r| FORMAT.amount(r.payment_fee_minor)),
    ("rounding", |r| FORMAT.amount(r.rounding_minor)),
    ("vat", |r| FORMAT.amount(r.tax_minor)),
    ("total", |r| FORMAT.amount(r.total_minor)),
];

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &OrderExport,
) -> Result<Vec<u8>, Error> {
    let internal = |e: csv::Error| Error::Internal(format!("order export: {e}"));
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    let ids = match request {
        OrderExport::Filter(filter) => matching_ids(&mut tx, filter, None, MAX_ROWS + 1).await?,
        OrderExport::Ids(ids) => {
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
    out.write_record(COLUMNS.iter().map(|(header, _)| header))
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
            out.write_record(COLUMNS.iter().map(|(_, cell)| cell(row)))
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
