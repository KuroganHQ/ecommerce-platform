use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ArchivedOrder, ArchivedOrderFilter, count, rows};
use crate::audit;
use crate::list_export::Cell::Value;
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, day, optional, words,
};
use crate::money::Locale;
use crate::portability::product_file::guard;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ArchivedOrderExport {
    /// The language of the headers and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: ArchivedOrderFilter,
}

const FILE: Words = words("archiv-objednavek", "archiv-objednavok", "archived-orders");

fn address(order: &ArchivedOrder, part: &str) -> String {
    let address = order.address.as_ref();
    optional(address.and_then(|a| a.get(part)?.as_str()))
}

fn goods(order: &ArchivedOrder) -> String {
    let lines = order.lines.as_array().into_iter().flatten();
    let line = |l: &serde_json::Value| {
        let name = l.get("name").and_then(|n| n.as_str())?;
        let quantity = l.get("quantity").and_then(serde_json::Value::as_i64)?;
        Some(format!("{quantity}× {name}"))
    };
    lines.filter_map(line).collect::<Vec<_>>().join("; ")
}

const COLUMNS: &[Column<ArchivedOrder>] = &[
    (
        words("Číslo objednávky", "Číslo objednávky", "Order number"),
        Value(|o| guard(&o.number)),
    ),
    (
        words("Datum objednávky", "Dátum objednávky", "Order date"),
        Value(|o| day(o.placed_at)),
    ),
    (
        words(
            "Stav v předchozím obchodě",
            "Stav v predchádzajúcom obchode",
            "Status in the previous shop",
        ),
        Value(|o| optional(o.status_label.as_deref())),
    ),
    (
        words("Jméno", "Meno", "Name"),
        Value(|o| optional(o.name.as_deref())),
    ),
    (
        words("E-mail", "E-mail", "Email"),
        Value(|o| guard(&o.email)),
    ),
    (
        words("Telefon", "Telefón", "Phone"),
        Value(|o| optional(o.phone.as_deref())),
    ),
    (
        words("Firma", "Firma", "Company"),
        Value(|o| address(o, "company")),
    ),
    (
        words("Ulice", "Ulica", "Street"),
        Value(|o| address(o, "street")),
    ),
    (
        words("Město", "Mesto", "City"),
        Value(|o| address(o, "city")),
    ),
    (
        words("PSČ", "PSČ", "Postal code"),
        Value(|o| address(o, "postal_code")),
    ),
    (
        words("Země", "Krajina", "Country"),
        Value(|o| address(o, "country")),
    ),
    (
        words("Zboží", "Tovar", "Goods"),
        Value(|o| guard(&goods(o))),
    ),
    (
        words("Celkem", "Spolu", "Total"),
        Value(|o| FORMAT.amount(o.total_minor)),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|o| o.currency.clone()),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &ArchivedOrderExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|o| o.id);
        for order in &batch {
            sheet.push(order)?;
        }
        if batch.len() < BATCH {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "archived_order.exported",
        "archived_order",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}
