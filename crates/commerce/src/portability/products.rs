//! Products as CSV: export, and the import that brings the same file (or a spreadsheet with
//! the same column names) back.
//!
//! One model serves all three steps. [`load`] reads products as the file shows them; the export
//! writes that, and [`diff`] compares a file with it. The dry run reports the difference, the
//! apply step computes it again on the locked product and writes only that, through the same
//! services as the admin (audit, price history, events). So importing a file twice changes
//! nothing the second time, and a retried job goes on where it stopped.
//!
//! Stock: orders come in between export and import, so a file with the stock at the export
//! moves the stock by the difference. The export's stamp is part of that column's name and of
//! the movements' reference: what earlier imports of the same export already moved is taken off.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::Utc;
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::imports::{self, DataImport, DataImportProgress, DataImportReport, RowChange};
use super::product_file::{self as file, Col, CsvFormat, File, Line};
use super::table;
use crate::audit;
use crate::catalog::categories::{self, CategoryNode, CategoryTranslation, NewCategory};
use crate::catalog::products::{
    self, OptionValue, Product, ProductInput, ProductOption, ProductStatus, ProductTranslation,
    VariantInput,
};
use crate::catalog::{I18n, ean_valid, sanitize_html};
use crate::feeds::import::{free_slug, sku_ok};
use crate::feeds::slugify;
use crate::inventory::{self, Adjustment, MAX_QUANTITY};
use crate::markets::invalid;
use crate::pricing::{self, PriceItem, PriceUpsert, cart::MAX_AMOUNT};

/// Products read at a time.
const CHUNK: usize = 500;
/// Rows of the preview, and characters of a value in it.
const PREVIEW_ROWS: usize = 50;
const PREVIEW_CHARS: usize = 200;

// ---------------------------------------------------------------------------------------
// The shop as the file shows it

struct Shop {
    /// The language of the texts: the default market's.
    locale: String,
    /// Markets with a price list: code and list.
    markets: Vec<(String, Uuid)>,
    /// Category id -> its path, root first.
    categories: HashMap<Uuid, String>,
}

struct Item {
    status: ProductStatus,
    brand: String,
    title: String,
    description: String,
    categories: Vec<String>,
    options: Vec<String>,
    variants: Vec<Variant>,
}

struct Variant {
    id: Uuid,
    sku: String,
    gtin: String,
    weight_g: Option<i32>,
    values: Vec<String>,
    /// Price list -> price and crossed-out price.
    prices: HashMap<Uuid, (i64, Option<i64>)>,
    on_hand: i32,
    reserved: i32,
    track: bool,
    allow_backorder: bool,
    /// Units moved by earlier imports of the file's export.
    moved: i32,
}

/// An option's code, and the label of every value code.
type OptionLabels = (String, HashMap<String, String>);

fn label(names: &I18n, locale: &str) -> String {
    names
        .get(locale)
        .or_else(|| names.values().next())
        .cloned()
        .unwrap_or_default()
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}

async fn shop(tx: &mut TenantTx) -> Result<Shop, Error> {
    let locale = sqlx::query_scalar!("SELECT default_locale FROM markets WHERE is_default")
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| invalid("no_market", "the shop has no default market"))?;
    let markets = sqlx::query!(
        r#"SELECT code, price_list_id AS "list!" FROM markets WHERE price_list_id IS NOT NULL
           ORDER BY is_default DESC, code"#
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.code, r.list))
    .collect();
    let mut paths = HashMap::new();
    fn walk(nodes: Vec<CategoryNode>, parent: &str, locale: &str, out: &mut HashMap<Uuid, String>) {
        for n in nodes {
            let t = &n.category.translations;
            let name = t
                .iter()
                .find(|t| t.locale == locale)
                .or(t.first())
                .map_or("", |t| t.name.as_str());
            let path = if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent} > {name}")
            };
            walk(n.children, &path, locale, out);
            out.insert(n.category.id, path);
        }
    }
    walk(categories::tree(tx).await?, "", &locale, &mut paths);
    Ok(Shop {
        locale,
        markets,
        categories: paths,
    })
}

