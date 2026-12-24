//! The product CSV itself: its columns, how a cell is written so that a spreadsheet gives it
//! back unchanged, and reading a file into rows. Pure code: no database, no I/O.

use std::collections::BTreeMap;

use serde::Deserialize;
use utoipa::ToSchema;

use super::table::{self, FileError};
use crate::catalog::products::MAX_OPTIONS;

/// Shops with many markets, and spreadsheets with columns of their own.
const MAX_COLUMNS: usize = 500;
/// A product description's limit.
const MAX_CELL: usize = crate::catalog::MAX_HTML;
/// Excel cuts longer cells when it opens a file.
pub const EXCEL_CELL: usize = 32_767;
const STOCK_EXPORTED: &str = "stock_exported_";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Col {
    ProductId,
    VariantId,
    Title,
    Status,
    Brand,
    Description,
    Categories,
    OptionName(usize),
    OptionValue(usize),
    Sku,
    Gtin,
    Weight,
    /// Index into [`File::markets`] (import) or the shop's priced markets (export).
    Price(usize),
    Stock,
    StockExported,
}

impl Col {
    /// The header, for every column that does not depend on the shop or the export.
    pub fn header(self) -> String {
        match self {
            Self::ProductId => "product_id".into(),
            Self::VariantId => "variant_id".into(),
            Self::Title => "title".into(),
            Self::Status => "status".into(),
            Self::Brand => "brand".into(),
            Self::Description => "description".into(),
            Self::Categories => "categories".into(),
            Self::OptionName(n) => format!("option{}_name", n + 1),
            Self::OptionValue(n) => format!("option{}_value", n + 1),
            Self::Sku => "sku".into(),
            Self::Gtin => "gtin".into(),
            Self::Weight => "weight_g".into(),
            Self::Price(_) => "price".into(),
            Self::Stock => "stock".into(),
            Self::StockExported => "stock_exported".into(),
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
            Self::Sku,
            Self::Gtin,
            Self::Weight,
            Self::Stock,
        ]
        .into_iter()
        .chain((0..MAX_OPTIONS).flat_map(|n| [Self::OptionName(n), Self::OptionValue(n)]))
    }

    /// Holds text a spreadsheet might run or rewrite.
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

pub fn price_header(market: &str) -> String {
    format!("price_{market}")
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
        format!("{}{point}{:02}", minor / 100, minor % 100)
    }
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
fn guard(v: &str) -> String {
    if rewritten(v) {
        format!("'{v}")
    } else {
        v.to_owned()
    }
}

/// Undoes [`guard`] exactly; any other `'` belongs to the text.
fn unguard(v: &str) -> &str {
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

/// A row that is not blank: its line in the file and its non-empty cells.
#[derive(Debug, Clone)]
pub struct Line {
    pub line: u64,
    /// More cells than the header: the columns cannot be trusted.
    pub too_long: bool,
    cells: BTreeMap<Col, String>,
}

impl Line {
    pub fn get(&self, col: Col) -> Option<&str> {
        self.cells.get(&col).map(String::as_str)
    }
}

#[derive(Debug)]
pub struct File {
    pub headers: Vec<String>,
    /// Columns the import does not know.
    pub ignored: Vec<String>,
    /// Market codes of the price columns ([`Col::Price`]).
    pub markets: Vec<String>,
    /// Which export the `stock_exported` column belongs to.
    pub stamp: Option<String>,
    pub lines: Vec<Line>,
}

pub fn read(bytes: &[u8]) -> Result<File, FileError> {
    let (reader, headers) = table::open(bytes, MAX_COLUMNS, true)?;
    let mut columns: Vec<(usize, Col)> = Vec::new();
    let (mut ignored, mut markets, mut stamp) = (Vec::new(), Vec::new(), None);
    for (i, header) in headers.iter().enumerate() {
        let name = header.to_ascii_lowercase();
        let col = if let Some(col) = Col::fixed().find(|c| c.header() == name) {
            col
        } else if let Some(market) = name.strip_prefix("price_") {
            markets.push(market.to_owned());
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
        return Err(FileError(
            "the file has no column named sku or variant_id".into(),
        ));
    }
    let mut lines = Vec::new();
    table::each_row(reader, MAX_CELL, |line, record| {
        let cells = columns
            .iter()
            .filter_map(|(i, col)| {
                let raw = record.get(*i)?.trim();
                let v = if col.is_text() { unguard(raw) } else { raw };
                (!v.is_empty()).then(|| (*col, v.replace("\r\n", "\n")))
            })
            .collect();
        lines.push(Line {
            line,
            too_long: record
                .iter()
                .skip(headers.len())
                .any(|c| !c.trim().is_empty()),
            cells,
        });
    })?;
    Ok(File {
        headers,
        ignored,
        markets,
        stamp,
        lines,
    })
}

/// `Clothing > T-shirts | Sale` as paths, root first.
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
    fn a_guarded_cell_comes_back_unchanged() {
        for v in [
            "=1+1",
            "+420",
            "-5",
            "@x",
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
            let f = read(text.as_bytes()).unwrap();
            assert_eq!(f.lines[0].get(Col::Sku), Some("0012"));
            assert_eq!(f.lines[0].get(Col::Title), Some("Šálek\nmodrý"));
            assert_eq!(f.lines[0].get(Col::Price(0)), Some("5"));
            assert_eq!(
                (f.markets, f.ignored),
                (vec!["cz".into()], vec!["note".into()])
            );
            assert_eq!(f.stamp.as_deref(), Some("20261224t1"));
        }
        assert!(read(b"title\nA\n").unwrap_err().0.contains("sku"));
        // Excel leaves out separators at the end of rows whose last cells are empty.
        let f = read(b"sku,title,stock\nA\nB,x,1,2\n").unwrap();
        assert_eq!((f.lines[0].too_long, f.lines[1].too_long), (false, true));
    }

    #[test]
    fn amounts_follow_the_region() {
        assert_eq!(CsvFormat::Semicolon.amount(129_905), "1299,05");
        assert_eq!(CsvFormat::Comma.amount(5), "0.05");
    }
}
