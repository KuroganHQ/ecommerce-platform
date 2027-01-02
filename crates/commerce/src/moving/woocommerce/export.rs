use std::collections::{BTreeMap, HashMap};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::storage::Storage;
use uuid::Uuid;

use super::product::{Choice, Listed, Row, stock, variants};
use super::wxr::{self, Published};
use super::{filled, plain};
use crate::invoicing::prague;
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    At, CategoryRef, Data, Note, Picture, Product, Record, SourceId, Tracking, Vat, Visibility,
};
use crate::moving::source::{Defaults, FileKind};
use crate::moving::stage;
use crate::moving::tabular::{MoveFile, Stored, Table, note};
use crate::portability::product_file::category_paths;
use crate::portability::woocommerce::{self as csv, Source};

const MAX_RECORDS: usize = 300;
const PRODUCTS: &str = "products";
const CONTENT: &str = "content";

pub const FILES: &[FileKind] = &[
    FileKind {
        name: PRODUCTS,
        part: Part::Products,
        xml: false,
        columns: csv::MOVE_COLUMNS,
    },
    FileKind {
        name: CONTENT,
        part: Part::Pages,
        xml: true,
        columns: &[],
    },
];

pub struct Files {
    pub storage: Storage,
    pub tenant: Uuid,
    pub id: Uuid,
    pub files: BTreeMap<String, MoveFile>,
    /// WooCommerce > Settings > Tax > "Prices entered with tax" is off.
    pub prices_without_vat: bool,
    pub defaults: Defaults,
}

impl Files {
    fn file(&self, kind: &str) -> Option<&MoveFile> {
        self.files.get(kind).filter(|f| f.checked)
    }

    fn key(&self, kind: &str) -> Path {
        stage::file_key(self.tenant, self.id, kind)
    }

    async fn content(&self) -> Result<Option<wxr::Content>, ReadError> {
        if self.file(CONTENT).is_none() {
            return Ok(None);
        }
        let stored = self.storage.private.get(&self.key(CONTENT)).await;
        let stored = stored.map_err(platform::Error::from)?;
        let bytes = stored.bytes().await.map_err(platform::Error::from)?;
        wxr::read(&bytes, &self.defaults.locale).map(Some)
    }

    async fn products(&self) -> Result<Vec<Result<Record, Note>>, ReadError> {
        let Some(file) = self.file(PRODUCTS) else {
            return Ok(Vec::new());
        };
        let published = match self.content().await {
            Ok(content) => content.map(|c| c.products).unwrap_or_default(),
            Err(ReadError::Invalid(_)) => HashMap::new(),
            Err(e) => return Err(e),
        };
        let stored = Stored {
            storage: &self.storage,
            key: self.key(PRODUCTS),
            file,
        };
        let table = Table { file };
        let columns: Vec<(Source, &str)> = file
            .headers
            .iter()
            .filter_map(|header| {
                let by_hand = file.columns.iter().find(|(_, chosen)| *chosen == header);
                let by_hand = by_hand.and_then(|(field, _)| csv::source(field));
                Some((by_hand.or_else(|| csv::source(header))?, header.as_str()))
            })
            .collect();
        let rows = stored.all().await?;
        let rows: Vec<csv::Record> = rows
            .iter()
            .map(|row| {
                let cells = columns
                    .iter()
                    .filter_map(|(source, header)| Some((*source, table.cell(row, header)?)));
                csv::Record::new(row.line, cells)
            })
            .collect();
        let grams_per_unit = file.headers.iter().find_map(|h| csv::grams_per_unit(h));
        let about = About {
            locale: &self.defaults.locale,
            currency: &self.defaults.currency,
            prices_without_vat: self.prices_without_vat,
            now: self.defaults.now,
            grams_per_unit: grams_per_unit.and_then(|g| Decimal::parse(&g.to_string())),
            published: &published,
        };
        Ok(all_products(&rows, &about))
    }
}

impl Reader for Files {
    fn parts(&self) -> Vec<Part> {
        let has_content = self.file(CONTENT).is_some();
        [
            (Part::Categories, has_content),
            (Part::Products, self.file(PRODUCTS).is_some()),
            (Part::Pages, has_content),
            (Part::Menus, has_content),
        ]
        .into_iter()
        .filter_map(|(part, is_here)| is_here.then_some(part))
        .collect()
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let content = async || Ok::<_, ReadError>(self.content().await?.unwrap_or_default());
        let all = match cursor.part {
            Part::Categories => content().await?.categories,
            Part::Products => self.products().await?,
            Part::Pages => content().await?.pages,
            Part::Menus => content().await?.menus,
            _ => Vec::new(),
        };
        let done: usize = cursor
            .after
            .as_ref()
            .and_then(|a| a.parse().ok())
            .unwrap_or(0);
        let to = done + MAX_RECORDS;
        let mut batch = Batch {
            total: Some(all.len() as u64),
            next: (to < all.len()).then(|| to.to_string()),
            ..Batch::default()
        };
        for one in all.into_iter().skip(done).take(MAX_RECORDS) {
            match one {
                Ok(record) => batch.records.push(record),
                Err(note) => batch.skipped.push(note),
            }
        }
        Ok(batch)
    }
}

