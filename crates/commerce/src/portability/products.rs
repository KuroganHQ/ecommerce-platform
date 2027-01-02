use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use platform::Error;
use platform::db::{TenantTx, staff_snapshot, tenant_tx};
use platform::http::SafeClient;
use platform::queue;
use platform::storage::Storage;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::imports::{
    self, DataImport, DataImportProgress, DataImportReport, NewProduct, PriceMarket, RowChange,
    RowError,
};
use super::product_file::{self as file, Col, CsvFormat, File, Line, Origin, Picture, Problem};
use super::table;
use crate::ai::proposals::i18n_get;
use crate::audit;
use crate::catalog::categories::{self, CategoryTranslation, NewCategory};
use crate::catalog::products::{
    self, OptionValue, Product, ProductInput, ProductMedia, ProductOption, ProductStatus,
    ProductTranslation, VariantInput,
};
use crate::catalog::{I18n, ean_valid, sanitize_html};
use crate::feeds::export::category_paths;
use crate::feeds::import::{free_slug, sku_ok};
use crate::feeds::slugify;
use crate::inventory::{self, Adjustment, LevelSettings, MAX_QUANTITY};
use crate::markets::invalid;
use crate::media::{self, AssetVariant, FromUrl};
use crate::pricing::{self, PriceItem, PriceUpsert, cart::MAX_AMOUNT};

const CHUNK: usize = 500;
const PREVIEW_ROWS: usize = 50;
const PREVIEW_CHARS: usize = 200;
const PREVIEW_NEW: usize = 10;
const MAX_PICTURES: usize = 100;
const PICTURE_SOURCE: &str = "csv";
const ROWS_PER_TURN: u32 = 50;
const LONGEST_TURN: Duration = Duration::from_secs(30);

struct Shop {
    locale: String,
    main_code: String,
    main_market: PriceMarket,
    media_base: String,
    price_lists: Vec<(Uuid, Vec<String>)>,
    categories: HashMap<Uuid, String>,
    guides: Vec<(Uuid, String)>,
}

impl Shop {
    fn guide_at(&self, written: &str) -> Option<Uuid> {
        let address = written
            .strip_prefix(&format!("{}/", self.locale))
            .unwrap_or(written);
        self.guides
            .iter()
            .find(|(_, a)| a == address)
            .map(|(id, _)| *id)
    }

    fn guide_address(&self, guide: Option<Uuid>) -> String {
        self.guides
            .iter()
            .find(|(id, _)| Some(*id) == guide)
            .map(|(_, address)| address.clone())
            .unwrap_or_default()
    }

    fn price_lists_of<'a>(&'a self, markets: &'a [String]) -> impl Iterator<Item = Uuid> + 'a {
        self.price_lists
            .iter()
            .filter(|(_, codes)| codes.iter().any(|c| markets.contains(c)))
            .map(|(list, _)| *list)
    }

    fn sharing_prices_with(&self, market: &str) -> Vec<String> {
        let lists = self.price_lists.iter().map(|(_, codes)| codes);
        lists
            .filter(|codes| codes.iter().any(|c| c == market))
            .flatten()
            .cloned()
            .collect()
    }

    fn own_picture(&self, url: &str) -> Option<Uuid> {
        let key = url.strip_prefix(&self.media_base)?;
        key.split('/').next()?.parse().ok()
    }
}

type Pictures = HashMap<String, Option<Uuid>>;

struct Import<'a> {
    db: &'a PgPool,
    storage: &'a Storage,
    fetch: &'a SafeClient,
    tenant_id: Uuid,
    shop: Shop,
    file: File,
}

struct Item {
    status: ProductStatus,
    brand: String,
    title: String,
    description: String,
    categories: Vec<String>,
    size_guide: String,
    options: Vec<String>,
    pictures: Vec<(Uuid, Option<String>)>,
    variants: Vec<Variant>,
}

struct Variant {
    id: Uuid,
    sku: String,
    gtin: String,
    weight_g: Option<i32>,
    values: Vec<String>,
    prices: HashMap<Uuid, (i64, Option<i64>)>,
    on_hand: i32,
    reserved: i32,
    track: bool,
    allow_backorder: bool,
    moved_since_export: i32,
}

type OptionLabels = (String, HashMap<String, String>);

fn label(names: &I18n, locale: &str) -> String {
    i18n_get(names, locale).unwrap_or_default()
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}

async fn shop(tx: &mut TenantTx, storage: &Storage) -> Result<Shop, Error> {
    let main =
        sqlx::query!("SELECT code, name, currency, default_locale FROM markets WHERE is_default")
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| invalid("no_market", "the shop has no default market"))?;
    let locale = main.default_locale;
    let mut price_lists: Vec<(Uuid, Vec<String>)> = Vec::new();
    for m in sqlx::query!(
        r#"SELECT code, price_list_id AS "list!" FROM markets WHERE price_list_id IS NOT NULL
           ORDER BY is_default DESC, code"#
    )
    .fetch_all(&mut **tx)
    .await?
    {
        match price_lists.iter_mut().find(|(list, _)| *list == m.list) {
            Some((_, codes)) => codes.push(m.code),
            None => price_lists.push((m.list, vec![m.code])),
        }
    }
    let categories = category_paths(tx, &locale, &locale)
        .await?
        .into_iter()
        .map(|(id, path)| (id, path.join(" > ")))
        .collect();
    let guides = sqlx::query!(
        r#"SELECT page_id, CASE WHEN locale = $1 THEN slug ELSE locale || '/' || slug END AS "address!"
           FROM page_translations ORDER BY page_id, (locale = $1) DESC, locale"#,
        locale
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.page_id, r.address))
    .collect();
    Ok(Shop {
        locale,
        main_code: main.code,
        main_market: PriceMarket {
            price_market: main.name,
            currency: main.currency,
        },
        media_base: storage.media_url(&format!("media/{}/", tx.tenant_id())),
        price_lists,
        categories,
        guides,
    })
}

