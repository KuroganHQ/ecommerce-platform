use std::collections::HashMap;

use platform::Error;
use platform::db::{TenantTx, tenant_snapshot};
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ProductFilter, ProductStatus, ProductSummary, count_of, internal, rows};
use crate::audit;
use crate::inventory::export::{ENOUGH, LOW, SOLD_OUT, UNTRACKED};
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, name_in, words, yes_no,
};
use crate::money::Locale;
use crate::portability::product_file::guard;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ProductExport {
    /// The language of the headers, the names, the states and the file name.
    pub locale: Locale,
    pub products: ExportedProducts,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportedProducts {
    /// Every product the list shows with the same filter.
    Filter(Box<ProductFilter>),
    /// These products only.
    Ids(Vec<Uuid>),
}

struct Line {
    name: String,
    categories: String,
    product: ProductSummary,
}

const FILE: Words = words("produkty", "produkty", "products");
const SOME_SOLD_OUT: Words = words(
    "Některé varianty vyprodané",
    "Niektoré varianty vypredané",
    "Some variants out of stock",
);

fn status(value: ProductStatus) -> Words {
    match value {
        ProductStatus::Draft => words("Koncept", "Koncept", "Draft"),
        ProductStatus::Active => words("Aktivní", "Aktívny", "Active"),
        ProductStatus::Archived => words("Archivovaný", "Archivovaný", "Archived"),
    }
}

fn level(product: &ProductSummary) -> Words {
    match product.stock {
        None => UNTRACKED,
        Some(..=0) => SOLD_OUT,
        Some(_) if product.sold_out_variants > 0 => SOME_SOLD_OUT,
        Some(_) if product.low_variants > 0 => LOW,
        Some(_) => ENOUGH,
    }
}

fn amount(minor: Option<i64>) -> String {
    minor.map(|m| FORMAT.amount(m)).unwrap_or_default()
}

const COLUMNS: &[Column<Line>] = &[
    (words("Název", "Názov", "Name"), Value(|l| guard(&l.name))),
    (
        words("Kód (SKU)", "Kód (SKU)", "Code (SKU)"),
        Value(|l| guard(l.product.default_sku.as_deref().unwrap_or_default())),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|l| Ok(status(l.product.status))),
    ),
    (
        words("Značka", "Značka", "Brand"),
        Value(|l| guard(l.product.brand.as_deref().unwrap_or_default())),
    ),
    (
        words("Kategorie", "Kategórie", "Categories"),
        Value(|l| guard(&l.categories)),
    ),
    (
        words("Varianty", "Varianty", "Variants"),
        Value(|l| l.product.variant_count.to_string()),
    ),
    (
        words("K dispozici", "K dispozícii", "Available"),
        Value(|l| l.product.stock.map(|n| n.to_string()).unwrap_or_default()),
    ),
    (
        words("Zásoba", "Zásoba", "Stock level"),
        Word(|l| Ok(level(&l.product))),
    ),
    (
        words("Nejnižší cena", "Najnižšia cena", "Lowest price"),
        Value(|l| amount(l.product.price_from)),
    ),
    (
        words("Běžná cena", "Bežná cena", "Regular price"),
        Value(|l| amount(l.product.regular_from)),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|l| l.product.currency.clone().unwrap_or_default()),
    ),
    (
        words("Obrázek", "Obrázok", "Picture"),
        Word(|l| Ok(yes_no(l.product.image.is_some()))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

async fn categories(
    tx: &mut TenantTx,
    products: &[Uuid],
    locale: Locale,
) -> Result<HashMap<Uuid, Vec<String>>, Error> {
    let mut found: HashMap<Uuid, Vec<String>> = HashMap::new();
    for r in sqlx::query!(
        r#"SELECT c.product_id,
                  (SELECT jsonb_object_agg(t.locale, t.name) FROM category_translations t
                   WHERE t.category_id = c.category_id) AS name
           FROM product_categories c WHERE c.product_id = ANY($1)
           ORDER BY c.product_id, c.category_id"#,
        products
    )
    .fetch_all(&mut **tx)
    .await?
    {
        let name = match r.name {
            Some(name) => name_in(&serde_json::from_value(name).map_err(internal)?, locale),
            None => continue,
        };
        found.entry(r.product_id).or_default().push(name);
    }
    Ok(found)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &ProductExport,
) -> Result<Vec<u8>, Error> {
    let any = ProductFilter::default();
    let (filter, only) = match &request.products {
        ExportedProducts::Filter(filter) => (&**filter, None),
        ExportedProducts::Ids(ids) => (&any, Some(ids.as_slice())),
    };
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count_of(&mut tx, filter, only).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, only, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|p| p.id);
        let last = batch.len() < BATCH;
        let ids: Vec<Uuid> = batch.iter().map(|p| p.id).collect();
        let categories = categories(&mut tx, &ids, request.locale).await?;
        for product in batch {
            sheet.push(&Line {
                name: name_in(&product.name, request.locale),
                categories: categories
                    .get(&product.id)
                    .map(|names| names.join(" | "))
                    .unwrap_or_default(),
                product,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "product.exported",
        "product",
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

    #[test]
    fn the_file_says_what_the_admin_shows() {
        let admin = [
            (
                Locale::Cs,
                include_str!("../../../../../apps/admin/src/i18n/cs.ts"),
            ),
            (
                Locale::Sk,
                include_str!("../../../../../apps/admin/src/i18n/sk.ts"),
            ),
            (
                Locale::En,
                include_str!("../../../../../apps/admin/src/i18n/en.ts"),
            ),
        ];
        for (locale, texts) in admin {
            let levels = format!(
                "levels: {{ out: \"{}\", low: \"{}\", enough: \"{}\" }},",
                SOLD_OUT.text(locale),
                LOW.text(locale),
                ENOUGH.text(locale)
            );
            let untracked = format!("untracked: \"{}\",", UNTRACKED.text(locale));
            let states = [
                ProductStatus::Draft,
                ProductStatus::Active,
                ProductStatus::Archived,
            ]
            .map(|s| format!("    {}: \"{}\",\n", s.as_str(), status(s).text(locale)))
            .concat();
            for line in [levels, untracked, format!("\n  status: {{\n{states}  }},")] {
                assert!(texts.contains(&line), "{locale:?} {line}");
            }
        }
    }
}
