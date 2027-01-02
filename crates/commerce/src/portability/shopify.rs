use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::product_file::{Col, File, Line, Origin, Picture, Problem, picture_url, unguard};
use super::table::{self, FileError};
use crate::catalog::products::MAX_OPTIONS;
use crate::catalog::{MAX_HTML, ean_valid};
use crate::feeds::slugify;

const MAX_ALT: usize = 500;
const MAX_SKU: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Same(Col),
    Grams,
    Tracker,
    Quantity,
    Barcodes,
    GiftCard,
    Picture,
    PicturePosition,
    PictureAlt,
    VariantPicture,
    CompareAt,
    Taxable,
    Policy,
    Status,
    Published,
    SeoTitle,
    SeoDescription,
}

impl Source {
    /// Columns the product import leaves out and says so; a move of the whole shop reads them.
    fn only_moved(self) -> bool {
        matches!(
            self,
            Self::CompareAt
                | Self::Taxable
                | Self::Policy
                | Self::Status
                | Self::Published
                | Self::SeoTitle
                | Self::SeoDescription
        )
    }
}

const COLUMNS: &[(&[&str], Source)] = &[
    (&["handle", "url handle"], Source::Same(Col::Handle)),
    (&["title"], Source::Same(Col::Title)),
    (
        &["body (html)", "description"],
        Source::Same(Col::Description),
    ),
    (&["vendor"], Source::Same(Col::Brand)),
    (&["type"], Source::Same(Col::Categories)),
    (&["option1 name"], Source::Same(Col::OptionName(0))),
    (&["option1 value"], Source::Same(Col::OptionValue(0))),
    (&["option2 name"], Source::Same(Col::OptionName(1))),
    (&["option2 value"], Source::Same(Col::OptionValue(1))),
    (&["option3 name"], Source::Same(Col::OptionName(2))),
    (&["option3 value"], Source::Same(Col::OptionValue(2))),
    (&["variant sku", "sku"], Source::Same(Col::Sku)),
    (&["variant price", "price"], Source::Same(Col::Price(0))),
    (&["variant grams", "weight value (grams)"], Source::Grams),
    (
        &["variant inventory tracker", "inventory tracker"],
        Source::Tracker,
    ),
    (
        &["variant inventory qty", "inventory quantity"],
        Source::Quantity,
    ),
    (
        &["variant barcode", "variant barcodes", "barcode", "barcodes"],
        Source::Barcodes,
    ),
    (&["gift card"], Source::GiftCard),
    (&["image src", "product image url"], Source::Picture),
    (&["image position"], Source::PicturePosition),
    (&["image alt text"], Source::PictureAlt),
    (
        &["variant image", "variant image url"],
        Source::VariantPicture,
    ),
    (
        &["variant compare at price", "compare-at price"],
        Source::CompareAt,
    ),
    (&["variant taxable", "charge tax"], Source::Taxable),
    (
        &[
            "variant inventory policy",
            "continue selling when out of stock",
        ],
        Source::Policy,
    ),
    (&["status"], Source::Status),
    (
        &["published", "published on online store"],
        Source::Published,
    ),
    (&["seo title"], Source::SeoTitle),
    (&["seo description"], Source::SeoDescription),
];

pub(crate) fn is_export(headers: &[String]) -> bool {
    let has = |name: &str| headers.iter().any(|h| h.eq_ignore_ascii_case(name));
    (has("handle") || has("url handle")) && has("title") && has("option1 value")
}

pub(crate) struct Record {
    pub(crate) line: u64,
    pub(crate) too_long: bool,
    cells: HashMap<Source, String>,
}

impl Record {
    pub(crate) fn get(&self, source: Source) -> Option<&str> {
        self.cells.get(&source).map(String::as_str)
    }

    pub(crate) fn col(&self, col: Col) -> Option<&str> {
        self.get(Source::Same(col))
    }

    pub(crate) fn is_variant(&self) -> bool {
        [Col::Title, Col::OptionValue(0), Col::Sku, Col::Price(0)]
            .iter()
            .any(|c| self.col(*c).is_some())
    }