async fn load(
    tx: &mut TenantTx,
    shop: &Shop,
    ids: &[Uuid],
    stamp: Option<&str>,
) -> Result<HashMap<Uuid, Item>, Error> {
    let mut items: HashMap<Uuid, Item> = sqlx::query!(
        r#"SELECT p.id, p.status, p.brand, p.size_guide_id, t.name AS "name?",
                  t.description_html AS "description?",
                  ARRAY(SELECT c.category_id FROM product_categories c WHERE c.product_id = p.id
                        ORDER BY c.category_id) AS "categories!"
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
                categories: r
                    .categories
                    .iter()
                    .filter_map(|id| shop.categories.get(id).cloned())
                    .collect(),
                size_guide: shop.guide_address(r.size_guide_id),
                options: Vec::new(),
                pictures: Vec::new(),
                variants: Vec::new(),
            },
        )
    })
    .collect();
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
    for r in sqlx::query!(
        "SELECT m.product_id, m.asset_id, a.variants FROM product_media m
         JOIN assets a ON a.id = m.asset_id
         WHERE m.product_id = ANY($1) ORDER BY m.position",
        ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        let files: Vec<AssetVariant> = serde_json::from_value(r.variants).map_err(internal)?;
        let largest = files
            .into_iter()
            .filter(|f| f.format == "jpeg" || f.format == "png")
            .max_by_key(|f| f.width);
        if let Some(i) = items.get_mut(&r.product_id) {
            i.pictures.push((r.asset_id, largest.map(|f| f.key)));
        }
    }
    let variants = sqlx::query!(
        r#"SELECT v.id, v.product_id, v.sku, v.ean, v.option_values, v.weight_g,
                  coalesce(l.on_hand, 0) AS "on_hand!", coalesce(l.reserved, 0) AS "reserved!",
                  coalesce(l.track, true) AS "track!",
                  coalesce(l.allow_backorder, false) AS "allow_backorder!",
                  coalesce((SELECT sum(m.quantity) FROM stock_movements m
                            WHERE $2::text IS NOT NULL AND m.variant_id = v.id
                              AND m.kind = 'adjust' AND m.ref_type = 'manual'
                              AND starts_with(m.ref_id, $2)), 0)::int AS "moved_since_export!"
           FROM variants v LEFT JOIN inventory_levels l ON l.variant_id = v.id
           WHERE v.product_id = ANY($1) ORDER BY v.position"#,
        ids,
        stamp.map(movements_of_export)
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
                moved_since_export: r.moved_since_export,
            });
        }
    }
    Ok(items)
}

fn movements_of_export(stamp: &str) -> String {
    format!("csv:{stamp}:")
}

