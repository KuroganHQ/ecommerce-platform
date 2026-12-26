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
use crate::orders::export::order_status;
use crate::orders::status::OrderStatus;
use crate::portability::product_file::guard;
use crate::storefront::listing::fold;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ArchivedOrderExport {
    /// The language of the headers, the known statuses and the file name.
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

const DONE: Words = words("Vyřízeno", "Vybavené", "Completed");
const DONE_WORDS: &[&str] = &[
    "vyrizen",
    "vybaven",
    "dokoncen",
    "complete",
    "done",
    "finished",
    "fulfilled",
];
const STATUS_WORDS: &[(OrderStatus, &[&str])] = &[
    (OrderStatus::Delivered, &["doruc", "deliver"]),
    (
        OrderStatus::Shipped,
        &["odesl", "odosl", "expedov", "shipped", "sent"],
    ),
    (OrderStatus::Cancelled, &["storn", "zrus", "cancel"]),
    (OrderStatus::Returned, &["vrac", "vrat", "return"]),
    (
        OrderStatus::Processing,
        &["zpracov", "spracov", "spracuv", "processing"],
    ),
    (
        OrderStatus::Pending,
        &["nova", "nove", "new", "pending", "ceka"],
    ),
];

fn known_status(label: &str) -> Option<Words> {
    let word = fold(label.trim());
    let any = |starts: &[&str]| starts.iter().any(|start| word.starts_with(start));
    if any(DONE_WORDS) {
        return Some(DONE);
    }
    let known = STATUS_WORDS.iter().find(|(_, starts)| any(starts));
    known.map(|(status, _)| order_status(*status))
}

struct Line {
    order: ArchivedOrder,
    status: String,
}

impl Line {
    fn new(order: ArchivedOrder, locale: Locale) -> Self {
        let label = order.status_label.as_deref();
        let status = match label.and_then(known_status) {
            Some(known) => known.text(locale).to_owned(),
            None => optional(label),
        };
        Self { order, status }
    }
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Číslo objednávky", "Číslo objednávky", "Order number"),
        Value(|l| guard(&l.order.number)),
    ),
    (
        words("Datum objednávky", "Dátum objednávky", "Order date"),
        Value(|l| day(l.order.placed_at)),
    ),
    (words("Stav", "Stav", "Status"), Value(|l| l.status.clone())),
    (
        words(
            "Stav v předchozím obchodě",
            "Stav v predchádzajúcom obchode",
            "Status in the previous shop",
        ),
        Value(|l| optional(l.order.status_label.as_deref())),
    ),
    (
        words("Jméno", "Meno", "Name"),
        Value(|l| optional(l.order.name.as_deref())),
    ),
    (
        words("E-mail", "E-mail", "Email"),
        Value(|l| guard(&l.order.email)),
    ),
    (
        words("Telefon", "Telefón", "Phone"),
        Value(|l| optional(l.order.phone.as_deref())),
    ),
    (
        words("Firma", "Firma", "Company"),
        Value(|l| address(&l.order, "company")),
    ),
    (
        words("Ulice", "Ulica", "Street"),
        Value(|l| address(&l.order, "street")),
    ),
    (
        words("Město", "Mesto", "City"),
        Value(|l| address(&l.order, "city")),
    ),
    (
        words("PSČ", "PSČ", "Postal code"),
        Value(|l| address(&l.order, "postal_code")),
    ),
    (
        words("Země", "Krajina", "Country"),
        Value(|l| address(&l.order, "country")),
    ),
    (
        words("Zboží", "Tovar", "Goods"),
        Value(|l| guard(&goods(&l.order))),
    ),
    (
        words("Celkem", "Spolu", "Total"),
        Value(|l| FORMAT.amount(l.order.total_minor)),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|l| l.order.currency.clone()),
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
        let last = batch.len() < BATCH;
        for order in batch {
            sheet.push(&Line::new(order, request.locale))?;
        }
        if last {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_export::tests::admin_says;

    #[test]
    fn the_file_knows_the_statuses_the_admin_knows() {
        let admin = include_str!("../../../../../apps/admin/src/lib/orders.ts");
        let listed = |starts: &[&str]| format!("{starts:?}");
        assert!(admin.contains(&format!("doneWords = {};", listed(DONE_WORDS))));
        for (status, starts) in STATUS_WORDS {
            let row = format!("[\"{}\", {}],", status.as_str(), listed(starts));
            assert!(admin.contains(&row), "{row}");
        }
        admin_says(&[("data", "statusDone".to_owned(), DONE)]);
        let said = |label| known_status(label).map(|words| words.text(Locale::Cs));
        assert_eq!(said("Vyřízeno"), Some("Vyřízeno"));
        assert_eq!(said(" vybavená "), Some("Vyřízeno"));
        assert_eq!(said("STORNOVÁNO"), Some("Zrušená"));
        assert_eq!(said("Odoslané"), Some("Odeslaná"));
        assert_eq!(said("Vlastní stav 7"), None);
    }
}