struct About<'a> {
    locale: &'a str,
    currency: &'a str,
    prices_without_vat: bool,
    now: At,
    grams_per_unit: Option<Decimal>,
    published: &'a HashMap<SourceId, Published>,
}

fn all_products(rows: &[csv::Record], about: &About<'_>) -> Vec<Result<Record, Note>> {
    let mut variations: HashMap<String, Vec<&csv::Record>> = HashMap::new();
    for row in rows.iter().filter(|r| kind(r) == "variation") {
        let parent = row.get(Source::Parent).unwrap_or_default();
        variations.entry(parent.to_owned()).or_default().push(row);
    }
    let mut out = Vec::new();
    for row in rows {
        let kind = kind(row);
        if kind == "variation" {
            continue;
        }
        let by_id = row.get(Source::Id).map(|id| format!("id:{id}"));
        let references = [row.get(Source::Sku).map(str::to_owned), by_id];
        let children: Vec<&csv::Record> = if kind == "variable" {
            let of = references.iter().flatten();
            of.filter_map(|r| variations.remove(r)).flatten().collect()
        } else {
            Vec::new()
        };
        out.push(product(row, kind, children, about));
    }
    let mut lost: Vec<&csv::Record> = variations.into_values().flatten().collect();
    lost.sort_by_key(|r| r.line);
    out.extend(lost.into_iter().map(|row| {
        let name = row.get(Source::Name).unwrap_or_default();
        Err(note("row_incomplete", name))
    }));
    out
}

/// `simple, downloadable, virtual` is a simple product.
fn kind(row: &csv::Record) -> &str {
    let all = row.get(Source::Type).unwrap_or_default();
    all.split(',').next().unwrap_or_default().trim()
}

fn amount(row: &csv::Record, source: Source) -> Option<Decimal> {
    row.get(source).and_then(Decimal::parse_comma)
}

/// The file writes the shop's wall clock without a zone; ours is the Czech and Slovak one. A day
/// alone ends at its last second.
fn moment(row: &csv::Record, source: Source) -> Option<At> {
    let s = row.get(source)?;
    let time = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            let last = NaiveTime::from_hms_opt(23, 59, 59)?;
            let time = if source == Source::SaleEnds {
                last
            } else {
                NaiveTime::MIN
            };
            Some(
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .ok()?
                    .and_time(time),
            )
        });
    time.map(prague::from_local)
}

fn sellable(
    row: &csv::Record,
    product: &csv::Record,
    values: Vec<Option<String>>,
    about: &About<'_>,
) -> Option<Row> {
    let is_variation = kind(row) == "variation";
    let quantity = |r: &csv::Record| amount(r, Source::Stock);
    let counted = match row.get(Source::Stock) {
        Some("parent") => Some(quantity(product).map_or(Tracking::Unknown, Tracking::Shared)),
        Some(_) => Some(quantity(row).map_or(Tracking::Unknown, Tracking::Tracked)),
        None if is_variation => quantity(product).map(Tracking::Shared),
        None => None,
    };
    let known = counted.is_some() || row.get(Source::InStock).is_some();
    let sold = row.get(Source::InStock) != Some("0");
    let backorders = row.get(Source::Backorders);
    let sell_when_out = matches!(backorders, Some("1" | "notify"));
    let is_taxed = row.get(Source::TaxStatus).is_none_or(|s| s == "taxable");
    let vat = if !about.prices_without_vat || !is_taxed {
        Vat::Included
    } else {
        Vat::Excluded(None)
    };
    let listed = Listed {
        regular: amount(row, Source::RegularPrice),
        sale: amount(row, Source::SalePrice),
        sale_starts: moment(row, Source::SaleStarts),
        sale_ends: moment(row, Source::SaleEnds),
    };
    let weight = amount(row, Source::Weight).or_else(|| amount(product, Source::Weight));
    let picture = row.pictures().into_iter().next();
    Some(Row {
        id: row.get(Source::Id).or(row.get(Source::Sku))?.to_owned(),
        sku: row.get(Source::Sku).map(str::to_owned),
        ean: row.get(Source::Gtin).map(str::to_owned),
        values,
        grams: weight
            .filter(|w| !w.is_zero())
            .and_then(|w| w.times(about.grams_per_unit?)),
        price: listed.price(about.currency, vat, about.now),
        stock: known.then(|| stock(counted, sold, sell_when_out && counted.is_some())),
        picture: picture
            .filter(|_| is_variation)
            .map(|url| Picture { url, alt: None }),
    })
}