pub async fn export(
    db: &PgPool,
    storage: &Storage,
    tenant_id: Uuid,
    actor: &str,
    format: CsvFormat,
) -> Result<Vec<u8>, Error> {
    let mut owned = staff_snapshot(db, tenant_id).await?;
    let tx = &mut owned;
    let shop = shop(tx, storage).await?;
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
        Col::SizeGuide,
    ];
    cols.extend((0..options).flat_map(|n| [Col::OptionName(n), Col::OptionValue(n)]));
    cols.extend([Col::Sku, Col::Gtin, Col::Weight]);
    cols.extend((0..shop.price_lists.len()).map(Col::Price));
    cols.extend([Col::Stock, Col::StockExported, Col::Images]);

    let stamp = Utc::now().format("%Y%m%dt%H%M%S%3fz").to_string();
    let mut out = file::csv_writer(format);
    out.write_record(cols.iter().map(|c| match c {
        Col::Price(n) => file::price_header(&shop.price_lists[*n].1),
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
                            .get(&shop.price_lists[*i].0)
                            .map(|p| format.amount(p.0))
                            .unwrap_or_default(),
                        Col::Images if n == 0 => {
                            let keys = item.pictures.iter().filter_map(|(_, key)| key.as_ref());
                            let urls: Vec<String> =
                                keys.map(|key| storage.media_url(key)).collect();
                            urls.join(" | ")
                        }
                        col => exported(item, *id, v, n == 0, *col),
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
    owned.commit().await?;
    out.into_inner().map_err(internal)
}

fn exported(item: &Item, id: Uuid, v: &Variant, first: bool, col: Col) -> String {
    match col {
        Col::ProductId => id.to_string(),
        Col::VariantId => v.id.to_string(),
        Col::Stock | Col::StockExported if v.track => v.on_hand.to_string(),
        col if col.is_of_product() && !first => String::new(),
        Col::Description if item.description.encode_utf16().count() > file::EXCEL_CELL => {
            String::new()
        }
        col => current(Some(item), Some(v), col),
    }
}

fn current(item: Option<&Item>, variant: Option<&Variant>, col: Col) -> String {
    let of_item = |f: fn(&Item) -> &str| item.map_or("", f).to_owned();
    let of_variant = |f: fn(&Variant) -> &str| variant.map_or("", f).to_owned();
    match col {
        Col::Title => of_item(|i| &i.title),
        Col::Status => item
            .map_or(ProductStatus::Draft, |i| i.status)
            .as_str()
            .to_owned(),
        Col::Brand => of_item(|i| &i.brand),
        Col::Description => of_item(|i| &i.description),
        Col::Categories => item.map_or_else(String::new, |i| i.categories.join(" | ")),
        Col::SizeGuide => of_item(|i| &i.size_guide),
        Col::OptionName(n) => item
            .and_then(|i| i.options.get(n).cloned())
            .unwrap_or_default(),
        Col::OptionValue(n) => variant
            .and_then(|v| v.values.get(n).cloned())
            .unwrap_or_default(),
        Col::Sku => of_variant(|v| &v.sku),
        Col::Gtin => of_variant(|v| &v.gtin),
        Col::Weight => variant
            .and_then(|v| v.weight_g)
            .map(|w| w.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

struct Group {
    product: Option<Uuid>,
    rows: Vec<GroupRow>,
}

struct GroupRow {
    index: usize,
    variant: Option<Uuid>,
}

fn refuse(report: &mut DataImportReport, file: &File, line: &Line, problem: Problem) {
    let (col, code, detail) = problem;
    report.invalid_rows += 1;
    report.error(line.line, Some(&file.header(col)), code, detail);
}

#[derive(Default)]
struct Known {
    products: HashSet<Uuid>,
    by_id: HashMap<Uuid, Uuid>,
    by_sku: HashMap<String, (Uuid, Uuid)>,
}

impl Known {
    fn find<'a>(&self, line: &'a Line) -> Result<Found<'a>, Problem> {
        let owner = line.get(Col::Sku).and_then(|s| self.by_sku.get(s).copied());
        let product = match line.get(Col::ProductId) {
            None => None,
            Some(id) => Some(
                id.parse()
                    .ok()
                    .filter(|id| self.products.contains(id))
                    .ok_or_else(|| {
                        let detail = "this shop has no such product";
                        (Col::ProductId, "unknown_product", detail.into())
                    })?,
            ),
        };
        let variant = match line.get(Col::VariantId) {
            None => owner,
            Some(id) => Some(
                id.parse()
                    .ok()
                    .and_then(|id: Uuid| Some((id, *self.by_id.get(&id)?)))
                    .filter(|v| product.is_none_or(|p| p == v.1))
                    .ok_or_else(|| {
                        let detail = "this shop has no such variant";
                        (Col::VariantId, "unknown_variant", detail.into())
                    })?,
            ),
        };
        if let (Some(v), Some(o)) = (variant, owner)
            && (v.0 != o.0 || product.is_some_and(|p| p != o.1))
        {
            let detail = "another variant has this SKU";
            return Err((Col::Sku, "sku_taken", detail.into()));
        }
        if let Some((id, product)) = variant {
            return Ok((Ok(product), Some(id)));
        }
        if line.get(Col::Sku).is_none() {
            return Err((Col::Sku, "missing", "a row needs a SKU".into()));
        }
        let missing = || (Col::Title, "missing", "a new product needs a title".into());
        match product {
            Some(p) => Ok((Ok(p), None)),
            None => {
                let title = line.get(Col::Title).ok_or_else(missing)?;
                Ok((Err(line.get(Col::Handle).unwrap_or(title)), None))
            }
        }
    }
}

type Found<'a> = (Result<Uuid, &'a str>, Option<Uuid>);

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
    let mut known = Known {
        products: sqlx::query_scalar!(
            "SELECT id FROM products WHERE id = ANY($1)",
            &ids(Col::ProductId)
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect(),
        ..Known::default()
    };
    for v in sqlx::query!(
        "SELECT id, product_id, sku FROM variants WHERE id = ANY($1) OR sku = ANY($2)",
        &ids(Col::VariantId),
        &skus
    )
    .fetch_all(&mut **tx)
    .await?
    {
        known.by_id.insert(v.id, v.product_id);
        known.by_sku.insert(v.sku, (v.id, v.product_id));
    }

    let (mut seen_skus, mut seen_variants) = (HashSet::new(), HashSet::new());
    let mut rows: Vec<(Result<Uuid, &str>, GroupRow)> = Vec::new();
    let mut product_by_name: HashMap<&str, Uuid> = HashMap::new();
    for (index, line) in file.lines.iter().enumerate() {
        if let Some((col, code, detail)) = &line.refused {
            report.invalid_rows += 1;
            let field = col.map(|c| file.header(c));
            report.error(line.line, field.as_deref(), code, detail);
            continue;
        }
        let found = if line.get(Col::Sku).is_some_and(|s| !seen_skus.insert(s)) {
            Err((
                Col::Sku,
                "duplicate_sku",
                "the SKU is on an earlier line".into(),
            ))
        } else {
            known.find(line)
        };
        let (owner, variant) = match found {
            Ok((_, Some(id))) if !seen_variants.insert(id) => {
                let detail = "this variant is on an earlier line";
                refuse(
                    report,
                    file,
                    line,
                    (Col::Sku, "duplicate_sku", detail.into()),
                );
                continue;
            }
            Ok(found) => found,
            Err(problem) => {
                refuse(report, file, line, problem);
                continue;
            }
        };
        let name = line.get(Col::Handle).or(line.get(Col::Title));
        if let (Ok(product), Some(_), Some(name)) = (owner, variant, name) {
            let of_name = *product_by_name.entry(name).or_insert(product);
            if line.get(Col::Handle).is_some() && of_name != product {
                let detail = "another product has this SKU";
                refuse(report, file, line, (Col::Sku, "sku_taken", detail.into()));
                continue;
            }
        }
        rows.push((owner, GroupRow { index, variant }));
    }

    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<Result<Uuid, &str>, usize> = HashMap::new();
    for (owner, row) in rows {
        let key = owner.or_else(|name| product_by_name.get(name).copied().ok_or(name));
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

struct Change {
    col: Col,
    old: String,
    new: String,
}

struct RowDiff {
    line: u64,
    variant: Option<Uuid>,
    sku: String,
    title: String,
    changes: Vec<Change>,
    prices: Vec<(Uuid, i64)>,
    stock: Option<Adjustment>,
    untracked: bool,
    pictures: Vec<(Option<Uuid>, Picture)>,
}

impl RowDiff {
    fn document(&self) -> impl Iterator<Item = &Change> {
        self.changes
            .iter()
            .filter(|c| !matches!(c.col, Col::Price(_) | Col::Stock))
    }

    fn saves_product(&self) -> bool {
        self.variant.is_none() || self.document().next().is_some()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Downloads {
    Follow,
    Done,
}

fn new_pictures(
    file: &File,
    group: &Group,
    accepted: &HashSet<u64>,
    item: Option<&Item>,
    (known, downloads): (&Pictures, Downloads),
    report: &mut DataImportReport,
) -> Vec<(Option<Uuid>, Picture)> {
    let mut taken: HashSet<Uuid> = item
        .iter()
        .flat_map(|i| i.pictures.iter().map(|(id, _)| *id))
        .collect();
    let room = MAX_PICTURES.saturating_sub(taken.len());
    let mut urls = HashSet::new();
    let mut new = Vec::new();
    for p in group
        .rows
        .iter()
        .flat_map(|r| file.lines[r.index].pictures.iter())
        .filter(|p| !p.of_variant_row || accepted.contains(&p.line))
        .filter(|p| urls.insert(p.url.as_str()))
    {
        let asset = match known.get(&p.url) {
            None => None,
            Some(Some(id)) if taken.insert(*id) => Some(*id),
            Some(_) => continue,
        };
        if new.len() < room && (asset.is_some() || downloads == Downloads::Follow) {
            new.push((asset, p.clone()));
        } else {
            let field = file.header(Col::Images);
            report.error(p.line, Some(&field), "too_many_images", p.url.as_str());
        }
    }
    new
}

fn diff(
    shop: &Shop,
    file: &File,
    group: &Group,
    item: Option<&Item>,
    pictures: (&Pictures, Downloads),
    report: &mut DataImportReport,
) -> Vec<RowDiff> {
    let mut stated: BTreeMap<Col, &str> = BTreeMap::new();
    for line in group.rows.iter().map(|r| &file.lines[r.index]) {
        for col in Col::compared().filter(|c| c.is_of_product()) {
            if let Some(cell) = line.get(col) {
                stated.entry(col).or_insert(cell);
            }
        }
    }
    let mut taken: HashSet<Col> = HashSet::new();
    let mut out = Vec::new();
    for row in &group.rows {
        let line = &file.lines[row.index];
        let variant = item.and_then(|i| i.variants.iter().find(|v| Some(v.id) == row.variant));
        match row_diff(shop, file, line, item, variant, &stated, &taken) {
            Ok(d) => {
                if variant.is_some() && sets_stock(line) {
                    report.count("stock_set", 1);
                }
                taken.extend(d.document().map(|c| c.col).filter(|c| c.is_of_product()));
                out.push(d);
            }
            Err(problem) => refuse(report, file, line, problem),
        }
    }
    let accepted: HashSet<u64> = out.iter().map(|d| d.line).collect();
    if let Some(first) = out.first_mut() {
        let new = new_pictures(file, group, &accepted, item, pictures, report);
        if !new.is_empty() {
            let old = item.map_or(0, |i| i.pictures.len());
            first.changes.push(Change {
                col: Col::Images,
                old: if old == 0 {
                    String::new()
                } else {
                    old.to_string()
                },
                new: (old + new.len()).to_string(),
            });
            first.pictures = new;
        }
    }
    out.retain(|d| d.variant.is_none() || !d.changes.is_empty());
    out
}

fn row_diff(
    shop: &Shop,
    file: &File,
    line: &Line,
    item: Option<&Item>,
    variant: Option<&Variant>,
    stated: &BTreeMap<Col, &str>,
    taken: &HashSet<Col>,
) -> Result<RowDiff, Problem> {
    let mut changes: Vec<Change> = Vec::new();
    for col in Col::compared() {
        let Some(cell) = line.get(col) else { continue };
        if stated.get(&col).is_some_and(|first| *first != cell) {
            let detail = "an earlier line gives this product another value";
            return Err((col, "conflicting_value", detail.into()));
        }
        let old = current(item, variant, col);
        if cell == old.replace("\r\n", "\n").trim() {
            continue;
        }
        let new = parse(shop, col, cell, item).map_err(|(code, detail)| (col, code, detail))?;
        if new != old && !taken.contains(&col) {
            changes.push(Change { col, old, new });
        }
    }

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
        untracked: variant.is_none() && line.untracked,
        pictures: Vec::new(),
    })
}

fn parse(shop: &Shop, col: Col, v: &str, item: Option<&Item>) -> table::CellResult<String> {
    match col {
        Col::Title => table::text(v, 300),
        Col::Brand => table::text(v, 200),
        Col::OptionName(_) | Col::OptionValue(_) => table::text(v, 100),
        Col::Description => Ok(sanitize_html(v)),
        Col::Status => Some(v.to_lowercase())
            .filter(|v| ProductStatus::parse(v).as_str() == v)
            .ok_or_else(|| {
                let detail = format!("{v:?} is not draft, active or archived");
                ("invalid_status", detail)
            }),
        Col::Categories => with_categories(item.map_or(&[], |i| &i.categories), v),
        Col::SizeGuide => match shop.guide_at(v) {
            None => Err((
                "unknown_size_guide",
                format!("the shop has no page at {v:?}"),
            )),
            guide => Ok(shop.guide_address(guide)),
        },
        Col::Sku if !sku_ok(v) => {
            let detail = "a SKU is 1-64 letters, digits or signs without spaces and accents";
            Err(("invalid_sku", detail.into()))
        }
        Col::Gtin => Some(v.split_whitespace().collect::<String>())
            .filter(|digits| ean_valid(digits))
            .ok_or_else(|| ("invalid_gtin", format!("{v:?} is not a valid GTIN (EAN)"))),
        Col::Weight if !v.parse().is_ok_and(|w: i32| (0..=10_000_000).contains(&w)) => {
            let detail = format!("{v:?} is not a weight in whole grams");
            Err(("invalid_weight", detail))
        }
        _ => Ok(v.to_owned()),
    }
}

fn with_categories(current: &[String], v: &str) -> table::CellResult<String> {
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
}

fn price_changes(
    shop: &Shop,
    file: &File,
    line: &Line,
    variant: Option<&Variant>,
    changes: &mut Vec<Change>,
) -> Result<Vec<(Uuid, i64)>, Problem> {
    let mut stated: BTreeMap<Uuid, (Col, i64)> = BTreeMap::new();
    for (n, markets) in file.markets.iter().enumerate() {
        let col = Col::Price(n);
        let Some(cell) = line.get(col) else { continue };
        for list in shop.price_lists_of(markets) {
            let amount = table::amount(cell).map_err(|(code, detail)| (col, code, detail))?;
            if amount > MAX_AMOUNT {
                return Err((col, "invalid_amount", format!("{cell:?} is too much")));
            }
            if stated.entry(list).or_insert((col, amount)).1 != amount {
                let detail = "another market with the same price list has another price";
                return Err((col, "conflicting_value", detail.into()));
            }
        }
    }
    let mut prices = Vec::new();
    for (list, (col, amount)) in stated {
        let current = variant.and_then(|v| v.prices.get(&list).copied());
        if current.is_some_and(|c| c.0 == amount) {
            continue;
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
        prices.push((list, amount));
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

fn sets_stock(line: &Line) -> bool {
    let has_exported_number =
        line.get(Col::VariantId).is_some() && line.get(Col::StockExported).is_some();
    line.get(Col::Stock).is_some() && !has_exported_number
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
    let exported = line
        .get(Col::StockExported)
        .filter(|_| !sets_stock(line))
        .map(number)
        .transpose()?;
    let (on_hand, already_moved) = variant.map_or((0, 0), |v| (v.on_hand, v.moved_since_export));
    let delta = match exported {
        Some(exported) => (wanted - exported) - already_moved,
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
    Ok(Some(Adjustment {
        delta: exported.map(|_| delta),
        on_hand: exported.is_none().then_some(wanted),
        note: Some("CSV import".into()),
    }))
}

fn unique_code(text: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = Some(slugify(text, 60))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    std::iter::once(base.clone())
        .chain((2..1000).map(|n| format!("{base}-{n}")))
        .find(|c| !taken(c))
        .unwrap_or(base)
}

fn document(
    shop: &Shop,
    before: Option<&Product>,
    rows: &[RowDiff],
    category_ids: &[Uuid],
    slug_if_untranslated: &str,
) -> Result<ProductInput, Error> {
    let name = |text: &str| I18n::from([(shop.locale.clone(), text.to_owned())]);
    let mut p = before.map(products::product_input).unwrap_or_default();
    let title = rows.first().map_or("", |r| &r.title);
    let has_text = p.translations.iter().any(|t| t.locale == shop.locale);
    if !has_text && !title.is_empty() {
        p.translations.push(ProductTranslation {
            locale: shop.locale.clone(),
            name: title.to_owned(),
            slug: slug_if_untranslated.to_owned(),
            ..ProductTranslation::default()
        });
    }
    let missing_title = || {
        invalid(
            "missing_title",
            "a product needs a title in the shop's language",
        )
    };
    for c in rows.iter().flat_map(RowDiff::document) {
        match c.col {
            Col::Title | Col::Description => {
                let text = p
                    .translations
                    .iter_mut()
                    .find(|t| t.locale == shop.locale)
                    .ok_or_else(missing_title)?;
                if c.col == Col::Title {
                    text.name = c.new.clone();
                } else {
                    text.description_html = c.new.clone();
                }
            }
            Col::Status => p.status = ProductStatus::parse(&c.new),
            Col::Brand => p.brand = Some(c.new.clone()),
            Col::SizeGuide => p.size_guide_id = shop.guide_at(&c.new),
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
                    sku: r.sku.clone(),
                    ..VariantInput::default()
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
    for (asset, picture) in rows.iter().flat_map(|r| &r.pictures) {
        let Some(asset_id) = *asset else { continue };
        let of_variant = |sku: &&Arc<str>| p.variants.iter().any(|v| v.sku == ***sku);
        let alt = Some(picture.alt.clone()).filter(|alt| !alt.is_empty());
        p.media.push(ProductMedia {
            asset_id,
            variant_sku: picture
                .sku
                .as_ref()
                .filter(of_variant)
                .map(|s| s.to_string()),
            alt_i18n: alt.map(|alt| name(&alt)).unwrap_or_default(),
        });
    }
    for id in category_ids {
        if !p.category_ids.contains(id) {
            p.category_ids.push(*id);
        }
    }
    p.validate()?;
    Ok(p)
}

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
                           WHERE t.category_id = c.id AND t.locale = $3
                             AND lower(t.name) = lower($2))
             ORDER BY c.position LIMIT 1",
            parent,
            name,
            locale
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
                    ..CategoryTranslation::default()
                };
                let new = NewCategory {
                    parent_id: parent,
                    translations: vec![translation],
                    ..NewCategory::default()
                };
                categories::create(tx, actor, &new).await?.id
            }
        });
    }
    Ok(parent)
}

async fn chunk_items(import: &Import<'_>, groups: &[Group]) -> Result<HashMap<Uuid, Item>, Error> {
    let ids: Vec<Uuid> = groups.iter().filter_map(|g| g.product).collect();
    let mut tx = tenant_tx(import.db, import.tenant_id).await?;
    load(&mut tx, &import.shop, &ids, import.file.stamp.as_deref()).await
}

async fn known_pictures(tx: &mut TenantTx, shop: &Shop, file: &File) -> Result<Pictures, Error> {
    let urls: HashSet<&str> = file
        .lines
        .iter()
        .flat_map(|l| l.pictures.iter().map(|p| p.url.as_str()))
        .collect();
    let own: Vec<(&str, Uuid)> = urls
        .iter()
        .filter_map(|url| Some((*url, shop.own_picture(url)?)))
        .collect();
    let ids: Vec<Uuid> = own.iter().map(|(_, id)| *id).collect();
    let existing: HashSet<Uuid> =
        sqlx::query_scalar!("SELECT id FROM assets WHERE id = ANY($1)", &ids)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .collect();
    let urls: Vec<String> = urls.into_iter().map(str::to_owned).collect();
    let mut known: Pictures = sqlx::query!(
        "SELECT m.external_id, a.id FROM import_mappings m JOIN assets a ON a.id = m.entity_id
         WHERE m.source = $1 AND m.entity_type = 'asset' AND m.external_id = ANY($2)",
        PICTURE_SOURCE,
        &urls
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.external_id, Some(r.id)))
    .collect();
    let own = own.into_iter().filter(|(_, id)| existing.contains(id));
    known.extend(own.map(|(url, id)| (url.to_owned(), Some(id))));
    Ok(known)
}

fn excerpts(old: &str, new: &str) -> (String, String) {
    let same = old.chars().zip(new.chars()).take_while(|(a, b)| a == b);
    let first_difference = same.count();
    let start = if first_difference < PREVIEW_CHARS / 2 {
        0
    } else {
        first_difference - PREVIEW_CHARS / 4
    };
    let cut = |v: &str| {
        let shown = v.chars().skip(start).take(PREVIEW_CHARS);
        let lead = if start > 0 { "…" } else { "" };
        lead.chars().chain(shown).collect()
    };
    (cut(old), cut(new))
}

fn preview(file: &File, d: &RowDiff) -> RowChange {
    let mut changes: Vec<&Change> = d.changes.iter().collect();
    changes.sort_by_key(|c| !matches!(c.col, Col::Price(_) | Col::Stock));
    RowChange {
        line: d.line,
        sku: d.sku.clone(),
        title: d.title.chars().take(PREVIEW_CHARS).collect(),
        created: d.variant.is_none(),
        fields: changes
            .into_iter()
            .map(|c| {
                let (old, new) = excerpts(&c.old, &c.new);
                imports::FieldChange {
                    field: file.header(c.col),
                    old,
                    new,
                }
            })
            .collect(),
    }
}

pub(super) async fn run(
    db: &PgPool,
    storage: &Storage,
    fetch: &SafeClient,
    tenant_id: Uuid,
    run: &DataImport,
    bytes: Vec<u8>,
    apply: bool,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant_id).await?;
    let shop = shop(&mut tx, storage).await?;
    let chosen = sqlx::query!(
        "SELECT code, name, currency FROM markets WHERE id = $1",
        run.market_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let of_main = shop.sharing_prices_with(&shop.main_code);
    let of_chosen = shop.sharing_prices_with(&chosen.code);
    let chosen = PriceMarket {
        price_market: chosen.name,
        currency: chosen.currency,
    };
    let price_markets = move |origin| match origin {
        Origin::Shopify => of_main.clone(),
        Origin::WooCommerce => of_chosen.clone(),
    };
    let parsed = tokio::task::spawn_blocking(move || file::read(&bytes, price_markets))
        .await
        .map_err(internal)?;
    let file = match parsed {
        Ok(f) => f,
        Err(e) => return imports::fail(db, tenant_id, run.id, &e.0).await,
    };
    let shopify = (file.origin == Some(Origin::Shopify)).then(|| shop.main_market.clone());
    let woocommerce = (file.origin == Some(Origin::WooCommerce)).then_some(chosen);
    if let Some(market) = shopify.as_ref().or(woocommerce.as_ref())
        && file.markets.iter().all(Vec::is_empty)
    {
        let detail = format!(
            "the market {} has no price list for the prices of this file; create one and check the file again",
            market.price_market
        );
        return imports::fail(db, tenant_id, run.id, &detail).await;
    }
    let mut report = DataImportReport {
        headers: file.headers.clone(),
        ignored: file.ignored.clone(),
        rows: u32::try_from(file.lines.len()).unwrap_or(u32::MAX),
        shopify,
        woocommerce,
        ..DataImportReport::default()
    };
    let unknown = |markets: &&Vec<String>| shop.price_lists_of(markets).next().is_none();
    report.ignored.extend(
        file.markets
            .iter()
            .filter(unknown)
            .map(|markets| file::price_header(markets)),
    );
    for (line, (col, code, detail)) in &file.problems {
        report.error(*line, Some(&file.header(*col)), code, detail.as_str());
    }
    let groups = resolve(&mut tx, &file, &mut report).await?;
    let mut pictures = known_pictures(&mut tx, &shop, &file).await?;
    tx.commit().await?;

    let import = Import {
        db,
        storage,
        fetch,
        tenant_id,
        shop,
        file,
    };
    if apply {
        return apply_groups(&import, run, &groups, &mut pictures, report).await;
    }
    analyze(&import, &groups, &pictures, &mut report).await?;
    let mut tx = tenant_tx(db, tenant_id).await?;
    imports::analyzed(&mut tx, run.id, &report).await?;
    tx.commit().await?;
    Ok(())
}

async fn analyze(
    import: &Import<'_>,
    groups: &[Group],
    pictures: &Pictures,
    report: &mut DataImportReport,
) -> Result<(), Error> {
    let (mut first, mut then) = (Vec::new(), Vec::new());
    for chunk in groups.chunks(CHUNK) {
        let items = chunk_items(import, chunk).await?;
        for group in chunk {
            let item = group.product.and_then(|id| items.get(&id));
            let known = (pictures, Downloads::Follow);
            let rows = diff(&import.shop, &import.file, group, item, known, report);
            if rows.is_empty() {
                continue;
            }
            if let Err(e) = check(import, group, &rows).await? {
                skip(report, &rows, &e);
                continue;
            }
            if group.product.is_none() {
                report.count("new_products", 1);
                if report.new_products.len() < PREVIEW_NEW {
                    report.new_products.push(NewProduct {
                        line: rows[0].line,
                        sku: rows[0].sku.clone(),
                        title: rows[0].title.clone(),
                    });
                }
            }
            for r in &rows {
                report.records += 1;
                if r.variant.is_none() {
                    report.new += 1;
                } else {
                    report.existing += 1;
                }
                report.count("price_changes", r.prices.len());
                report.count("stock_changes", usize::from(r.stock.is_some()));
                report.count("new_pictures", r.pictures.len());
                report.count("untracked", usize::from(r.untracked));
                let urgent = !r.prices.is_empty() || r.stock.is_some();
                let list = if urgent { &mut first } else { &mut then };
                if list.len() < PREVIEW_ROWS {
                    list.push(preview(&import.file, r));
                }
            }
        }
    }
    first.append(&mut then);
    first.truncate(PREVIEW_ROWS);
    report.changes = first;
    report.errors.sort_by_key(|e| e.line);
    let unchanged = report.rows - report.records - report.invalid_rows;
    report.count("unchanged", usize::try_from(unchanged).unwrap_or(0));
    Ok(())
}

async fn check(
    import: &Import<'_>,
    group: &Group,
    rows: &[RowDiff],
) -> Result<Result<(), Error>, Error> {
    if !rows.iter().any(RowDiff::saves_product) {
        return Ok(Ok(()));
    }
    let before = match group.product {
        Some(id) => {
            let mut tx = tenant_tx(import.db, import.tenant_id).await?;
            Some(products::get(&mut tx, id).await?)
        }
        None => None,
    };
    Ok(document(&import.shop, before.as_ref(), rows, &[], "new").map(|_| ()))
}

async fn download(
    import: &Import<'_>,
    actor: &str,
    rows: &[RowDiff],
    pictures: &mut Pictures,
    problems: &mut DataImportReport,
) -> Result<(), Error> {
    for (_, picture) in rows.iter().flat_map(|r| &r.pictures) {
        if pictures.contains_key(&picture.url) {
            continue;
        }
        let got = media::from_url(
            import.db,
            import.storage,
            import.fetch,
            (import.tenant_id, actor),
            PICTURE_SOURCE,
            &picture.url,
        )
        .await?;
        let got = match got {
            FromUrl::Known(id) | FromUrl::Downloaded(id) => Some(id),
            FromUrl::Refused(why) => {
                let field = import.file.header(Col::Images);
                let detail = format!("{}: {why}", picture.url);
                problems.error(picture.line, Some(&field), "image_failed", detail);
                None
            }
        };
        pictures.insert(picture.url.clone(), got);
    }
    Ok(())
}

fn skip(report: &mut DataImportReport, rows: &[RowDiff], e: &Error) {
    report.invalid_rows += u32::try_from(rows.len()).unwrap_or(0);
    report.push(RowError {
        line: rows.first().map_or(0, |r| r.line),
        field: None,
        code: e.code().to_owned(),
        detail: e.to_string(),
        rows: rows.iter().map(|r| r.line).take(20).collect(),
    });
}

async fn let_waiting_jobs_run(db: &PgPool) -> Result<(), Error> {
    let written = Instant::now();
    while written.elapsed() < LONGEST_TURN
        && queue::outbox_lag(db).await? >= written.elapsed().as_secs_f64()
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let dispatched = Instant::now();
    while dispatched.elapsed() < LONGEST_TURN
        && oldest_event_job(db).await? >= dispatched.elapsed().as_secs_f64()
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

async fn oldest_event_job(db: &PgPool) -> Result<f64, Error> {
    Ok(queue::stats(db)
        .await?
        .into_iter()
        .filter(|s| s.kind == queue::JOB_OF_EVERY_EVENT)
        .filter_map(|s| s.oldest_due_seconds)
        .fold(0.0, f64::max))
}

async fn apply_groups(
    import: &Import<'_>,
    run: &DataImport,
    groups: &[Group],
    pictures: &mut Pictures,
    mut report: DataImportReport,
) -> Result<(), Error> {
    let mut progress = DataImportProgress {
        total: run.report.as_ref().map_or(0, |r| r.records),
        ..run.progress.clone()
    };
    let mut next_turn = progress.done + ROWS_PER_TURN;
    for chunk in groups.chunks(CHUNK) {
        let items = chunk_items(import, chunk).await?;
        for group in chunk {
            if progress.done >= next_turn {
                let_waiting_jobs_run(import.db).await?;
                next_turn = progress.done + ROWS_PER_TURN;
            }
            let item = group.product.and_then(|id| items.get(&id));
            let quiet = &mut DataImportReport::default();
            let known = (&*pictures, Downloads::Follow);
            let rows = diff(&import.shop, &import.file, group, item, known, quiet);
            if rows.is_empty() && quiet.errors.is_empty() {
                continue;
            }
            let brings_pictures = rows.iter().any(|r| !r.pictures.is_empty());
            let refused = if brings_pictures {
                check(import, group, &rows).await?.err()
            } else {
                None
            };
            let mut problems = DataImportReport::default();
            if let Some(e) = refused {
                skip(quiet, &rows, &e);
                problems = std::mem::take(quiet);
            } else {
                let actor = &format!("import:{}", run.id);
                download(import, actor, &rows, pictures, &mut problems).await?;
                let done = &mut progress;
                apply_group(import, run.id, group, pictures, done, &mut problems).await?;
            }
            report.invalid_rows += problems.invalid_rows;
            report.truncated |= problems.truncated;
            for e in problems.errors {
                report.push(e);
            }
        }
    }
    progress.total = progress.done;
    report.errors.sort_by_key(|e| e.line);
    report.records = progress.done;
    report.new = progress.created;
    report.existing = progress.updated;
    report.counts.clear();
    let mut tx = tenant_tx(import.db, import.tenant_id).await?;
    imports::finish(&mut tx, run.id, &progress, Some(&report)).await?;
    tx.commit().await?;
    Ok(())
}

async fn apply_group(
    import: &Import<'_>,
    import_id: Uuid,
    group: &Group,
    pictures: &Pictures,
    progress: &mut DataImportProgress,
    problems: &mut DataImportReport,
) -> Result<(), Error> {
    let (shop, file) = (&import.shop, &import.file);
    let mut tx = tenant_tx(import.db, import.tenant_id).await?;
    let item = match group.product {
        Some(id) => {
            sqlx::query_scalar!("SELECT id FROM products WHERE id = $1 FOR UPDATE", id)
                .fetch_optional(&mut *tx)
                .await?;
            load(&mut tx, shop, &[id], file.stamp.as_deref())
                .await?
                .remove(&id)
        }
        None => None,
    };
    let known = (pictures, Downloads::Done);
    let rows = diff(shop, file, group, item.as_ref(), known, problems);
    if rows.is_empty() {
        return Ok(());
    }
    let stamp = file.stamp.as_deref();
    let address = file.lines[group.rows[0].index].get(Col::Handle);
    let held_back = match write(
        &mut tx,
        import_id,
        shop,
        stamp,
        (group.product, address),
        &rows,
    )
    .await
    {
        Ok(held_back) => held_back,
        Err(e @ (Error::Validation { .. } | Error::Conflict { .. } | Error::NotFound)) => {
            skip(problems, &rows, &e);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let mut after = progress.clone();
    let mut written = |key: &str, n: usize| {
        if n > 0 {
            *after.outcomes.entry(key.to_owned()).or_default() += u32::try_from(n).unwrap_or(0);
        }
    };
    written("new_products", usize::from(group.product.is_none()));
    written("over_plan", usize::from(held_back));
    written("price_changes", rows.iter().map(|r| r.prices.len()).sum());
    written(
        "stock_changes",
        rows.iter().filter(|r| r.stock.is_some()).count(),
    );
    written("new_pictures", rows.iter().map(|r| r.pictures.len()).sum());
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
    Ok(())
}

async fn write(
    tx: &mut TenantTx,
    import_id: Uuid,
    shop: &Shop,
    stamp: Option<&str>,
    (product, address): (Option<Uuid>, Option<&str>),
    rows: &[RowDiff],
) -> Result<bool, Error> {
    let mut held_back = false;
    let actor = &format!("import:{import_id}");
    let mut ids: HashMap<String, Uuid> = rows
        .iter()
        .filter_map(|r| Some((r.sku.clone(), r.variant?)))
        .collect();
    if rows.iter().any(RowDiff::saves_product) {
        let before = match product {
            Some(id) => Some(products::get(tx, id).await?),
            None => None,
        };
        let mut category_ids = Vec::new();
        for c in rows.iter().flat_map(RowDiff::document) {
            if c.col == Col::Categories {
                let added = c.new.strip_prefix(&c.old).unwrap_or(&c.new);
                for path in file::category_paths(added) {
                    category_ids.extend(category(tx, actor, &shop.locale, &path).await?);
                }
            }
        }
        let address = address.unwrap_or(rows.first().map_or("", |r| &r.title));
        let slug = free_slug(tx, false, &shop.locale, &slugify(address, 200)).await?;
        let mut input = document(shop, before.as_ref(), rows, &category_ids, &slug)?;
        let status = before.map(|p| p.status);
        pricing::intervals::lock(tx).await?;
        held_back = products::hold_back_without_room(tx, status, &mut input).await?;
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
        if r.untracked {
            let untracked = LevelSettings {
                track: false,
                allow_backorder: false,
            };
            inventory::update_settings(tx, actor, id_of(&r.sku)?, &untracked).await?;
        }
        if let Some(adjustment) = &r.stock {
            let reference = match stamp {
                Some(stamp) if adjustment.delta.is_some() => {
                    format!("{}{import_id}", movements_of_export(stamp))
                }
                _ => format!("csv:{import_id}"),
            };
            inventory::adjust(tx, actor, id_of(&r.sku)?, &reference, adjustment).await?;
        }
    }
    Ok(held_back)
}
