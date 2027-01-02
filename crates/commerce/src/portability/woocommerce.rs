use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::product_file::{Col, File, Line, Origin, Picture, Problem, picture_url};
use super::shopify::{built_sku, gtin};
use super::table::{self, FileError};
use crate::catalog::MAX_HTML;
use crate::catalog::products::MAX_OPTIONS;
use crate::moving::tabular::{Column, column, required};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Id,
    Type,
    Sku,
    Gtin,
    Name,
    Published,
    ShortDescription,
    Description,
    InStock,
    Stock,
    Weight,
    RegularPrice,
    Categories,
    Images,
    Parent,
    AttributeName(usize),
    AttributeValue(usize),
    Visibility,
    SalePrice,
    SaleStarts,
    SaleEnds,
    TaxStatus,
    TaxClass,
    Backorders,
    Brands,
    ImageTexts,
    AttributeVisible(usize),
}

impl Source {
    fn is_for_moving(self) -> bool {
        matches!(
            self,
            Self::Visibility
                | Self::SalePrice
                | Self::SaleStarts
                | Self::SaleEnds
                | Self::TaxStatus
                | Self::TaxClass
                | Self::Backorders
                | Self::Brands
                | Self::ImageTexts
                | Self::AttributeVisible(_)
        )
    }
}

/// English, Czech and Slovak: the exporter writes its header in the language of the admin.
const COLUMNS: &[(&[&str], Source)] = &[
    (&["id"], Source::Id),
    (&["type", "typ"], Source::Type),
    (&["sku", "katalógové číslo"], Source::Sku),
    (
        &["gtin, upc, ean, or isbn", "gtin, upc, ean nebo isbn"],
        Source::Gtin,
    ),
    (&["name", "název", "meno"], Source::Name),
    (
        &["published", "publikovaný", "publikované"],
        Source::Published,
    ),
    (
        &["short description", "krátký popis", "krátky popis"],
        Source::ShortDescription,
    ),
    (&["description", "popis"], Source::Description),
    (&["in stock?", "skladem?", "na sklade?"], Source::InStock),
    (&["stock", "sklad"], Source::Stock),
    (
        &["regular price", "běžná cena", "normálna cena"],
        Source::RegularPrice,
    ),
    (
        &["categories", "kategorie", "kategórie"],
        Source::Categories,
    ),
    (&["images", "obrázky"], Source::Images),
    (&["parent", "nadřazené", "nadradené"], Source::Parent),
    (
        &[
            "visibility in catalog",
            "viditelnost v katalogu",
            "viditeľnosť v katalógu",
        ],
        Source::Visibility,
    ),
    (
        &["sale price", "akční cena", "cena po zľave"],
        Source::SalePrice,
    ),
    (
        &[
            "date sale price starts",
            "akční cena začíná dne",
            "dátum začiatku zľavy",
        ],
        Source::SaleStarts,
    ),
    (
        &[
            "date sale price ends",
            "akční cena končí dne",
            "dátum konca akciovej ceny",
        ],
        Source::SaleEnds,
    ),
    (
        &["tax status", "zdanitelnost", "zdaniteľnosť"],
        Source::TaxStatus,
    ),
    (
        &["tax class", "daňová třída", "sadzba dane"],
        Source::TaxClass,
    ),
    (
        &[
            "backorders allowed?",
            "povolen nákup na objednávku?",
            "povoliť objednávky, ak nie je na sklade?",
        ],
        Source::Backorders,
    ),
    (&["brands", "značky"], Source::Brands),
    (&["image alt text"], Source::ImageTexts),
];

/// [`COLUMNS`] for a file of a move, where a person can match the three that it cannot do without.
pub(crate) const MOVE_COLUMNS: &[Column] = &{
    let mut columns = [column("", &[]); COLUMNS.len()];
    let mut i = 0;
    while i < COLUMNS.len() {
        let (names, source) = COLUMNS[i];
        columns[i] = match source {
            Source::Type | Source::Name | Source::RegularPrice => required(names[0], names),
            _ => column(names[0], names),
        };
        i += 1;
    }
    columns
};

