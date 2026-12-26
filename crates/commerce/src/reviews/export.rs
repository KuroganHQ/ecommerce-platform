use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Review, ReviewFilter, Status, count, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, Sheet, Words, check_size, dated, day, optional, words, yes_no,
};
use crate::money::Locale;
use crate::portability::product_file::guard;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ReviewExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: ReviewFilter,
}

const FILE: Words = words("recenze", "recenzie", "reviews");

fn status(value: Status) -> Words {
    match value {
        Status::Pending => words("Čeká", "Čaká", "Waiting"),
        Status::Published => words("Zveřejněná", "Zverejnená", "Published"),
        Status::Rejected => words("Zamítnutá", "Zamietnutá", "Rejected"),
        Status::Hidden => words("Skrytá", "Skrytá", "Hidden"),
    }
}

const COLUMNS: &[Column<Review>] = &[
    (
        words("Datum", "Dátum", "Date"),
        Value(|r| day(r.created_at)),
    ),
    (
        words("Produkt", "Produkt", "Product"),
        Value(|r| guard(&r.product_name)),
    ),
    (
        words("Zákazník", "Zákazník", "Customer"),
        Value(|r| guard(&r.customer_name)),
    ),
    (
        words("Počet hvězdiček", "Počet hviezdičiek", "Stars"),
        Value(|r| r.rating.to_string()),
    ),
    (
        words("Nadpis", "Nadpis", "Title"),
        Value(|r| guard(&r.title)),
    ),
    (words("Text", "Text", "Text"), Value(|r| guard(&r.body))),
    (
        words("Stav", "Stav", "Status"),
        Word(|r| Ok(status(r.status))),
    ),
    (
        words("Ověřený nákup", "Overený nákup", "Verified purchase"),
        Word(|r| Ok(yes_no(r.verified))),
    ),
    (
        words("Odpověď obchodu", "Odpoveď obchodu", "The shop's reply"),
        Value(|r| optional(r.reply.as_deref())),
    ),
    (
        words("Datum odpovědi", "Dátum odpovede", "Date of the reply"),
        Value(|r| r.replied_at.map(day).unwrap_or_default()),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &ReviewExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|row| row.id);
        for row in &batch {
            sheet.push(row)?;
        }
        if batch.len() < BATCH {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "review.exported",
        "review",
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
    fn the_file_says_what_the_admin_shows() {
        let all = [
            Status::Pending,
            Status::Published,
            Status::Rejected,
            Status::Hidden,
        ];
        admin_says(&all.map(|s| ("reviews", format!("status_{}", s.as_str()), status(s))));
    }
}