    fn variant_cells(&self, untracked: bool) -> BTreeMap<Col, Arc<str>> {
        let mut cells: BTreeMap<Col, Arc<str>> = self
            .cells
            .iter()
            .filter_map(|(source, v)| match source {
                Source::Same(col) => Some((*col, v.as_str().into())),
                _ => None,
            })
            .collect();
        if self
            .col(Col::OptionValue(0))
            .is_some_and(|v| v.eq_ignore_ascii_case("default title"))
        {
            cells.remove(&Col::OptionName(0));
            cells.remove(&Col::OptionValue(0));
        }
        if let Some(weight) = self.get(Source::Grams).and_then(grams) {
            cells.insert(Col::Weight, weight.into());
        }
        if let Some(gtin) = self.get(Source::Barcodes).and_then(gtin) {
            cells.insert(Col::Gtin, gtin.into());
        }
        if let Some(quantity) = self.get(Source::Quantity).filter(|_| !untracked) {
            let negative = quantity.parse::<i64>().is_ok_and(|n| n < 0);
            cells.insert(Col::Stock, if negative { "0" } else { quantity }.into());
        }
        cells
    }
}

fn grams(v: &str) -> Option<String> {
    match v.parse::<f64>() {
        Ok(g) if g.round() == 0.0 => None,
        Ok(g) => Some(format!("{:.0}", g.round())),
        Err(_) => Some(v.to_owned()),
    }
}

pub(crate) fn gtin(barcodes: &str) -> Option<String> {
    barcodes
        .split(';')
        .map(|code| code.rsplit(':').next().unwrap_or_default())
        .map(|code| code.replace(['-', ' ', '\''], ""))
        .find(|code| ean_valid(code))
}

pub(super) fn built_sku(handle: &str, cells: &BTreeMap<Col, Arc<str>>) -> String {
    let parts: Vec<&str> = std::iter::once(handle)
        .chain((0..MAX_OPTIONS).filter_map(|n| cells.get(&Col::OptionValue(n)).map(AsRef::as_ref)))
        .collect();
    let slugs: Vec<String> = parts.iter().map(|p| slugify(p, usize::MAX)).collect();
    let digest = hex::encode(Sha256::digest(parts.join("\n")));
    let short: String = slugs.join("_").chars().take(MAX_SKU - 9).collect();
    format!("{short}-{}", &digest[..8])
}

fn pictures(
    records: &[Record],
    variants: &[(&Record, Arc<str>)],
    problems: &mut Vec<(u64, Problem)>,
) -> Vec<Picture> {
    let mut listed: Vec<&Record> = records
        .iter()
        .filter(|r| r.get(Source::Picture).is_some())
        .collect();
    listed.sort_by_key(|r| {
        let position = r.get(Source::PicturePosition).map(str::parse::<u32>);
        position.and_then(Result::ok).unwrap_or(u32::MAX)
    });
    let of_variants = variants.iter().map(|(r, _)| (*r, Source::VariantPicture));
    let several = variants.iter().filter(|(v, _)| !v.too_long).count() > 1;
    let mut invalid = HashSet::new();
    let mut out = Vec::new();
    for (r, source) in listed
        .into_iter()
        .map(|r| (r, Source::Picture))
        .chain(of_variants)
    {
        let Some(url) = r.get(source) else {
            continue;
        };
        let url = match picture_url(url) {
            Ok(url) => url,
            Err(problem) => {
                if invalid.insert(url) {
                    problems.push((r.line, problem));
                }
                continue;
            }
        };
        let mut owners = variants
            .iter()
            .filter(|(v, _)| v.get(Source::VariantPicture) == Some(&url))
            .map(|(_, sku)| sku);
        let owner = owners.next().filter(|_| several);
        let alt = r
            .get(Source::PictureAlt)
            .filter(|_| source == Source::Picture);
        let words: Vec<&str> = alt.unwrap_or_default().split_whitespace().collect();
        out.push(Picture {
            line: r.line,
            of_variant_row: variants.iter().any(|(v, _)| v.line == r.line),
            sku: owner.filter(|_| owners.next().is_none()).cloned(),
            alt: words.join(" ").chars().take(MAX_ALT).collect(),
            url,
        });
    }
    out
}

