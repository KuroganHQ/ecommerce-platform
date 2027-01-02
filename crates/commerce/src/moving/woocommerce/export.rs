use std::collections::HashMap;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use super::product::{Choice, Listed, Row, stock, variants};
use super::wxr::{self, Published};
use super::{filled, note, plain};
use crate::invoicing::prague;
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    At, CategoryRef, Data, Note, Picture, Product, Record, SourceId, Tracking, Vat, Visibility,
};
use crate::portability::product_file::category_paths;
use crate::portability::table::{self, FileError};
use crate::portability::woocommerce::{self as csv, Source};

const MAX_RECORDS: usize = 200;
const MAX_COLUMNS: usize = 500;

/// What the product CSV leaves out and the merchant has to say.
pub struct About<'a> {
    pub locale: &'a str,
    pub currency: &'a str,
    /// WooCommerce > Settings > Tax > "Prices entered with tax".
    pub prices_with_vat: bool,
    pub now: At,
}

/// The files of the admin: the product CSV and the WordPress export.
pub struct Export {
    products: Option<Vec<Result<Record, Note>>>,
    content: Option<wxr::Content>,
}

impl Export {
    pub fn open(
        products: Option<&[u8]>,
        content: Option<&[u8]>,
        about: &About<'_>,
    ) -> Result<Self, ReadError> {
        let content = content
            .map(|bytes| wxr::read(bytes, about.locale))
            .transpose()?;
        let none = HashMap::new();
        let published = content.as_ref().map_or(&none, |c| &c.products);
        let products = products
            .map(|bytes| read(bytes, published, about))
            .transpose()?;
        Ok(Self { products, content })
    }
}

impl Reader for Export {
    fn parts(&self) -> Vec<Part> {
        let products = self.products.is_some().then_some(Part::Products);
        let content = self.content.is_some().then_some([Part::Pages, Part::Menus]);
        products
            .into_iter()
            .chain(content.into_iter().flatten())
            .collect()
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let content = self.content.as_ref();
        let all = match cursor.part {
            Part::Products => self.products.as_deref(),
            Part::Pages => content.map(|c| c.pages.as_slice()),
            Part::Menus => content.map(|c| c.menus.as_slice()),
            _ => None,
        };
        let all = all.unwrap_or_default();
        let done: usize = cursor
            .after
            .as_ref()
            .and_then(|a| a.parse().ok())
            .unwrap_or(0);
        let mut batch = Batch {
            total: Some(all.len() as u64),
            next: (done + MAX_RECORDS < all.len()).then(|| (done + MAX_RECORDS).to_string()),
            ..Batch::default()
        };
        for one in all.iter().skip(done).take(MAX_RECORDS) {
            match one {
                Ok(record) => batch.records.push(record.clone()),
                Err(note) => batch.skipped.push(note.clone()),
            }
        }
        Ok(batch)
    }
}

fn unreadable(e: FileError) -> ReadError {
    ReadError::Invalid(note("unreadable_file", Some(&e.0), ""))
}

fn read(
    bytes: &[u8],
    published: &HashMap<SourceId, Published>,
    about: &About<'_>,
) -> Result<Vec<Result<Record, Note>>, ReadError> {
    let (reader, headers) = table::open(bytes, MAX_COLUMNS, true).map_err(unreadable)?;
    if !csv::is_export(&headers) {
        let code = if csv::is_in_another_language(bytes, &headers) {
            "file_in_another_language"
        } else {
            "not_product_export"
        };
        return Err(ReadError::Invalid(note(code, None, "")));
    }
    let rows = csv::rows(reader, &headers, |_| true).map_err(unreadable)?;
    let grams_per_unit = rows
        .grams_per_unit
        .and_then(|g| Decimal::parse(&g.to_string()));
    let mut variations: HashMap<String, Vec<&csv::Record>> = HashMap::new();
    for row in rows.records.iter().filter(|r| kind(r) == "variation") {
        let parent = row.get(Source::Parent).unwrap_or_default();
        variations.entry(parent.to_owned()).or_default().push(row);
    }
    let mut out = Vec::new();
    for row in &rows.records {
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
        out.push(product(
            row,
            kind,
            children,
            grams_per_unit,
            published,
            about,
        ));
    }
    let mut lost: Vec<&csv::Record> = variations.into_values().flatten().collect();
    lost.sort_by_key(|r| r.line);
    out.extend(lost.into_iter().map(|row| {
        let name = row.get(Source::Name).unwrap_or_default();
        Err(note("missing_parent", row.get(Source::Parent), name))
    }));
    Ok(out)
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
    grams_per_unit: Option<Decimal>,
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
    let vat = if about.prices_with_vat || !is_taxed {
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
            .and_then(|w| w.times(grams_per_unit?)),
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
    grams_per_unit: Option<Decimal>,
    published: &HashMap<SourceId, Published>,
    about: &About<'_>,
) -> Result<Record, Note> {
    let name = plain(row.get(Source::Name).unwrap_or_default());
    let source = row.get(Source::Id).or(row.get(Source::Sku));
    let source = source.ok_or_else(|| note("no_id", None, &name))?.to_owned();
    if kind != "simple" && kind != "variable" {
        return Err(note("unsupported_type", Some(kind), &name));
    }
    let mut notes = Vec::new();
    if row
        .get(Source::Type)
        .is_some_and(|t| t.contains("downloadable"))
    {
        notes.push(note("downloadable", None, &name));
    }
    let (off, on): (Vec<&csv::Record>, Vec<&csv::Record>) = children
        .into_iter()
        .partition(|r| r.get(Source::Published) == Some("0"));
    for variation in off {
        let which = variation.get(Source::Sku).or(variation.get(Source::Id));
        notes.push(note("disabled_variant", which, &name));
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
        let only = sellable(row, row, Vec::new(), grams_per_unit, about);
        only.into_iter().collect()
    } else {
        on.iter()
            .filter_map(|r| {
                let values = options.iter().map(|option| r.attribute(option)).collect();
                sellable(r, row, values, grams_per_unit, about)
            })
            .collect()
    };
    if rows.is_empty() {
        return Err(note("no_variants", None, &name));
    }
    let class = |r: &&csv::Record| r.get(Source::TaxClass).is_some_and(|c| c != "parent");
    if !about.prices_with_vat && std::iter::once(&row).chain(&on).any(class) {
        notes.push(note("unknown_vat_rate", row.get(Source::TaxClass), &name));
    }
    let mut pictures = pictures(row);
    let variants = variants(&choices, rows, &mut pictures, &mut notes, &name);
    let old = published.get(&source);
    let mut words = super::text(about.locale, &name, old.and_then(|p| p.slug.clone()));
    words.html = row.get(Source::Description).map(csv::description);
    words.brief = row.get(Source::ShortDescription).map(csv::description);
    let is_public = row.get(Source::Published).is_none_or(|p| p == "1");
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