/// The products `ids`, in a fixed number of queries.
async fn load(
    tx: &mut TenantTx,
    shop: &Shop,
    ids: &[Uuid],
    stamp: Option<&str>,
) -> Result<HashMap<Uuid, Item>, Error> {
    let mut items: HashMap<Uuid, Item> = sqlx::query!(
        r#"SELECT p.id, p.status, p.brand, t.name AS "name?",
                  t.description_html AS "description?"
           FROM products p
           LEFT JOIN product_translations t ON t.product_id = p.id AND t.locale = $2
           WHERE p.id = ANY($1)"#,
        ids,
        shop.locale
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        (
            r.id,
            Item {
                status: ProductStatus::parse(&r.status),
                brand: r.brand.unwrap_or_default(),
                title: r.name.unwrap_or_default(),
                description: r.description.unwrap_or_default(),
                categories: Vec::new(),
                options: Vec::new(),
                variants: Vec::new(),
            },
        )
    })
    .collect();
    for r in sqlx::query!(
        "SELECT product_id, category_id FROM product_categories WHERE product_id = ANY($1)
         ORDER BY category_id",
        ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        if let (Some(i), Some(path)) = (
            items.get_mut(&r.product_id),
            shop.categories.get(&r.category_id),
        ) {
            i.categories.push(path.clone());
        }
    }
    // Product -> its options in order.
    let mut options: HashMap<Uuid, Vec<OptionLabels>> = HashMap::new();
    for r in sqlx::query!(
        r#"SELECT product_id, code, name_i18n, "values" AS vals FROM product_options
           WHERE product_id = ANY($1) ORDER BY position"#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        let names: I18n = serde_json::from_value(r.name_i18n).map_err(internal)?;
        let values: Vec<OptionValue> = serde_json::from_value(r.vals).map_err(internal)?;
        if let Some(i) = items.get_mut(&r.product_id) {
            i.options.push(label(&names, &shop.locale));
            options.entry(r.product_id).or_default().push((
                r.code,
                values
                    .into_iter()
                    .map(|v| (v.code, label(&v.name_i18n, &shop.locale)))
                    .collect(),
            ));
        }
    }
    let variants = sqlx::query!(
        r#"SELECT v.id, v.product_id, v.sku, v.ean, v.option_values, v.weight_g,
                  coalesce(l.on_hand, 0) AS "on_hand!", coalesce(l.reserved, 0) AS "reserved!",
                  coalesce(l.track, true) AS "track!",
                  coalesce(l.allow_backorder, false) AS "allow_backorder!"
           FROM variants v LEFT JOIN inventory_levels l ON l.variant_id = v.id
           WHERE v.product_id = ANY($1) ORDER BY v.position"#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?;
    let variant_ids: Vec<Uuid> = variants.iter().map(|v| v.id).collect();
    let mut prices: HashMap<Uuid, HashMap<Uuid, (i64, Option<i64>)>> = HashMap::new();
    for r in sqlx::query!(
        "SELECT variant_id, price_list_id, amount_minor, compare_at_minor FROM variant_prices
         WHERE variant_id = ANY($1)",
        &variant_ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        prices
            .entry(r.variant_id)
            .or_default()
            .insert(r.price_list_id, (r.amount_minor, r.compare_at_minor));
    }
    let moved: HashMap<Uuid, i32> = match stamp {
        None => HashMap::new(),
        Some(stamp) => sqlx::query!(
            r#"SELECT variant_id, sum(quantity)::int AS "moved!" FROM stock_movements
               WHERE variant_id = ANY($1) AND kind = 'adjust' AND ref_type = 'manual'
                 AND starts_with(ref_id, $2)
               GROUP BY variant_id"#,
            &variant_ids,
            export_ref(stamp)
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.variant_id, r.moved))
        .collect(),
    };
    for r in variants {
        let codes: HashMap<String, String> =
            serde_json::from_value(r.option_values).map_err(internal)?;
        let values = options
            .get(&r.product_id)
            .into_iter()
            .flatten()
            .map(|(option, labels)| {
                codes
                    .get(option)
                    .and_then(|c| labels.get(c))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        if let Some(i) = items.get_mut(&r.product_id) {
            i.variants.push(Variant {
                id: r.id,
                sku: r.sku,
                gtin: r.ean.unwrap_or_default(),
                weight_g: r.weight_g,
                values,
                prices: prices.remove(&r.id).unwrap_or_default(),
                on_hand: r.on_hand,
                reserved: r.reserved,
                track: r.track,
                allow_backorder: r.allow_backorder,
                moved: moved.get(&r.id).copied().unwrap_or(0),
            });
        }
    }
    Ok(items)
}

/// The start of the reference of every stock movement that came from this export.
fn export_ref(stamp: &str) -> String {
    format!("csv:{stamp}:")
}

// ---------------------------------------------------------------------------------------
// Export

/// Every variant of the shop as a CSV file; audited.
pub async fn export(tx: &mut TenantTx, actor: &str, format: CsvFormat) -> Result<Vec<u8>, Error> {
    let shop = shop(tx).await?;
    let options = sqlx::query_scalar!(
        r#"SELECT coalesce(max(n), 0)::int AS "n!"
           FROM (SELECT count(*) AS n FROM product_options GROUP BY product_id) o"#
    )
    .fetch_one(&mut **tx)
    .await?;
    let options = usize::try_from(options).unwrap_or(0).max(1);
    let mut cols = vec![
        Col::ProductId,
        Col::VariantId,
        Col::Title,
        Col::Status,
        Col::Brand,
        Col::Description,
        Col::Categories,
    ];
    cols.extend((0..options).flat_map(|n| [Col::OptionName(n), Col::OptionValue(n)]));
    cols.extend([Col::Sku, Col::Gtin, Col::Weight]);
    cols.extend((0..shop.markets.len()).map(Col::Price));
    cols.extend([Col::Stock, Col::StockExported]);

    let stamp = Utc::now().format("%Y%m%dt%H%M%S%3fz").to_string();
    let mut out = csv::WriterBuilder::new()
        .delimiter(format.delimiter())
        .terminator(csv::Terminator::CRLF)
        .from_writer("\u{feff}".as_bytes().to_vec());
    out.write_record(cols.iter().map(|c| match c {
        Col::Price(n) => file::price_header(&shop.markets[*n].0),
        Col::StockExported => file::stock_exported_header(&stamp),
        c => c.header(),
    }))
    .map_err(internal)?;
    let ids = sqlx::query_scalar!("SELECT id FROM products ORDER BY id")
        .fetch_all(&mut **tx)
        .await?;
    let mut rows = 0;
    for chunk in ids.chunks(CHUNK) {
        let items = load(tx, &shop, chunk, None).await?;
        for (id, item) in chunk.iter().filter_map(|id| Some((id, items.get(id)?))) {
            for (n, v) in item.variants.iter().enumerate() {
                out.write_record(cols.iter().map(|col| {
                    let text = match col {
                        Col::Price(i) => v
                            .prices
                            .get(&shop.markets[*i].1)
                            .map(|p| format.amount(p.0))
                            .unwrap_or_default(),
                        col => cell_text(item, *id, v, n == 0, *col),
                    };
                    file::cell(*col, &text)
                }))
                .map_err(internal)?;
                rows += 1;
            }
        }
    }
    audit::record(
        tx,
        actor,
        "data_export.downloaded",
        "product",
        None,
        &json!({ "kind": "products", "rows": rows }),
    )
    .await?;
    out.into_inner().map_err(internal)
}

fn cell_text(item: &Item, id: Uuid, v: &Variant, first: bool, col: Col) -> String {
    let once = |s: &str| if first { s.to_owned() } else { String::new() };
    match col {
        Col::ProductId => id.to_string(),
        Col::VariantId => v.id.to_string(),
        Col::Title => item.title.clone(),
        Col::Status => once(item.status.as_str()),
        Col::Brand => once(&item.brand),
        Col::Description if item.description.encode_utf16().count() > file::EXCEL_CELL => {
            String::new()
        }
        Col::Description => once(&item.description),
        Col::Categories => once(&item.categories.join(" | ")),
        Col::OptionName(n) => item.options.get(n).cloned().unwrap_or_default(),
        Col::OptionValue(n) => v.values.get(n).cloned().unwrap_or_default(),
        Col::Sku => v.sku.clone(),
        Col::Gtin => v.gtin.clone(),
        Col::Weight => v.weight_g.map(|w| w.to_string()).unwrap_or_default(),
        Col::Stock | Col::StockExported if v.track => v.on_hand.to_string(),
        Col::Price(_) | Col::Stock | Col::StockExported => String::new(),
    }
}

// ---------------------------------------------------------------------------------------
// Which product and variant a row is about

/// The rows of one product.
struct Group {
    /// `None`: a new product.
    product: Option<Uuid>,
    rows: Vec<GroupRow>,
}

struct GroupRow {
    /// Index into [`File::lines`].
    index: usize,
    /// `None`: a new variant.
    variant: Option<Uuid>,
}

fn bad(
    report: &mut DataImportReport,
    line: &Line,
    field: Option<&str>,
    code: &str,
    detail: impl Into<String>,
) {
    report.invalid_rows += 1;
    report.error(line.line, field, code, detail);
}

/// Groups the rows by product. An identifier of another shop is simply not found.
async fn resolve(
    tx: &mut TenantTx,
    file: &File,
    report: &mut DataImportReport,
) -> Result<Vec<Group>, Error> {
    let ids = |col: Col| -> Vec<Uuid> {
        file.lines
            .iter()
            .filter_map(|l| l.get(col)?.parse().ok())
            .collect()
    };
    let skus: Vec<String> = file
        .lines
        .iter()
        .filter_map(|l| l.get(Col::Sku).map(str::to_owned))
        .collect();
    let known = sqlx::query!(
        "SELECT id, product_id, sku FROM variants WHERE id = ANY($1) OR sku = ANY($2)",
        &ids(Col::VariantId),
        &skus
    )
    .fetch_all(&mut **tx)
    .await?;
    let by_id: HashMap<Uuid, Uuid> = known.iter().map(|v| (v.id, v.product_id)).collect();
    let by_sku: HashMap<&str, (Uuid, Uuid)> = known
        .iter()
        .map(|v| (v.sku.as_str(), (v.id, v.product_id)))
        .collect();
    let products: HashSet<Uuid> = sqlx::query_scalar!(
        "SELECT id FROM products WHERE id = ANY($1)",
        &ids(Col::ProductId)
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .collect();

    enum Owner<'a> {
        Known(Uuid),
        Titled(&'a str),
    }
    let (mut seen_skus, mut seen_variants) = (HashSet::new(), HashSet::new());
    let mut rows: Vec<(Owner<'_>, GroupRow)> = Vec::new();
    // Title -> the known product the file has under it: a row without identifiers joins it.
    let mut titles: HashMap<&str, Uuid> = HashMap::new();
    for (index, line) in file.lines.iter().enumerate() {
        if line.too_long {
            let detail = "the row has more cells than the header";
            bad(report, line, None, "malformed_row", detail);
            continue;
        }
        let sku = line.get(Col::Sku);
        if let Some(sku) = sku
            && !seen_skus.insert(sku)
        {
            let detail = format!("the SKU {sku} is on an earlier line");
            bad(report, line, Some("sku"), "duplicate_sku", detail);
            continue;
        }
        let owner = sku.and_then(|s| by_sku.get(s).copied());
        let product = match line.get(Col::ProductId) {
            None => None,
            Some(id) => match id.parse().ok().filter(|id| products.contains(id)) {
                Some(id) => Some(id),
                None => {
                    let detail = "this shop has no such product";
                    bad(report, line, Some("product_id"), "unknown_product", detail);
                    continue;
                }
            },
        };
        let variant = match line.get(Col::VariantId) {
            Some(id) => match id
                .parse::<Uuid>()
                .ok()
                .and_then(|id| Some((id, *by_id.get(&id)?)))
            {
                Some(v) if product.is_none_or(|p| p == v.1) => Some(v),
                _ => {
                    let detail = "this shop has no such variant";
                    bad(report, line, Some("variant_id"), "unknown_variant", detail);
                    continue;
                }
            },
            None => owner,
        };
        let taken = match (variant, owner) {
            (Some(v), Some(o)) => v.0 != o.0 || product.is_some_and(|p| p != o.1),
            _ => false,
        };
        if taken {
            let detail = "another variant has this SKU";
            bad(report, line, Some("sku"), "sku_taken", detail);
            continue;
        }
        let title = line.get(Col::Title);
        let owner = match (variant, product) {
            (Some((id, p)), _) => {
                if !seen_variants.insert(id) {
                    let detail = "this variant is on an earlier line";
                    bad(report, line, Some("sku"), "duplicate_sku", detail);
                    continue;
                }
                if let Some(t) = title {
                    titles.entry(t).or_insert(p);
                }
                Owner::Known(p)
            }
            _ if sku.is_none() => {
                bad(report, line, Some("sku"), "missing", "a row needs a SKU");
                continue;
            }
            (None, Some(p)) => Owner::Known(p),
            (None, None) => match title {
                Some(t) => Owner::Titled(t),
                None => {
                    let detail = "a new product needs a title";
                    bad(report, line, Some("title"), "missing", detail);
                    continue;
                }
            },
        };
        rows.push((
            owner,
            GroupRow {
                index,
                variant: variant.map(|v| v.0),
            },
        ));
    }

    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<Result<Uuid, &str>, usize> = HashMap::new();
    for (owner, row) in rows {
        let key = match owner {
            Owner::Known(p) => Ok(p),
            Owner::Titled(t) => titles.get(t).copied().ok_or(t),
        };
        let at = *index.entry(key).or_insert_with(|| {
            groups.push(Group {
                product: key.ok(),
                rows: Vec::new(),
            });
            groups.len() - 1
        });
        groups[at].rows.push(row);
    }
    Ok(groups)
}

// ---------------------------------------------------------------------------------------
// What a file changes

struct Change {
    col: Col,
    old: String,
    new: String,
}

/// What one row changes. `changes` holds every field for the preview; prices and stock are
/// written from their own lists, the rest goes into the product document.
struct RowDiff {
    line: u64,
    variant: Option<Uuid>,
    /// After the import.
    sku: String,
    title: String,
    changes: Vec<Change>,
    /// Price list and amount.
    prices: Vec<(Uuid, i64)>,
    stock: Option<Adjustment>,
}

impl RowDiff {
    fn document(&self) -> impl Iterator<Item = &Change> {
        self.changes
            .iter()
            .filter(|c| !matches!(c.col, Col::Price(_) | Col::Stock))
    }
}

type Problem = (Col, &'static str, String);

/// The rows of `group` that change something; rows with a mistake go to the report.
fn diff(
    shop: &Shop,
    file: &File,
    group: &Group,
    item: Option<&Item>,
    report: &mut DataImportReport,
) -> Vec<RowDiff> {
    // Fields of the product a row above already gave a new value.
    let mut taken: BTreeMap<Col, String> = BTreeMap::new();
    let mut out = Vec::new();
    for row in &group.rows {
        let line = &file.lines[row.index];
        let variant = item.and_then(|i| i.variants.iter().find(|v| Some(v.id) == row.variant));
        match row_diff(shop, file, line, item, variant, &taken) {
            Ok(d) => {
                for c in d.document().filter(|c| of_product(c.col)) {
                    taken.insert(c.col, c.new.clone());
                }
                if variant.is_none() || !d.changes.is_empty() {
                    out.push(d);
                }
            }
            Err((col, code, detail)) => {
                let field = match col {
                    Col::Price(n) => file::price_header(&file.markets[n]),
                    col => col.header(),
                };
                bad(report, line, Some(&field), code, detail);
            }
        }
    }
    out
}

fn of_product(col: Col) -> bool {
    matches!(
        col,
        Col::Title
            | Col::Status
            | Col::Brand
            | Col::Description
            | Col::Categories
            | Col::OptionName(_)
    )
}

fn row_diff(
    shop: &Shop,
    file: &File,
    line: &Line,
    item: Option<&Item>,
    variant: Option<&Variant>,
    taken: &BTreeMap<Col, String>,
) -> Result<RowDiff, Problem> {
    let mut changes: Vec<Change> = Vec::new();
    // A cell that differs from the shop, unless a row above says the same for the product.
    let mut text = |col: Col,
                    old: &str,
                    parse: &dyn Fn(&str) -> table::CellResult<String>|
     -> Result<(), Problem> {
        let shown = old.replace("\r\n", "\n");
        let Some(cell) = line.get(col).filter(|c| *c != shown.trim()) else {
            return Ok(());
        };
        let new = parse(cell).map_err(|(code, detail)| (col, code, detail))?;
        if new == old || taken.get(&col) == Some(&new) {
            return Ok(());
        }
        if taken.contains_key(&col) {
            let detail = "an earlier line gives this product another value";
            return Err((col, "conflicting_value", detail.into()));
        }
        changes.push(Change {
            col,
            old: old.to_owned(),
            new,
        });
        Ok(())
    };
    let short = |max: usize| move |v: &str| table::text(v, max);

    text(Col::Title, item.map_or("", |i| &i.title), &short(300))?;
    text(
        Col::Status,
        item.map_or(ProductStatus::Draft, |i| i.status).as_str(),
        &|v| {
            let v = v.to_lowercase();
            if ProductStatus::parse(&v).as_str() == v {
                Ok(v)
            } else {
                Err((
                    "invalid_status",
                    format!("{v:?} is not draft, active or archived"),
                ))
            }
        },
    )?;
    text(Col::Brand, item.map_or("", |i| &i.brand), &short(200))?;
    text(
        Col::Description,
        item.map_or("", |i| &i.description),
        &|v| Ok(sanitize_html(v)),
    )?;
    let current = item.map_or(&[][..], |i| &i.categories);
    text(Col::Categories, &current.join(" | "), &|v| {
        let mut all = current.to_vec();
        for path in file::category_paths(v) {
            let valid = path.len() <= categories::MAX_DEPTH as usize
                && path.iter().all(|n| n.chars().count() <= 200);
            if !valid {
                let detail = "a category has at most 10 levels of 200 characters";
                return Err(("invalid_category", detail.into()));
            }
            let path = path.join(" > ");
            if !all.iter().any(|p| p.to_lowercase() == path.to_lowercase()) {
                all.push(path);
            }
        }
        Ok(all.join(" | "))
    })?;
    for n in 0..products::MAX_OPTIONS {
        let name = item.and_then(|i| i.options.get(n)).map_or("", |s| s);
        let value = variant.and_then(|v| v.values.get(n)).map_or("", |s| s);
        text(Col::OptionName(n), name, &short(100))?;
        text(Col::OptionValue(n), value, &short(100))?;
    }
    text(Col::Sku, variant.map_or("", |v| &v.sku), &|v| {
        if sku_ok(v) {
            Ok(v.to_owned())
        } else {
            Err((
                "invalid_sku",
                "a SKU is 1-64 letters, digits or signs without spaces and accents".into(),
            ))
        }
    })?;
    text(Col::Gtin, variant.map_or("", |v| &v.gtin), &|v| {
        let digits: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        if ean_valid(&digits) {
            Ok(digits)
        } else {
            Err(("invalid_gtin", format!("{v:?} is not a valid GTIN (EAN)")))
        }
    })?;
    let weight = variant.and_then(|v| v.weight_g).map(|w| w.to_string());
    text(
        Col::Weight,
        weight.as_deref().unwrap_or_default(),
        &|v| match v.parse::<i32>() {
            Ok(w) if (0..=10_000_000).contains(&w) => Ok(w.to_string()),
            _ => Err((
                "invalid_weight",
                format!("{v:?} is not a weight in whole grams"),
            )),
        },
    )?;

    let prices = price_changes(shop, file, line, variant, &mut changes)?;
    let stock = stock_change(line, variant, &mut changes)?;
    Ok(RowDiff {
        line: line.line,
        variant: variant.map(|v| v.id),
        sku: line
            .get(Col::Sku)
            .or(variant.map(|v| v.sku.as_str()))
            .unwrap_or_default()
            .to_owned(),
        title: line
            .get(Col::Title)
            .or(item.map(|i| i.title.as_str()))
            .unwrap_or_default()
            .to_owned(),
        changes,
        prices,
        stock,
    })
}

/// Markets may share a price list: the column that differs from today's price counts.
fn price_changes(
    shop: &Shop,
    file: &File,
    line: &Line,
    variant: Option<&Variant>,
    changes: &mut Vec<Change>,
) -> Result<Vec<(Uuid, i64)>, Problem> {
    let mut prices: Vec<(Uuid, i64)> = Vec::new();
    for (n, code) in file.markets.iter().enumerate() {
        let col = Col::Price(n);
        let (Some(cell), Some((_, list))) = (
            line.get(col),
            shop.markets
                .iter()
                .find(|(c, _)| c.eq_ignore_ascii_case(code)),
        ) else {
            continue;
        };
        let amount = table::amount(cell).map_err(|(code, detail)| (col, code, detail))?;
        if amount > MAX_AMOUNT {
            return Err((col, "invalid_amount", format!("{cell:?} is too much")));
        }
        let current = variant.and_then(|v| v.prices.get(list).copied());
        if current.is_some_and(|c| c.0 == amount) {
            continue;
        }
        match prices.iter().find(|(l, _)| l == list) {
            Some((_, a)) if *a == amount => continue,
            Some(_) => {
                let detail = "another market with the same price list has another new price";
                return Err((col, "conflicting_value", detail.into()));
            }
            None => {}
        }
        if let Some((_, Some(compare_at))) = current
            && compare_at <= amount
        {
            let detail = format!(
                "the crossed-out price {} has to be higher; change it in the product first",
                CsvFormat::Comma.amount(compare_at)
            );
            return Err((col, "price_above_compare_at", detail));
        }
        prices.push((*list, amount));
        changes.push(Change {
            col,
            old: current
                .map(|c| CsvFormat::Comma.amount(c.0))
                .unwrap_or_default(),
            new: CsvFormat::Comma.amount(amount),
        });
    }
    Ok(prices)
}

fn stock_change(
    line: &Line,
    variant: Option<&Variant>,
    changes: &mut Vec<Change>,
) -> Result<Option<Adjustment>, Problem> {
    let Some(cell) = line.get(Col::Stock) else {
        return Ok(None);
    };
    let number = |v: &str| {
        v.parse::<i32>()
            .ok()
            .filter(|n| (-MAX_QUANTITY..=MAX_QUANTITY).contains(n))
            .ok_or_else(|| {
                let detail = format!("{v:?} is not a whole number of pieces");
                (Col::Stock, "invalid_stock", detail)
            })
    };
    let wanted = number(cell)?;
    let exported = match (variant, line.get(Col::StockExported)) {
        (Some(_), Some(v)) => Some(number(v)?),
        _ => None,
    };
    let (on_hand, moved) = variant.map_or((0, 0), |v| (v.on_hand, v.moved));
    let delta = match exported {
        Some(exported) => wanted - exported - moved,
        None => wanted - on_hand,
    };
    if delta == 0 {
        return Ok(None);
    }
    let after = on_hand + delta;
    if wanted < 0 || after < 0 {
        let detail = format!("the stock would be {}", after.min(wanted));
        return Err((Col::Stock, "negative_stock", detail));
    }
    if let Some(v) = variant
        && v.track
        && !v.allow_backorder
        && after < v.reserved
    {
        let detail = format!(
            "the stock would be {after}, but orders have reserved {}",
            v.reserved
        );
        return Err((Col::Stock, "below_reserved", detail));
    }
    changes.push(Change {
        col: Col::Stock,
        old: variant.map(|v| v.on_hand.to_string()).unwrap_or_default(),
        new: after.to_string(),
    });
    Ok(Some(match exported {
        Some(_) => Adjustment {
            delta: Some(delta),
            on_hand: None,
            note: Some("CSV import".into()),
        },
        None => Adjustment {
            delta: None,
            on_hand: Some(wanted),
            note: Some("CSV import".into()),
        },
    }))
}

// ---------------------------------------------------------------------------------------
// The product document after the import

fn unique_code(text: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = Some(slugify(text, 60))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    std::iter::once(base.clone())
        .chain((2..1000).map(|n| format!("{base}-{n}")))
        .find(|c| !taken(c))
        .unwrap_or(base)
}

/// The document with the rows' changes; validated. `category_ids` are added to it. `slug` is
/// the address of a product that has no text in the shop's language yet.
fn document(
    shop: &Shop,
    before: Option<&Product>,
    rows: &[RowDiff],
    category_ids: &[Uuid],
    slug: &str,
) -> Result<ProductInput, Error> {
    let name = |text: &str| I18n::from([(shop.locale.clone(), text.to_owned())]);
    let mut p = match before {
        Some(p) => products::product_input(p),
        None => ProductInput {
            status: ProductStatus::Draft,
            brand: None,
            gpsr: Default::default(),
            unit_measure: None,
            unit_quantity: None,
            heureka_category: None,
            google_category: None,
            translations: Vec::new(),
            options: Vec::new(),
            variants: Vec::new(),
            category_ids: Vec::new(),
            media: Vec::new(),
            parameters: Vec::new(),
            tax_categories: BTreeMap::new(),
        },
    };
    let text = match p.translations.iter().position(|t| t.locale == shop.locale) {
        Some(i) => i,
        None => {
            p.translations.push(ProductTranslation {
                locale: shop.locale.clone(),
                name: rows.first().map_or("", |r| &r.title).to_owned(),
                slug: slug.to_owned(),
                description_html: String::new(),
                short_description: String::new(),
                seo_title: None,
                seo_description: None,
            });
            p.translations.len() - 1
        }
    };
    for c in rows.iter().flat_map(RowDiff::document) {
        match c.col {
            Col::Title => p.translations[text].name = c.new.clone(),
            Col::Description => p.translations[text].description_html = c.new.clone(),
            Col::Status => p.status = ProductStatus::parse(&c.new),
            Col::Brand => p.brand = Some(c.new.clone()),
            Col::OptionName(n) if n < p.options.len() => {
                p.options[n]
                    .name_i18n
                    .insert(shop.locale.clone(), c.new.clone());
            }
            Col::OptionName(_) => {
                let code = unique_code(&c.new, "option", |x| p.options.iter().any(|o| o.code == x));
                p.options.push(ProductOption {
                    code,
                    name_i18n: name(&c.new),
                    values: Vec::new(),
                });
            }
            _ => {}
        }
    }
    for r in rows {
        let at = match r.variant {
            Some(id) => p.variants.iter().position(|v| v.id == Some(id)),
            None => {
                p.variants.push(VariantInput {
                    id: None,
                    sku: r.sku.clone(),
                    ean: None,
                    option_values: BTreeMap::new(),
                    weight_g: None,
                    is_default: false,
                });
                Some(p.variants.len() - 1)
            }
        }
        .ok_or(Error::NotFound)?;
        let sku_before = p.variants[at].sku.clone();
        for c in r.document() {
            match c.col {
                Col::Sku => p.variants[at].sku = c.new.clone(),
                Col::Gtin => p.variants[at].ean = Some(c.new.clone()),
                Col::Weight => p.variants[at].weight_g = c.new.parse().ok(),
                Col::OptionValue(n) => {
                    let option = p.options.get_mut(n).ok_or_else(|| {
                        invalid(
                            "missing_option_name",
                            format!("option{0}_value needs option{0}_name", n + 1),
                        )
                    })?;
                    let code = match option
                        .values
                        .iter()
                        .find(|v| label(&v.name_i18n, &shop.locale) == c.new)
                    {
                        Some(v) => v.code.clone(),
                        None => {
                            let code = unique_code(&c.new, "value", |x| {
                                option.values.iter().any(|v| v.code == x)
                            });
                            option.values.push(OptionValue {
                                code: code.clone(),
                                name_i18n: name(&c.new),
                                swatch: None,
                            });
                            code
                        }
                    };
                    let option = option.code.clone();
                    p.variants[at].option_values.insert(option, code);
                }
                _ => {}
            }
        }
        // Pictures and parameters of one variant refer to it by SKU.
        let sku = p.variants[at].sku.clone();
        if r.variant.is_some() && sku != sku_before {
            let refs = p.media.iter_mut().map(|m| &mut m.variant_sku);
            for s in refs.chain(p.parameters.iter_mut().map(|v| &mut v.variant_sku)) {
                if s.as_deref() == Some(&sku_before) {
                    *s = Some(sku.clone());
                }
            }
        }
    }
    for id in category_ids {
        if !p.category_ids.contains(id) {
            p.category_ids.push(*id);
        }
    }
    p.validate()?;
    Ok(p)
}

/// The category of a path, creating the levels that are missing.
async fn category(
    tx: &mut TenantTx,
    actor: &str,
    locale: &str,
    path: &[String],
) -> Result<Option<Uuid>, Error> {
    let mut parent: Option<Uuid> = None;
    for name in path {
        let existing = sqlx::query_scalar!(
            "SELECT c.id FROM categories c
             WHERE c.parent_id IS NOT DISTINCT FROM $1
               AND EXISTS (SELECT 1 FROM category_translations t
                           WHERE t.category_id = c.id AND lower(t.name) = lower($2))
             ORDER BY c.position LIMIT 1",
            parent,
            name
        )
        .fetch_optional(&mut **tx)
        .await?;
        parent = Some(match existing {
            Some(id) => id,
            None => {
                let slug = free_slug(tx, true, locale, &slugify(name, 200)).await?;
                let translation = CategoryTranslation {
                    locale: locale.to_owned(),
                    name: name.clone(),
                    slug,
                    description_html: String::new(),
                    seo_title: None,
                    seo_description: None,
                };
                let new = NewCategory {
                    parent_id: parent,
                    image_asset_id: None,
                    translations: vec![translation],
                };
                categories::create(tx, actor, &new).await?.id
            }
        });
    }
    Ok(parent)
}

// ---------------------------------------------------------------------------------------
// The worker steps

/// Every group with its product as the shop has it now, `CHUNK` products per transaction.
async fn chunk_items(
    db: &PgPool,
    tenant_id: Uuid,
    shop: &Shop,
    file: &File,
    groups: &[Group],
) -> Result<HashMap<Uuid, Item>, Error> {
    let ids: Vec<Uuid> = groups.iter().filter_map(|g| g.product).collect();
    let mut tx = tenant_tx(db, tenant_id).await?;
    let items = load(&mut tx, shop, &ids, file.stamp.as_deref()).await?;
    tx.commit().await?;
    Ok(items)
}

fn preview(file: &File, d: &RowDiff) -> RowChange {
    let short = |v: &str| v.chars().take(PREVIEW_CHARS).collect::<String>();
    let mut changes: Vec<&Change> = d.changes.iter().collect();
    changes.sort_by_key(|c| !matches!(c.col, Col::Price(_) | Col::Stock));
    RowChange {
        line: d.line,
        sku: d.sku.clone(),
        title: short(&d.title),
        created: d.variant.is_none(),
        fields: changes
            .into_iter()
            .map(|c| imports::FieldChange {
                field: match c.col {
                    Col::Price(n) => file::price_header(&file.markets[n]),
                    col => col.header(),
                },
                old: short(&c.old),
                new: short(&c.new),
            })
            .collect(),
    }
}

/// The dry run and the apply step of a product import. `Ok(Err(..))`: the file is unusable.
pub(super) async fn run(
    db: &PgPool,
    tenant_id: Uuid,
    run: &DataImport,
    bytes: Vec<u8>,
    apply: bool,
) -> Result<Result<(), table::FileError>, Error> {
    let parsed = tokio::task::spawn_blocking(move || file::read(&bytes))
        .await
        .map_err(internal)?;
    let file = match parsed {
        Ok(f) => f,
        Err(e) => return Ok(Err(e)),
    };
    let mut tx = tenant_tx(db, tenant_id).await?;
    let shop = shop(&mut tx).await?;
    let mut report = DataImportReport {
        headers: file.headers.clone(),
        ignored: file.ignored.clone(),
        rows: u32::try_from(file.lines.len()).unwrap_or(u32::MAX),
        ..DataImportReport::default()
    };
    report.ignored.extend(
        file.markets
            .iter()
            .filter(|code| {
                !shop
                    .markets
                    .iter()
                    .any(|(c, _)| c.eq_ignore_ascii_case(code))
            })
            .map(|code| file::price_header(code)),
    );
    let groups = resolve(&mut tx, &file, &mut report).await?;
    tx.commit().await?;

    if apply {
        apply_groups(db, tenant_id, run, &shop, &file, &groups, report).await?;
    } else {
        analyze(db, tenant_id, &shop, &file, &groups, &mut report).await?;
        let mut tx = tenant_tx(db, tenant_id).await?;
        imports::analyzed(&mut tx, run.id, &report).await?;
        tx.commit().await?;
    }
    Ok(Ok(()))
}

async fn analyze(
    db: &PgPool,
    tenant_id: Uuid,
    shop: &Shop,
    file: &File,
    groups: &[Group],
    report: &mut DataImportReport,
) -> Result<(), Error> {
    // Prices and stock come first in the preview.
    let (mut first, mut then) = (Vec::new(), Vec::new());
    for chunk in groups.chunks(CHUNK) {
        let items = chunk_items(db, tenant_id, shop, file, chunk).await?;
        for group in chunk {
            let item = group.product.and_then(|id| items.get(&id));
            let rows = diff(shop, file, group, item, report);
            if rows.is_empty() {
                continue;
            }
            if group.product.is_none() || rows.iter().any(|r| r.document().next().is_some()) {
                let before = match group.product {
                    Some(id) => {
                        let mut tx = tenant_tx(db, tenant_id).await?;
                        Some(products::get(&mut tx, id).await?)
                    }
                    None => None,
                };
                if let Err(e) = document(shop, before.as_ref(), &rows, &[], "new") {
                    skip(report, &rows, &e);
                    continue;
                }
            }
            if group.product.is_none() {
                report.count("new_products", 1);
            }
            for r in &rows {
                report.records += 1;
                if r.variant.is_none() {
                    report.new += 1;
                } else {
                    report.existing += 1;
                }
                report.count("price_changes", r.prices.len());
                if let Some(s) = &r.stock {
                    report.count("stock_changes", 1);
                    if s.on_hand.is_some() && r.variant.is_some() {
                        report.count("stock_set", 1);
                    }
                }
                let urgent = !r.prices.is_empty() || r.stock.is_some();
                let list = if urgent { &mut first } else { &mut then };
                if list.len() < PREVIEW_ROWS {
                    list.push(preview(file, r));
                }
            }
        }
    }
    first.append(&mut then);
    first.truncate(PREVIEW_ROWS);
    report.changes = first;
    let unchanged = report.rows - report.records - report.invalid_rows;
    report.count("unchanged", usize::try_from(unchanged).unwrap_or(0));
    Ok(())
}

/// The product as a whole is refused: none of its rows is imported.
fn skip(report: &mut DataImportReport, rows: &[RowDiff], e: &Error) {
    report.invalid_rows += u32::try_from(rows.len()).unwrap_or(0);
    let line = rows.first().map_or(0, |r| r.line);
    report.error(line, None, e.code(), e.to_string());
}

async fn apply_groups(
    db: &PgPool,
    tenant_id: Uuid,
    run: &DataImport,
    shop: &Shop,
    file: &File,
    groups: &[Group],
    mut report: DataImportReport,
) -> Result<(), Error> {
    let mut progress = DataImportProgress {
        total: run.report.as_ref().map_or(0, |r| r.records),
        ..run.progress.clone()
    };
    for chunk in groups.chunks(CHUNK) {
        let items = chunk_items(db, tenant_id, shop, file, chunk).await?;
        for group in chunk {
            let item = group.product.and_then(|id| items.get(&id));
            let quiet = &mut DataImportReport::default();
            if diff(shop, file, group, item, quiet).is_empty() && quiet.invalid_rows == 0 {
                continue;
            }
            let problems =
                apply_group(db, tenant_id, run.id, shop, file, group, &mut progress).await?;
            report.invalid_rows += problems.invalid_rows;
            report.truncated |= problems.truncated;
            for e in problems.errors {
                report.error(e.line, e.field.as_deref(), &e.code, e.detail);
            }
        }
    }
    progress.total = progress.done;
    // The dry run's counts and preview stay; the mistakes are the ones of this step.
    let mut done = run.report.clone().unwrap_or_default();
    done.errors = report.errors;
    done.truncated = report.truncated;
    done.invalid_rows = report.invalid_rows;
    let mut tx = tenant_tx(db, tenant_id).await?;
    imports::finish(&mut tx, run.id, &progress, Some(&done)).await?;
    tx.commit().await?;
    Ok(())
}

/// One product in one transaction; returns its rows that were not imported.
async fn apply_group(
    db: &PgPool,
    tenant_id: Uuid,
    import_id: Uuid,
    shop: &Shop,
    file: &File,
    group: &Group,
    progress: &mut DataImportProgress,
) -> Result<DataImportReport, Error> {
    let mut problems = DataImportReport::default();
    let mut tx = tenant_tx(db, tenant_id).await?;
    let item = match group.product {
        Some(id) => {
            // Imports of the same product run one after the other.
            sqlx::query_scalar!("SELECT id FROM products WHERE id = $1 FOR UPDATE", id)
                .fetch_optional(&mut *tx)
                .await?;
            load(&mut tx, shop, &[id], file.stamp.as_deref())
                .await?
                .remove(&id)
        }
        None => None,
    };
    let rows = diff(shop, file, group, item.as_ref(), &mut problems);
    if rows.is_empty() {
        return Ok(problems);
    }
    let stamp = file.stamp.as_deref();
    match write(&mut tx, import_id, shop, stamp, group.product, &rows).await {
        Ok(()) => {}
        Err(e @ (Error::Validation { .. } | Error::Conflict { .. } | Error::NotFound)) => {
            skip(&mut problems, &rows, &e);
            return Ok(problems);
        }
        Err(e) => return Err(e),
    }
    let mut after = progress.clone();
    for r in &rows {
        after.done += 1;
        if r.variant.is_none() {
            after.created += 1;
        } else {
            after.updated += 1;
        }
    }
    imports::save_progress(&mut tx, import_id, &after).await?;
    tx.commit().await?;
    *progress = after;
    Ok(problems)
}

async fn write(
    tx: &mut TenantTx,
    import_id: Uuid,
    shop: &Shop,
    stamp: Option<&str>,
    product: Option<Uuid>,
    rows: &[RowDiff],
) -> Result<(), Error> {
    let actor = &format!("import:{import_id}");
    let mut ids: HashMap<String, Uuid> = rows
        .iter()
        .filter_map(|r| Some((r.sku.clone(), r.variant?)))
        .collect();
    let new = rows.iter().any(|r| r.variant.is_none());
    if new || rows.iter().any(|r| r.document().next().is_some()) {
        let before = match product {
            Some(id) => Some(products::get(tx, id).await?),
            None => None,
        };
        let mut category_ids = Vec::new();
        for c in rows.iter().flat_map(RowDiff::document) {
            if c.col == Col::Categories {
                // The new ones are appended to the old ones.
                let added = c.new.strip_prefix(&c.old).unwrap_or(&c.new);
                for path in file::category_paths(added) {
                    category_ids.extend(category(tx, actor, &shop.locale, &path).await?);
                }
            }
        }
        let title = rows.first().map_or("", |r| &r.title);
        let slug = free_slug(tx, false, &shop.locale, &slugify(title, 200)).await?;
        let input = document(shop, before.as_ref(), rows, &category_ids, &slug)?;
        let saved = match product {
            Some(id) => products::replace(tx, actor, id, &input).await?,
            None => products::create(tx, actor, &input).await?,
        };
        ids.extend(saved.variants.into_iter().map(|v| (v.sku, v.id)));
    }
    let id_of = |sku: &str| ids.get(sku).copied().ok_or(Error::NotFound);

    let mut lists: BTreeMap<Uuid, Vec<PriceItem>> = BTreeMap::new();
    for r in rows {
        for (list, amount_minor) in &r.prices {
            lists.entry(*list).or_default().push(PriceItem {
                variant_id: id_of(&r.sku)?,
                amount_minor: *amount_minor,
                compare_at_minor: None,
            });
        }
    }
    for (list, items) in lists {
        let input = PriceUpsert {
            reason: Default::default(),
            imported: true,
            items,
        };
        pricing::upsert_prices(tx, actor, list, &input).await?;
    }
    for r in rows {
        if let Some(adjustment) = &r.stock {
            let reference = match stamp {
                Some(stamp) if adjustment.delta.is_some() => {
                    format!("{}{import_id}", export_ref(stamp))
                }
                _ => format!("csv:{import_id}"),
            };
            inventory::adjust(tx, actor, id_of(&r.sku)?, &reference, adjustment).await?;
        }
    }
    Ok(())
}