const ATTRIBUTE_NAMES: [&str; 3] = [
    "attribute # name",
    "název # vlastnosti",
    "meno vlastnosti #",
];
const ATTRIBUTE_VALUES: [&str; 3] = [
    "attribute # value(s)",
    "hodnota(y) # vlastnosti",
    "hodnota(y) vlastnosti #",
];
const ATTRIBUTE_VISIBLE: [&str; 3] = [
    "attribute # visible",
    "vlastnost # viditelnost",
    "vlastnosť # viditeľná",
];
const WEIGHTS: [&str; 3] = ["weight (", "hmotnost (", "hmotnosť ("];
const GRAMS: [(&str, f64); 4] = [
    ("kg", 1000.0),
    ("g", 1.0),
    ("lbs", 453.592_37),
    ("oz", 28.349_523_125),
];

fn imported(header: &str) -> Option<Source> {
    source(header).filter(|s| !s.is_for_moving())
}

pub(crate) fn source(header: &str) -> Option<Source> {
    let header = header.to_lowercase();
    if let Some((_, source)) = COLUMNS.iter().find(|(names, _)| names.contains(&&*header)) {
        return Some(*source);
    }
    if grams_per_unit(&header).is_some() {
        return Some(Source::Weight);
    }
    let number: String = header.chars().filter(char::is_ascii_digit).collect();
    let pattern = header.replacen(&number, "#", 1);
    let n = number.parse().ok()?;
    if ATTRIBUTE_NAMES.contains(&&*pattern) {
        Some(Source::AttributeName(n))
    } else if ATTRIBUTE_VALUES.contains(&&*pattern) {
        Some(Source::AttributeValue(n))
    } else if ATTRIBUTE_VISIBLE.contains(&&*pattern) {
        Some(Source::AttributeVisible(n))
    } else {
        None
    }
}

pub(crate) fn grams_per_unit(header: &str) -> Option<f64> {
    let header = header.to_lowercase();
    let unit = WEIGHTS.iter().find_map(|w| header.strip_prefix(w))?;
    grams_in(unit.strip_suffix(')')?)
}

pub(crate) fn grams_in(unit: &str) -> Option<f64> {
    GRAMS.iter().find(|(name, _)| *name == unit).map(|g| g.1)
}

