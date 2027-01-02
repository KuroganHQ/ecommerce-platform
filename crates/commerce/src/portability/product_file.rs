use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use utoipa::ToSchema;

use super::table::{self, FileError};
use super::{shopify, woocommerce};
use crate::catalog::products::MAX_OPTIONS;

const MAX_COLUMNS: usize = 500;
const MAX_CELL: usize = crate::catalog::MAX_HTML;
/// Excel cuts longer cells when it opens a file.
pub const EXCEL_CELL: usize = 32_767;
const MAX_URL: usize = 2000;
const STOCK_EXPORTED: &str = "stock_exported_";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Col {
    ProductId,
    VariantId,
    Title,
    Status,
    Brand,
    Description,
    Categories,
    SizeGuide,
    OptionName(usize),
    OptionValue(usize),
    Sku,
    Gtin,
    Weight,
    Price(usize),
    Stock,
    StockExported,
    Images,
    Handle,
}

impl Col {
    pub fn header(self) -> String {
        match self {
            Self::ProductId => "product_id".into(),
            Self::VariantId => "variant_id".into(),
            Self::Title => "title".into(),
            Self::Status => "status".into(),
            Self::Brand => "brand".into(),
            Self::Description => "description".into(),
            Self::Categories => "categories".into(),
            Self::SizeGuide => "size_guide".into(),
            Self::OptionName(n) => format!("option{}_name", n + 1),
            Self::OptionValue(n) => format!("option{}_value", n + 1),
            Self::Sku => "sku".into(),
            Self::Gtin => "gtin".into(),
            Self::Weight => "weight_g".into(),
            Self::Price(_) => "price".into(),
            Self::Stock => "stock".into(),
            Self::StockExported => "stock_exported".into(),
            Self::Images => "images".into(),
            Self::Handle => "handle".into(),
        }
    }

    fn fixed() -> impl Iterator<Item = Self> {
        [
            Self::ProductId,
            Self::VariantId,
            Self::Title,
            Self::Status,
            Self::Brand,
            Self::Description,
            Self::Categories,
            Self::SizeGuide,
            Self::Sku,
            Self::Gtin,
            Self::Weight,
            Self::Stock,
            Self::Images,
        ]
        .into_iter()
        .chain((0..MAX_OPTIONS).flat_map(|n| [Self::OptionName(n), Self::OptionValue(n)]))
    }

    pub fn compared() -> impl Iterator<Item = Self> {
        let other = [Self::ProductId, Self::VariantId, Self::Stock, Self::Images];
        Self::fixed().filter(move |c| !other.contains(c))
    }

    pub fn is_of_product(self) -> bool {
        matches!(
            self,
            Self::Title
                | Self::Status
                | Self::Brand
                | Self::Description
                | Self::Categories
                | Self::SizeGuide
                | Self::OptionName(_)
                | Self::Images
                | Self::Handle
        )
    }

    fn is_text(self) -> bool {
        matches!(
            self,
            Self::Title
                | Self::Brand
                | Self::Description
                | Self::Categories
                | Self::OptionName(_)
                | Self::OptionValue(_)
                | Self::Sku
                | Self::Gtin
        )
    }
}

pub fn price_header(markets: &[String]) -> String {
    format!("price_{}", markets.join("+"))
}

pub fn stock_exported_header(stamp: &str) -> String {
    format!("{STOCK_EXPORTED}{stamp}")
}

/// How the spreadsheet of the merchant's region reads a CSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CsvFormat {
    /// `;` between cells, decimal comma (Czech and Slovak Excel).
    Semicolon,
    /// `,` between cells, decimal point (English Excel).
    Comma,
}

impl CsvFormat {
    pub fn delimiter(self) -> u8 {
        match self {
            Self::Semicolon => b';',
            Self::Comma => b',',
        }
    }

    pub fn amount(self, minor: i64) -> String {
        let point = match self {
            Self::Semicolon => ',',
            Self::Comma => '.',
        };
        let sign = if minor < 0 { "-" } else { "" };
        let minor = minor.unsigned_abs();
        format!("{sign}{}{point}{:02}", minor / 100, minor % 100)
    }
}

pub(crate) fn csv_writer(format: CsvFormat) -> csv::Writer<Vec<u8>> {
    csv::WriterBuilder::new()
        .delimiter(format.delimiter())
        .terminator(csv::Terminator::CRLF)
        .from_writer("\u{feff}".as_bytes().to_vec())
}

/// A spreadsheet would run `v` as a formula, or read it as a number or a date and store
/// something else (`0012`, `10-12`, `MAR1`, a GTIN).
fn rewritten(v: &str) -> bool {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    if v.starts_with(['=', '+', '-', '@', '\t', '\r', '\'']) {
        return true;
    }
    let letters: String = v
        .chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    v.len() <= 40
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || " .,:/-+%\u{a0}".contains(c))
        && (matches!(letters.as_str(), "" | "e" | "am" | "pm")
            || MONTHS.iter().any(|m| letters.starts_with(m)))
}

