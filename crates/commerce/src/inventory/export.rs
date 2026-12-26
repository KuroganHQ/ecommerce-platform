use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Level, LevelFilter, LevelRow, count, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{BATCH, Column, Sheet, Words, check_size, dated, name_in, words, yes_no};
use crate::money::Locale;
use crate::portability::product_file::guard;
use crate::storefront::cards::LOW_STOCK;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct LevelExport {
    /// The language of the headers, the names, the stock levels and the file name.
    pub locale: Locale,
    pub levels: ExportedLevels,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportedLevels {
    /// Every variant the list shows with the same filter.
    Filter(LevelFilter),
    /// These variants only.
    Ids(Vec<Uuid>),
}

struct Line {
    product: String,
    variant: String,
    sku: String,
    level: Level,
}

const FILE: Words = words("sklad", "sklad", "stock");
pub(crate) const SOLD_OUT: Words = words("Vyprodáno", "Vypredané", "Out of stock");
pub(crate) const LOW: Words = words("Dochází", "Dochádza", "Running low");
pub(crate) const ENOUGH: Words = words("Dost kusů", "Dosť kusov", "Enough");
pub(crate) const UNTRACKED: Words = words("Nesleduje se", "Nesleduje sa", "Not tracked");

fn state(level: &Level) -> Words {
    if !level.track {
        UNTRACKED
    } else if level.available <= 0 {
        SOLD_OUT
    } else if level.available <= LOW_STOCK {
        LOW
    } else {
        ENOUGH
    }
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Produkt", "Produkt", "Product"),
        Value(|l| guard(&l.product)),
    ),
    (
        words("Varianta", "Variant", "Variant"),
        Value(|l| guard(&l.variant)),
    ),
    (
        words("Kód (SKU)", "Kód (SKU)", "Code (SKU)"),
        Value(|l| guard(&l.sku)),
    ),
    (
        words("Skladem", "Na sklade", "In stock"),
        Value(|l| l.level.on_hand.to_string()),
    ),
    (
        words("Rezervováno", "Rezervované", "Reserved"),
        Value(|l| l.level.reserved.to_string()),
    ),
    (
        words("K dispozici", "K dispozícii", "Available"),
        Value(|l| {
            let available = l.level.track.then(|| l.level.available.to_string());
            available.unwrap_or_default()
        }),
    ),
    (
        words("Zásoba", "Zásoba", "Stock level"),
        Word(|l| Ok(state(&l.level))),
    ),
    (
        words(
            "Prodává se i po vyprodání",
            "Predáva sa aj po vypredaní",
            "Sold even when out of stock",
        ),
        Word(|l| Ok(yes_no(l.level.allow_backorder))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &LevelExport,
) -> Result<Vec<u8>, Error> {
    let any = LevelFilter::default();
    let (filter, only) = match &request.levels {
        ExportedLevels::Filter(filter) => (filter, None),
        ExportedLevels::Ids(ids) => (&any, Some(ids.as_slice())),
    };
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter, only).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, only, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|row| row.level.variant_id);
        let last = batch.len() < BATCH;
        for LevelRow {
            sku,
            name,
            variant,
            level,
            ..
        } in batch
        {
            let options: Vec<_> = variant.iter().map(|v| name_in(v, request.locale)).collect();
            sheet.push(&Line {
                product: name_in(&name, request.locale),
                variant: options.join(" / "),
                sku,
                level,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "inventory.exported",
        "variant",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}