pub(super) fn is_export(headers: &[String]) -> bool {
    [Source::Type, Source::Name, Source::RegularPrice]
        .iter()
        .all(|wanted| headers.iter().any(|h| source(h) == Some(*wanted)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Simple,
    Variable,
    Variation,
    Other,
}

fn kind(v: &str) -> Kind {
    match v {
        "simple" => Kind::Simple,
        "variable" => Kind::Variable,
        "variation" => Kind::Variation,
        _ => Kind::Other,
    }
}

pub(super) fn is_in_another_language(bytes: &[u8], headers: &[String]) -> bool {
    let is_id = headers
        .first()
        .is_some_and(|h| h.eq_ignore_ascii_case("id"));
    let is_known = |row: csv::StringRecord| row.get(1).is_some_and(|v| kind(v) != Kind::Other);
    is_id
        && table::open(bytes, usize::MAX, true)
            .is_ok_and(|(reader, _)| reader.into_records().flatten().take(100).any(is_known))
}

type Refusal = (Option<Col>, &'static str, String);

pub(crate) struct Record {
    pub(crate) line: u64,
    too_long: bool,
    cells: HashMap<Source, String>,
}

impl Record {
    pub(crate) fn new<'a>(line: u64, cells: impl Iterator<Item = (Source, &'a str)>) -> Self {
        Self {
            line,
            too_long: false,
            cells: cells
                .map(|(source, v)| (source, unescape(v)))
                .filter(|(_, v)| !v.is_empty())
                .map(|(source, v)| (source, v.replace("\r\n", "\n")))
                .collect(),
        }
    }

    pub(crate) fn get(&self, source: Source) -> Option<&str> {
        self.cells.get(&source).map(String::as_str)
    }

    fn kind(&self) -> Kind {
        kind(self.get(Source::Type).unwrap_or_default())
    }

    fn attribute_names(&self) -> impl Iterator<Item = &str> {
        self.attributes().into_iter().map(|(_, name)| name)
    }

    pub(crate) fn attributes(&self) -> Vec<(usize, &str)> {
        let mut named: Vec<(usize, &str)> = self
            .cells
            .iter()
            .filter_map(|(source, name)| match source {
                Source::AttributeName(n) => Some((*n, name.as_str())),
                _ => None,
            })
            .collect();
        named.sort_unstable();
        named
    }

    pub(crate) fn attribute(&self, name: &str) -> Option<String> {
        self.attribute_cell(name).map(|v| v.replace("\\,", ","))
    }

    pub(crate) fn attribute_values(&self, name: &str) -> Vec<String> {
        self.attribute_cell(name).map(list).unwrap_or_default()
    }

    fn attribute_cell(&self, name: &str) -> Option<&str> {
        let n = self.cells.iter().find_map(|(source, v)| match source {
            Source::AttributeName(n) if v.to_lowercase() == name.to_lowercase() => Some(*n),
            _ => None,
        })?;
        self.get(Source::AttributeValue(n))
    }

    pub(crate) fn pictures(&self) -> Vec<String> {
        self.get(Source::Images).map(list).unwrap_or_default()
    }

    fn shares_stock_of(&self, product: &Record) -> bool {
        self.kind() == Kind::Variation
            && match self.get(Source::Stock) {
                Some(stock) => stock == "parent",
                None => product.get(Source::Stock).is_some(),
            }
    }

    fn untracked(&self, product: &Record) -> bool {
        self.get(Source::Stock).is_none()
            && !self.shares_stock_of(product)
            && self.get(Source::InStock).is_some_and(|v| v != "0")
    }

    fn stock(&self, product: &Record) -> Option<&str> {
        match self.get(Source::Stock) {
            _ if self.shares_stock_of(product) => None,
            Some(v) if v.parse::<i64>().is_ok_and(|n| n < 0) => Some("0"),
            None if self.get(Source::InStock) == Some("0") => Some("0"),
            stock => stock,
        }
    }
}

/// WooCommerce puts a `'` before a cell a spreadsheet would run as a formula.
fn unescape(v: &str) -> &str {
    match v.strip_prefix('\'') {
        Some(rest) if rest.starts_with(['=', '+', '-', '@', '\t', '\r']) => rest,
        _ => v,
    }
}

pub(crate) fn list(v: &str) -> Vec<String> {
    const COMMA: &str = "\u{0}";
    v.replace("\\,", COMMA)
        .split(',')
        .map(|item| item.replace(COMMA, ",").trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn categories(v: &str) -> String {
    let paths: Vec<String> = list(v).iter().map(|path| path.replace('|', "/")).collect();
    paths.join(" | ")
}

fn grams(weight: &str, per_unit: f64) -> Option<String> {
    match weight.replace(',', ".").parse::<f64>() {
        Ok(w) if (w * per_unit).round() == 0.0 => None,
        Ok(w) => Some(format!("{:.0}", w * per_unit)),
        Err(_) => Some(weight.to_owned()),
    }
}

const BLOCKS: [&str; 24] = [
    "p",
    "div",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "thead",
    "tbody",
    "tr",
    "td",
    "th",
    "blockquote",
    "pre",
    "figure",
    "hr",
];

fn is_block(tag: &str) -> bool {
    let name: String = tag
        .trim_start_matches('/')
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    tag.starts_with("!--") || BLOCKS.contains(&name.to_ascii_lowercase().as_str())
}

/// WordPress keeps a text without its paragraphs and adds them when it shows the page.
pub(crate) fn paragraphs(text: &str) -> String {
    let (mut out, mut paragraph) = (Vec::new(), Vec::new());
    let mut in_block = false;
    let end = |paragraph: &mut Vec<&str>, out: &mut Vec<String>| {
        if !paragraph.is_empty() {
            out.push(format!("<p>{}</p>", paragraph.join("<br>")));
            paragraph.clear();
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        in_block |= trimmed.strip_prefix('<').is_some_and(is_block);
        if trimmed.is_empty() {
            end(&mut paragraph, &mut out);
            in_block = false;
        } else if in_block {
            end(&mut paragraph, &mut out);
            out.push(line.to_owned());
            let last = trimmed.rsplit('<').next().unwrap_or_default();
            in_block = !(last.ends_with("-->") || last.starts_with('/') && is_block(last));
        } else {
            paragraph.push(trimmed);
        }
    }
    end(&mut paragraph, &mut out);
    out.join("\n")
}

pub(crate) fn description(v: &str) -> String {
    let lines: Vec<String> = v
        .split("\\\\n")
        .map(|part| part.replace("\\n", "\n"))
        .collect();
    paragraphs(&lines.join("\\n"))
}

fn options_of(rows: &[&Record]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in rows.iter().flat_map(|r| r.attribute_names()) {
        if !names
            .iter()
            .any(|n| n.to_lowercase() == name.to_lowercase())
        {
            names.push(name.to_owned());
        }
    }
    names
}

fn refusal(row: &Record, options: &[String]) -> Option<Refusal> {
    let any = options.iter().position(|o| row.attribute(o).is_none());
    if row.too_long {
        Some(Line::too_long())
    } else if is_switched_off(row) {
        Some((
            None,
            "disabled_variant",
            "the variant is switched off".into(),
        ))
    } else if options.len() > MAX_OPTIONS {
        let detail = format!("a product has at most {MAX_OPTIONS} options");
        Some((None, "too_many_options", detail))
    } else {
        any.map(|n| {
            let detail = format!("the variant is for any {}", options[n]);
            (Some(Col::OptionValue(n)), "any_value", detail)
        })
    }
}

fn is_switched_off(row: &Record) -> bool {
    row.kind() == Kind::Variation && row.get(Source::Published) == Some("0")
}

fn cells(
    product: &Record,
    row: &Record,
    options: &[String],
    handle: Option<&str>,
    grams_per_unit: f64,
) -> BTreeMap<Col, Arc<str>> {
    let mut cells: BTreeMap<Col, Arc<str>> = BTreeMap::new();
    let mut put = |col: Col, v: Option<String>| {
        if let Some(v) = v {
            cells.insert(col, v.into());
        }
    };
    let owned = |v: Option<&str>| v.map(str::to_owned);
    let text = product
        .get(Source::Description)
        .or(product.get(Source::ShortDescription));
    let weight = row.get(Source::Weight).or(product.get(Source::Weight));
    put(Col::Handle, owned(handle));
    put(Col::Title, owned(product.get(Source::Name)));
    put(Col::Description, text.map(description));
    put(
        Col::Categories,
        product.get(Source::Categories).map(categories),
    );
    for (n, option) in options.iter().enumerate() {
        put(Col::OptionName(n), Some(option.clone()));
        put(Col::OptionValue(n), row.attribute(option));
    }
    put(Col::Gtin, row.get(Source::Gtin).and_then(gtin));
    put(Col::Weight, weight.and_then(|w| grams(w, grams_per_unit)));
    put(Col::Price(0), owned(row.get(Source::RegularPrice)));
    put(Col::Stock, owned(row.stock(product)));
    put(Col::Sku, owned(row.get(Source::Sku)));
    if !cells.contains_key(&Col::Sku) {
        let of_product = product.get(Source::Sku).map(str::to_owned);
        let base = of_product.unwrap_or_else(|| {
            let part = |s: Source| product.get(s).unwrap_or_default();
            format!("{} {}", part(Source::Name), part(Source::Id))
        });
        let sku = built_sku(&base, &cells);
        cells.insert(Col::Sku, sku.into());
    }
    cells
}

fn pictures(
    product: &Record,
    variants: &[(&Record, Arc<str>)],
    problems: &mut Vec<(u64, Problem)>,
) -> Arc<[Picture]> {
    let of_product = (product.kind() == Kind::Variable).then_some((product, false));
    let of_variants = variants.iter().map(|(r, _)| (*r, true));
    let mut owners: HashMap<String, Option<&Arc<str>>> = HashMap::new();
    let variations = variants.iter().filter(|(v, _)| v.kind() == Kind::Variation);
    for (v, sku) in variations {
        if let Some(featured) = v.pictures().into_iter().next() {
            owners
                .entry(featured)
                .and_modify(|owner| *owner = None)
                .or_insert(Some(sku));
        }
    }
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    for (r, of_variant_row) in of_product.into_iter().chain(of_variants) {
        for address in r.pictures() {
            let owner = owners.get(&address).copied().flatten();
            match picture_url(&address) {
                Ok(url) => out.push(Picture {
                    line: r.line,
                    of_variant_row,
                    url,
                    alt: String::new(),
                    sku: owner.cloned(),
                }),
                Err(problem) if seen.insert(address) => problems.push((r.line, problem)),
                Err(_) => {}
            }
        }
    }
    out.into()
}

fn refused(r: &Record, refusal: Refusal) -> Line {
    Line {
        line: r.line,
        refused: Some(refusal),
        cells: BTreeMap::new(),
        untracked: false,
        pictures: Arc::default(),
    }
}

fn lines(
    product: &Record,
    rows: &[&Record],
    handle: Option<&str>,
    grams_per_unit: f64,
    problems: &mut Vec<(u64, Problem)>,
) -> Vec<Line> {
    if rows.is_empty() {
        let detail = "none of its variants is in the file";
        return vec![refused(product, (None, "no_variants", detail.into()))];
    }
    let on: Vec<&Record> = rows
        .iter()
        .copied()
        .filter(|r| !is_switched_off(r))
        .collect();
    let options = if product.kind() == Kind::Variable {
        options_of(&on)
    } else {
        Vec::new()
    };
    let (mut out, mut taken) = (Vec::new(), Vec::new());
    for row in rows {
        match refusal(row, &options) {
            Some(why) => out.push(refused(row, why)),
            None => taken.push((*row, cells(product, row, &options, handle, grams_per_unit))),
        }
    }
    if taken.iter().any(|(r, _)| r.shares_stock_of(product)) {
        let detail = "the variants share one stock";
        problems.push((product.line, (Col::Stock, "shared_stock", detail.into())));
    }
    for (r, _) in &taken {
        if let Some(code) = r.get(Source::Gtin).filter(|v| gtin(v).is_none()) {
            let detail = format!("{code:?} is not a valid GTIN (EAN)");
            problems.push((r.line, (Col::Gtin, "invalid_gtin", detail)));
        }
    }
    let variants: Vec<(&Record, Arc<str>)> = taken
        .iter()
        .map(|(r, cells)| (*r, cells.get(&Col::Sku).cloned().unwrap_or_default()))
        .collect();
    let pictures = pictures(product, &variants, problems);
    out.extend(taken.into_iter().map(|(r, cells)| Line {
        line: r.line,
        refused: None,
        cells,
        untracked: r.untracked(product),
        pictures: pictures.clone(),
    }));
    out
}

fn unique_handle(name: &str, taken: &mut HashSet<String>) -> String {
    let mut handle = name.to_owned();
    let mut n = 2;
    while !taken.insert(handle.clone()) {
        handle = format!("{name} {n}");
        n += 1;
    }
    handle
}

fn all_lines(records: &[Record], grams_per_unit: f64) -> (Vec<Line>, Vec<(u64, Problem)>) {
    let mut by_reference: HashMap<String, usize> = HashMap::new();
    let variable = |r: &&Record| r.kind() == Kind::Variable;
    for r in records.iter().filter(variable) {
        let id = r.get(Source::Id).map(|id| format!("id:{id}"));
        let sku = r.get(Source::Sku).map(str::to_owned);
        for reference in id.into_iter().chain(sku) {
            by_reference.entry(reference).or_insert(r.line as usize);
        }
    }
    let mut variations: HashMap<usize, Vec<&Record>> = HashMap::new();
    let (mut out, mut problems) = (Vec::new(), Vec::new());
    for r in records.iter().filter(|r| r.kind() == Kind::Variation) {
        let parent = r.get(Source::Parent).unwrap_or_default();
        match by_reference.get(parent) {
            Some(line) => variations.entry(*line).or_default().push(r),
            None => {
                let detail = format!("the file has no product {parent:?} for this variant");
                out.push(refused(r, (None, "missing_parent", detail)));
            }
        }
    }
    let mut handles = HashSet::new();
    for r in records {
        let rows = match r.kind() {
            Kind::Variation => continue,
            Kind::Other => {
                let kind = r.get(Source::Type).unwrap_or_default().to_owned();
                out.push(refused(r, (None, "unsupported_type", kind)));
                continue;
            }
            Kind::Simple => vec![r],
            Kind::Variable => variations.remove(&(r.line as usize)).unwrap_or_default(),
        };
        let handle = r.get(Source::Name).map(|n| unique_handle(n, &mut handles));
        out.extend(lines(
            r,
            &rows,
            handle.as_deref(),
            grams_per_unit,
            &mut problems,
        ));
    }
    out.sort_by_key(|l| l.line);
    (out, problems)
}

pub(super) fn read(
    reader: csv::Reader<&[u8]>,
    headers: Vec<String>,
    price_markets: &[String],
) -> Result<File, FileError> {
    let sources: Vec<Option<Source>> = headers.iter().map(|h| imported(h)).collect();
    let grams_per_unit = headers.iter().find_map(|h| grams_per_unit(h));
    let mut left_out = vec![false; headers.len()];
    let mut records: Vec<Record> = Vec::new();
    table::each_row(reader, MAX_HTML, |position, row| {
        for (i, raw) in row.iter().enumerate().take(headers.len()) {
            let unread = sources[i].is_none() && !matches!(unescape(raw.trim()), "" | "0");
            left_out[i] |= unread;
        }
        let cells = sources.iter().zip(row.iter());
        let read = Record::new(
            position.record() + 1,
            cells.filter_map(|(source, v)| Some(((*source)?, v.trim()))),
        );
        let cells = &read.cells;
        if cells.contains_key(&Source::Description) && cells.contains_key(&Source::ShortDescription)
        {
            let short = |s: &Option<Source>| *s == Some(Source::ShortDescription);
            left_out[sources.iter().position(short).unwrap_or_default()] = true;
        }
        records.push(Record {
            too_long: Line::is_too_long(row, headers.len()),
            ..read
        });
    })?;
    let (lines, problems) = all_lines(&records, grams_per_unit.unwrap_or(1.0));
    let ignored = headers
        .iter()
        .zip(left_out)
        .filter(|(h, left_out)| *left_out && !h.is_empty())
        .map(|(h, _)| h.clone())
        .collect();
    Ok(File {
        headers,
        ignored,
        markets: vec![price_markets.to_vec()],
        stamp: None,
        origin: Some(Origin::WooCommerce),
        problems,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_gets_the_paragraphs_wordpress_would_show() {
        for (text, html) in [
            ("Jeden", "<p>Jeden</p>"),
            ("a\nb\n\n\n<em>c</em>", "<p>a<br>b</p>\n<p><em>c</em></p>"),
            ("<h2>T</h2>\ntext", "<h2>T</h2>\n<p>text</p>"),
            ("<p>a\nb</p>\nc", "<p>a\nb</p>\n<p>c</p>"),
            (
                "<!-- wp:paragraph -->\n<p>a</p>\n<!-- /wp:paragraph -->",
                "<!-- wp:paragraph -->\n<p>a</p>\n<!-- /wp:paragraph -->",
            ),
        ] {
            assert_eq!(paragraphs(text), html);
        }
    }

    #[test]
    fn a_variant_owns_its_first_picture_and_not_the_rest_of_its_gallery() {
        let file = "ID,Type,SKU,Name,Regular price,Images,Parent,Attribute 1 name,Attribute 1 value(s)
1,variable,TEE,Tee,,\"https://a.example/tee.jpg, https://a.example/detail.jpg\",,Size,S
2,variation,TEE-S,Tee - S,10,\"https://a.example/small.jpg, https://a.example/detail.jpg\",TEE,Size,S
";
        let file = super::super::product_file::read(file.as_bytes(), |_| Vec::new()).unwrap();
        let taken = file.lines.iter().find(|l| l.refused.is_none()).unwrap();
        let owned = taken.pictures.iter().filter(|p| p.sku.is_some());
        let owned: Vec<&str> = owned.map(|p| p.url.as_str()).collect();
        assert_eq!(owned, ["https://a.example/small.jpg"]);
        assert!(
            taken
                .pictures
                .iter()
                .any(|p| p.url.ends_with("/detail.jpg"))
        );
    }

    #[test]
    fn weights_become_grams() {
        assert_eq!(grams_per_unit("Weight (stone)"), None);
        for (header, weight, expected) in [
            ("Weight (kg)", "0.35", Some("350")),
            ("Hmotnost (g)", "12", Some("12")),
            ("Hmotnosť (lbs)", "1", Some("454")),
            ("Weight (oz)", "0", None),
            ("Weight (kg)", "lehký", Some("lehký")),
        ] {
            let unit = grams_per_unit(header).unwrap_or_default();
            assert_eq!(grams(weight, unit).as_deref(), expected);
        }
    }
}