/// The cell for a text: a `'` keeps a spreadsheet from touching it.
pub(crate) fn guard(v: &str) -> String {
    if rewritten(v) {
        format!("'{v}")
    } else {
        v.to_owned()
    }
}

pub(crate) fn unguard(v: &str) -> &str {
    match v.strip_prefix('\'') {
        Some(rest) if rewritten(rest) => rest,
        _ => v,
    }
}

pub fn cell(col: Col, v: &str) -> String {
    if col.is_text() {
        guard(v)
    } else {
        v.to_owned()
    }
}

pub type Problem = (Col, &'static str, String);

#[derive(Debug, Clone)]
pub struct Picture {
    pub line: u64,
    pub of_variant_row: bool,
    pub url: String,
    pub alt: String,
    pub sku: Option<Arc<str>>,
}

pub(super) fn picture_url(v: &str) -> Result<String, Problem> {
    let valid = v.len() <= MAX_URL
        && reqwest::Url::parse(v).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if valid {
        Ok(v.to_owned())
    } else {
        let start = v.chars().take(200).collect();
        Err((Col::Images, "invalid_image", start))
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    pub line: u64,
    pub refused: Option<(Option<Col>, &'static str, String)>,
    pub(super) cells: BTreeMap<Col, Arc<str>>,
    pub untracked: bool,
    pub pictures: Arc<[Picture]>,
}

impl Line {
    pub fn get(&self, col: Col) -> Option<&str> {
        self.cells.get(&col).map(AsRef::as_ref)
    }

    pub(super) fn is_too_long(record: &csv::StringRecord, columns: usize) -> bool {
        record.iter().skip(columns).any(|c| !c.trim().is_empty())
    }

    pub(super) fn too_long() -> (Option<Col>, &'static str, String) {
        let detail = "the row has more cells than the header";
        (None, "malformed_row", detail.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Shopify,
    WooCommerce,
}

#[derive(Debug)]
pub struct File {
    pub headers: Vec<String>,
    pub ignored: Vec<String>,
    pub markets: Vec<Vec<String>>,
    pub stamp: Option<String>,
    pub origin: Option<Origin>,
    pub problems: Vec<(u64, Problem)>,
    pub lines: Vec<Line>,
}

impl File {
    pub fn header(&self, col: Col) -> String {
        match col {
            Col::Price(n) => price_header(&self.markets[n]),
            col => col.header(),
        }
    }
}

pub fn read(
    bytes: &[u8],
    price_markets: impl Fn(Origin) -> Vec<String>,
) -> Result<File, FileError> {
    let (reader, headers) = table::open(bytes, MAX_COLUMNS, true)?;
    if shopify::is_export(&headers) {
        return shopify::read(reader, headers, &price_markets(Origin::Shopify));
    }
    if woocommerce::is_export(&headers) {
        return woocommerce::read(reader, headers, &price_markets(Origin::WooCommerce));
    }
    let mut columns: Vec<(usize, Col)> = Vec::new();
    let (mut ignored, mut markets, mut stamp) = (Vec::new(), Vec::new(), None);
    for (i, header) in headers.iter().enumerate() {
        let name = header.to_ascii_lowercase();
        let col = if let Some(col) = Col::fixed().find(|c| c.header() == name) {
            col
        } else if let Some(codes) = name.strip_prefix("price_") {
            markets.push(codes.split('+').map(|c| c.trim().to_owned()).collect());
            Col::Price(markets.len() - 1)
        } else if let Some(s) = name.strip_prefix(STOCK_EXPORTED)
            && stamp.is_none()
            && (1..=40).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            stamp = Some(s.to_owned());
            Col::StockExported
        } else {
            if !header.is_empty() {
                ignored.push(header.clone());
            }
            continue;
        };
        columns.push((i, col));
    }
    if !columns
        .iter()
        .any(|(_, c)| matches!(c, Col::Sku | Col::VariantId))
    {
        let detail = if woocommerce::is_in_another_language(bytes, &headers) {
            "the columns of this WooCommerce file are in a language we do not know; switch your WordPress profile to English, Czech or Slovak and export the products again with all columns"
        } else {
            "the file has no column named sku or variant_id"
        };
        return Err(FileError(detail.into()));
    }
    let (mut lines, mut problems) = (Vec::new(), Vec::new());
    table::each_row(reader, MAX_CELL, |position, record| {
        let line = position.record() + 1;
        let cells: BTreeMap<Col, Arc<str>> = columns
            .iter()
            .filter_map(|(i, col)| {
                let raw = record.get(*i)?.trim();
                let v = if col.is_text() { unguard(raw) } else { raw };
                (!v.is_empty()).then(|| (*col, v.replace("\r\n", "\n").into()))
            })
            .collect();
        let mut pictures = Vec::new();
        let addresses = cells.get(&Col::Images).map_or("", AsRef::as_ref);
        for address in addresses.split(|c: char| c.is_whitespace() || c == '|') {
            let address = address.trim_end_matches([',', ';']);
            match picture_url(address) {
                _ if address.is_empty() => {}
                Ok(url) => pictures.push(Picture {
                    line,
                    of_variant_row: true,
                    url,
                    alt: String::new(),
                    sku: None,
                }),
                Err(problem) => problems.push((line, problem)),
            }
        }
        lines.push(Line {
            line,
            refused: Line::is_too_long(record, headers.len()).then(Line::too_long),
            cells,
            untracked: false,
            pictures: pictures.into(),
        });
    })?;
    Ok(File {
        headers,
        ignored,
        markets,
        stamp,
        origin: None,
        problems,
        lines,
    })
}

pub fn category_paths(v: &str) -> Vec<Vec<String>> {
    v.split('|')
        .map(|path| {
            path.split('>')
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|path| !path.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn our_own_file_may_keep_the_id_and_type_of_a_woocommerce_export() {
        let native = "ID,Type,SKU,Title,price_cz\n42,simple,MUG-1,Mug,149\n";
        let f = read(native.as_bytes(), |_| Vec::new()).unwrap();
        assert_eq!((f.origin, f.ignored.len()), (None, 2));
        assert_eq!(f.lines[0].get(Col::Price(0)), Some("149"));
        let stock = "ID,Type,SKU,Stock\n42,simple,MUG-1,12\n";
        let f = read(stock.as_bytes(), |_| Vec::new()).unwrap();
        assert_eq!(f.lines[0].get(Col::Stock), Some("12"));
        let german = "ID,Typ,Artikelnummer,Name,Regulärer Preis\n42,simple,MUG-1,Mug,149\n";
        let refused = read(german.as_bytes(), |_| Vec::new()).unwrap_err();
        assert!(refused.0.contains("language"));
    }

    #[test]
    fn a_guarded_cell_comes_back_unchanged() {
        for v in [
            "=1+1",
            "+420",
            "-5",
            "@x",
            "\t=1+1",
            "0012",
            "8594001234567",
            "10-12",
            "1/2",
            "MAR1",
            "1E5",
            "3.5",
            "'quoted",
            "'0012",
        ] {
            let c = cell(Col::Sku, v);
            assert!(c.starts_with('\''), "{v} is kept as text");
            assert_eq!(unguard(&c), v);
        }
        for v in ["TS-RED-M", "TASKA-01", "Tričko", "XL", "100 % bavlna 2"] {
            assert_eq!(cell(Col::Title, v), v, "readable as it is");
        }
        assert_eq!(unguard("'abc"), "'abc", "a quote of the text itself stays");
    }

    #[test]
    fn reads_every_separator_line_breaks_and_a_bom() {
        for (bom, sep) in [("\u{feff}", ";"), ("", ","), ("", "\t")] {
            let text = format!(
                "{bom}SKU{sep}title{sep}Price_CZ{sep}stock_exported_20261224T1{sep}note\r\n\
                 '0012{sep}\"Šálek\r\nmodrý\"{sep}5{sep}3{sep}x\r\n"
            );
            let f = read(text.as_bytes(), |_| Vec::new()).unwrap();
            assert_eq!(f.lines[0].get(Col::Sku), Some("0012"));
            assert_eq!(f.lines[0].get(Col::Title), Some("Šálek\nmodrý"));
            assert_eq!(f.lines[0].get(Col::Price(0)), Some("5"));
            assert_eq!(
                (f.markets, f.ignored),
                (vec![vec!["cz".into()]], vec!["note".into()])
            );
            assert_eq!(f.stamp.as_deref(), Some("20261224t1"));
        }
        assert!(
            read(b"title\nA\n", |_| Vec::new())
                .unwrap_err()
                .0
                .contains("sku")
        );
        let f = read(b"sku,title,stock\nA\nB,x,1,2\n", |_| Vec::new()).unwrap();
        assert_eq!(
            (f.lines[0].refused.is_some(), f.lines[1].refused.is_some()),
            (false, true),
            "Excel leaves out the separators of empty last cells"
        );
    }

    #[test]
    fn amounts_follow_the_region() {
        assert_eq!(CsvFormat::Semicolon.amount(129_905), "1299,05");
        assert_eq!(CsvFormat::Comma.amount(5), "0.05");
    }
}