fn pictures(row: &csv::Record) -> Vec<Picture> {
    const BAR: &str = "\u{0}";
    let alts = row.get(Source::ImageTexts).unwrap_or_default();
    let alts = alts.replace("\\|", BAR);
    let mut alts = alts.split('|').map(|alt| filled(&alt.replace(BAR, "|")));
    let mut out: Vec<Picture> = Vec::new();
    for url in row.pictures() {
        let alt = alts.next().flatten();
        if !out.iter().any(|p| p.url == url) {
            out.push(Picture { url, alt });
        }
    }
    out
}

fn product(
    row: &csv::Record,
    kind: &str,
    children: Vec<&csv::Record>,
    about: &About<'_>,
) -> Result<Record, Note> {
    let name = plain(row.get(Source::Name).unwrap_or_default());
    let source = row.get(Source::Id).or(row.get(Source::Sku));
    let source = source
        .ok_or_else(|| note("row_incomplete", name.as_str()))?
        .to_owned();
    if kind != "simple" && kind != "variable" {
        return Err(note("product_kind_unknown", name));
    }
    let mut notes = Vec::new();
    if row
        .get(Source::Type)
        .is_some_and(|t| t.contains("downloadable"))
    {
        notes.push(note("downloadable", name.as_str()));
    }
    let (off, on): (Vec<&csv::Record>, Vec<&csv::Record>) = children
        .into_iter()
        .partition(|r| r.get(Source::Published) == Some("0"));
    for variation in off {
        let which = variation.get(Source::Sku).or(variation.get(Source::Id));
        notes.push(note(
            "variant_hidden",
            format!("{name}: {}", which.unwrap_or_default()),
        ));
    }
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let mut options: Vec<&str> = Vec::new();
    for (_, option) in on.iter().flat_map(|r| r.attributes()) {
        if !options.iter().any(|known| same(known, option)) {
            options.push(option);
        }
    }
    let choices: Vec<Choice> = options
        .iter()
        .map(|option| Choice {
            name: (*option).to_owned(),
            values: row.attribute_values(option),
        })
        .collect();
    let parameters = row
        .attributes()
        .into_iter()
        .filter(|(n, name)| {
            let is_option = options.iter().any(|option| same(option, name));
            !is_option && row.get(Source::AttributeVisible(*n)) != Some("0")
        })
        .map(|(_, name)| (name.to_owned(), row.attribute_values(name).join(", ")))
        .filter(|(_, value)| !value.is_empty())
        .collect();
    let rows: Vec<Row> = if kind == "simple" {
        let only = sellable(row, row, Vec::new(), about);
        only.into_iter().collect()
    } else {
        on.iter()
            .filter_map(|r| {
                let values = options.iter().map(|option| r.attribute(option)).collect();
                sellable(r, row, values, about)
            })
            .collect()
    };
    if rows.is_empty() {
        return Err(note("nothing_to_sell", name));
    }
    let class = |r: &&csv::Record| r.get(Source::TaxClass).is_some_and(|c| c != "parent");
    if about.prices_without_vat && std::iter::once(&row).chain(&on).any(class) {
        notes.push(note("vat_rate_unknown", name.as_str()));
    }
    let mut pictures = pictures(row);
    let variants = variants(&choices, rows, &mut pictures, &mut notes, &name);
    let old = about.published.get(&source);
    let mut words = super::text(about.locale, &name, old.and_then(|p| p.slug.clone()));
    words.html = row.get(Source::Description).map(csv::description);
    words.brief = row.get(Source::ShortDescription).map(csv::description);
    let is_public = row.get(Source::Published).is_none_or(|p| p == "1");
    let taxed = |r: &&csv::Record| r.get(Source::TaxStatus).is_none_or(|s| s == "taxable");
    if !about.prices_without_vat && std::iter::once(&row).chain(&on).any(taxed) {
        notes.push(note("vat_assumed", name.as_str()));
    }
    if is_public && old.and_then(|p| p.link.as_ref()).is_none() {
        notes.push(note("product_address_unknown", name.as_str()));
    }
    let hidden = row.get(Source::Visibility) == Some("hidden");
    let paths = row
        .get(Source::Categories)
        .map(csv::list)
        .unwrap_or_default();
    let brands = row.get(Source::Brands).map(csv::list).unwrap_or_default();
    Ok(Record {
        id: source,
        old_urls: old.and_then(|p| p.link.clone()).into_iter().collect(),
        notes,
        data: Data::Product(Product {
            texts: vec![words],
            brand: brands.into_iter().next(),
            visibility: if is_public && !hidden {
                Visibility::Public
            } else {
                Visibility::Hidden
            },
            categories: paths
                .iter()
                .flat_map(|path| category_paths(&path.replace('|', "/")))
                .map(CategoryRef::Path)
                .collect(),
            parameters,
            options: choices.into_iter().map(|c| c.name).collect(),
            pictures,
            variants,
        }),
    })
}
