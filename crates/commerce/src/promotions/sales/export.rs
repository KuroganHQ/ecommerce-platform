use std::collections::BTreeMap;

use chrono::Utc;
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Sale, SaleDiscount, SaleFilter, count, product_names, rows};
use crate::audit;
use crate::catalog::I18n;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, moment, name_in, words,
};
use crate::money::Locale;
use crate::portability::product_file::guard;
use crate::promotions::{DiscountKind, DiscountState, percent};

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SaleExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: SaleFilter,
}

struct Line {
    sale: Sale,
    targets: String,
}

const FILE: Words = words("akcni-ceny", "akciove-ceny", "sales");
const EVERYTHING: Words = words("Všechny produkty", "Všetky produkty", "All products");
const GONE: Words = words(
    "Smazané produkty nebo kategorie",
    "Zmazané produkty alebo kategórie",
    "Deleted products or categories",
);

fn kind(sale: &Sale) -> DiscountKind {
    match sale.discount {
        SaleDiscount::Percent { .. } => DiscountKind::Percent,
        SaleDiscount::Fixed { .. } => DiscountKind::Fixed,
    }
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Název", "Názov", "Name"),
        Value(|l| guard(&l.sale.name)),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|l| {
            let (starts, ends) = (Some(l.sale.starts_at), l.sale.ends_at);
            Ok(DiscountState::of(starts, ends, false, Utc::now()).words())
        }),
    ),
    (
        words("Platí pro", "Platí pre", "Applies to"),
        Value(|l| guard(&l.targets)),
    ),
    (
        words("Druh slevy", "Druh zľavy", "Kind of discount"),
        Word(|l| Ok(kind(&l.sale).words())),
    ),
    (
        words("Sleva v %", "Zľava v %", "Discount in %"),
        Value(|l| match l.sale.discount {
            SaleDiscount::Percent { basis_points } => percent(basis_points),
            SaleDiscount::Fixed { .. } => String::new(),
        }),
    ),
    (
        words("Sleva částkou", "Zľava sumou", "Discount amount"),
        Value(|l| match l.sale.discount {
            SaleDiscount::Fixed { amount_minor, .. } => FORMAT.amount(amount_minor),
            SaleDiscount::Percent { .. } => String::new(),
        }),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|l| match l.sale.discount {
            SaleDiscount::Fixed { currency, .. } => currency.to_string(),
            SaleDiscount::Percent { .. } => String::new(),
        }),
    ),
    (
        words("Platí od", "Platí od", "Starts"),
        Value(|l| moment(Some(l.sale.starts_at))),
    ),
    (
        words("Platí do", "Platí do", "Ends"),
        Value(|l| moment(l.sale.ends_at)),
    ),
];

fn targets(sale: &Sale, names: &BTreeMap<Uuid, I18n>, locale: Locale) -> String {
    if sale.targets.all {
        return EVERYTHING.text(locale).to_owned();
    }
    let ids = sale
        .targets
        .category_ids
        .iter()
        .chain(&sale.targets.product_ids);
    let named: Vec<_> = ids
        .filter_map(|id| Some(name_in(names.get(id)?, locale)))
        .collect();
    if named.is_empty() {
        return GONE.text(locale).to_owned();
    }
    named.join(", ")
}

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &SaleExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|sale| sale.id);
        let last = batch.len() < BATCH;
        let products = batch
            .iter()
            .flat_map(|s| s.targets.product_ids.iter().copied());
        let mut names = product_names(&mut tx, &products.collect::<Vec<_>>()).await?;
        let categories: Vec<Uuid> = batch
            .iter()
            .flat_map(|s| s.targets.category_ids.iter().copied())
            .collect();
        let categories = sqlx::query!(
            r#"SELECT category_id, jsonb_object_agg(locale, name) AS "name!: sqlx::types::Json<I18n>"
               FROM category_translations WHERE category_id = ANY($1) GROUP BY category_id"#,
            &categories
        )
        .fetch_all(&mut *tx)
        .await?;
        names.extend(categories.into_iter().map(|c| (c.category_id, c.name.0)));
        for sale in batch {
            sheet.push(&Line {
                targets: targets(&sale, &names, request.locale),
                sale,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "sale.exported",
        "sale",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}
