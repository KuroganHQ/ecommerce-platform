use std::collections::HashSet;

use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{CustomerFilter, CustomerSummary, count, spenders, summaries};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, day, language, optional, words, yes_no,
};
use crate::money::{Locale, MoneyView};
use crate::portability::product_file::guard;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CustomerExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: CustomerFilter,
}

struct Line {
    customer: CustomerSummary,
    language: String,
    newsletter: bool,
}

const FILE: Words = words("zakaznici", "zakaznici", "customers");

fn money(amount: &MoneyView) -> String {
    format!("{} {}", FORMAT.amount(amount.amount_minor), amount.currency)
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Jméno", "Meno", "Name"),
        Value(|l| optional(l.customer.name.as_deref())),
    ),
    (
        words("E-mail", "E-mail", "Email"),
        Value(|l| guard(&l.customer.email)),
    ),
    (
        words("Telefon", "Telefón", "Phone"),
        Value(|l| optional(l.customer.phone.as_deref())),
    ),
    (
        words("Jazyk", "Jazyk", "Language"),
        Value(|l| l.language.clone()),
    ),
    (
        words("Zákazníkem od", "Zákazníkom od", "Customer since"),
        Value(|l| day(l.customer.created_at)),
    ),
    (
        words("Počet objednávek", "Počet objednávok", "Number of orders"),
        Value(|l| l.customer.orders.to_string()),
    ),
    (
        words("Poslední objednávka", "Posledná objednávka", "Last order"),
        Value(|l| l.customer.last_order_at.map(day).unwrap_or_default()),
    ),
    (
        words("Celková útrata", "Celková útrata", "Total spent"),
        Value(|l| {
            let most = l.customer.spent.first();
            most.map(|m| FORMAT.amount(m.amount_minor))
                .unwrap_or_default()
        }),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|l| {
            let most = l.customer.spent.first();
            most.map(|m| m.currency.to_string()).unwrap_or_default()
        }),
    ),
    (
        words(
            "Útrata v dalších měnách",
            "Útrata v ďalších menách",
            "Spent in other currencies",
        ),
        Value(|l| {
            let rest = l.customer.spent.iter().skip(1);
            rest.map(money).collect::<Vec<_>>().join(", ")
        }),
    ),
    (
        words("Newsletter", "Newsletter", "Newsletter"),
        Word(|l| Ok(yes_no(l.newsletter))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &CustomerExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    let only = spenders(&mut tx, filter).await?;
    let only = only.as_deref();
    check_size(count(&mut tx, filter, only).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = summaries(&mut tx, filter, only, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|customer| customer.id);
        let last = batch.len() < BATCH;
        let emails: Vec<String> = batch.iter().map(|c| c.email.clone()).collect();
        let subscribed: HashSet<String> = sqlx::query_scalar!(
            "SELECT email FROM subscribers WHERE status = 'subscribed' AND email = ANY($1)",
            &emails
        )
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        for customer in batch {
            sheet.push(&Line {
                language: language(&customer.locale, request.locale),
                newsletter: subscribed.contains(&customer.email),
                customer,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "customer.exported",
        "customer",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}