fn lines(records: &[Record], has_tracker: bool, problems: &mut Vec<(u64, Problem)>) -> Vec<Line> {
    let handle = records.first().and_then(|r| r.col(Col::Handle));
    let mut rows: Vec<&Record> = records
        .iter()
        .filter(|r| r.is_variant() || r.too_long || handle.is_none())
        .collect();
    if rows.is_empty() {
        rows.extend(records.first());
    }
    let untracked = |r: &Record| has_tracker && r.get(Source::Tracker).is_none();
    let mut cells: Vec<_> = rows.iter().map(|r| r.variant_cells(untracked(r))).collect();
    let mut shared: BTreeMap<Col, Arc<str>> = BTreeMap::new();
    for (col, v) in cells
        .iter()
        .flatten()
        .filter(|(col, _)| col.is_of_product())
    {
        shared.entry(*col).or_insert_with(|| v.clone());
    }
    for row in &mut cells {
        for (col, v) in &shared {
            row.entry(*col).or_insert_with(|| v.clone());
        }
        if let Some(handle) = handle
            && !row.contains_key(&Col::Sku)
        {
            row.insert(Col::Sku, built_sku(handle, row).into());
        }
    }
    let skus = cells
        .iter()
        .map(|c| c.get(&Col::Sku).cloned().unwrap_or_default());
    let variants: Vec<(&Record, Arc<str>)> = rows.iter().copied().zip(skus).collect();
    let pictures: Arc<[Picture]> = pictures(records, &variants, problems).into();
    let gift_card = records.iter().any(|r| {
        r.get(Source::GiftCard)
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    });
    rows.iter()
        .zip(cells)
        .map(|(r, cells)| Line {
            line: r.line,
            refused: if r.too_long {
                Some(Line::too_long())
            } else if handle.is_none() {
                Some((Some(Col::Handle), "missing", "a row needs a handle".into()))
            } else if gift_card {
                Some((None, "gift_card", "gift cards are not imported".into()))
            } else {
                None
            },
            cells,
            untracked: untracked(r),
            pictures: pictures.clone(),
        })
        .collect()
}

/// The rows of a file by product, in the order of the file.
pub(crate) struct Products {
    sources: Vec<Option<Source>>,
    filled: Vec<bool>,
    pub(crate) rows: Vec<Vec<Record>>,
}

impl Products {
    pub(crate) fn has(&self, source: Source) -> bool {
        self.sources.contains(&Some(source))
    }
}

pub(crate) fn products(
    reader: csv::Reader<&[u8]>,
    headers: &[String],
) -> Result<Products, FileError> {
    let sources: Vec<Option<Source>> = headers
        .iter()
        .map(|h| {
            let known = |names: &[&str]| names.iter().any(|n| h.eq_ignore_ascii_case(n));
            COLUMNS.iter().find(|(names, _)| known(names)).map(|c| c.1)
        })
        .collect();
    let mut filled = vec![false; headers.len()];
    let mut products: Vec<Vec<Record>> = Vec::new();
    let mut by_handle: HashMap<String, usize> = HashMap::new();
    table::each_row(reader, MAX_HTML, |position, record| {
        let mut cells = HashMap::new();
        for (i, raw) in record.iter().enumerate().take(headers.len()) {
            let v = unguard(raw.trim());
            if !v.is_empty() {
                filled[i] = true;
                if let Some(source) = sources[i] {
                    cells.insert(source, v.replace("\r\n", "\n"));
                }
            }
        }
        let record = Record {
            line: position.record() + 1,
            too_long: Line::is_too_long(record, headers.len()),
            cells,
        };
        let handle = record.col(Col::Handle).unwrap_or_default().to_owned();
        let at = *by_handle.entry(handle).or_insert_with(|| {
            products.push(Vec::new());
            products.len() - 1
        });
        products[at].push(record);
    })?;
    Ok(Products {
        sources,
        filled,
        rows: products,
    })
}

pub(super) fn read(
    reader: csv::Reader<&[u8]>,
    headers: Vec<String>,
    price_markets: &[String],
) -> Result<File, FileError> {
    let products = products(reader, &headers)?;
    let has_tracker = products.has(Source::Tracker);
    let mut problems = Vec::new();
    let mut lines: Vec<Line> = products
        .rows
        .iter()
        .flat_map(|records| lines(records, has_tracker, &mut problems))
        .collect();
    lines.sort_by_key(|l| l.line);
    let ignored = headers
        .iter()
        .zip(products.sources.iter().zip(products.filled))
        .filter(|(h, (source, filled))| {
            source.is_none_or(Source::only_moved) && *filled && !h.is_empty()
        })
        .map(|(h, _)| h.clone())
        .collect();
    Ok(File {
        headers,
        ignored,
        markets: vec![price_markets.to_vec()],
        stamp: None,
        origin: Some(Origin::Shopify),
        problems,
        lines,
    })
}
