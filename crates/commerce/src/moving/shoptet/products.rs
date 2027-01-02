//! Products of Shoptet: its CSV with chosen columns, or the complete XML export.

use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate, Utc};

use super::{Files, MAX_BATCH, number, owned, yes};
use crate::invoicing::prague;
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, ReadError};
use crate::moving::record::{
    CategoryRef, Data, Note, Picture, Price, Product, Record, Stock, Text, Tracking, Variant, Vat,
    Visibility,
};
use crate::moving::tabular::{Column, Element, MoveFile, Row, Table, column, note, required};

pub const COLUMNS: &[Column] = &[
    required("code", &["Kód"]),
    required("name", &["Název", "Názov"]),
    column("guid", &[]),
    column("pairCode", &["Párovací kód"]),
    column("shortDescription", &["Krátký popis"]),
    column("description", &["Popis"]),
    column("manufacturer", &["Výrobce", "Značka"]),
    column("ean", &[]),
    column("defaultImage", &[]),
    column("image", &[]),
    column("defaultCategory", &[]),
    column("categoryText", &[]),
    column("weight", &["Hmotnost"]),
    column("stock", &["Skladem"]),
    column("negativeAmount", &[]),
    column("price", &["Cena"]),
    column("standardPrice", &[]),
    column("actionPrice", &[]),
    column("actionFrom", &[]),
    column("actionUntil", &[]),
    column("currency", &["Měna"]),
    column("includingVat", &[]),
    column("percentVat", &["DPH"]),
    column("productVisibility", &[]),
    column("variantVisibility", &[]),
    column("seoTitle", &[]),
    column("metaDescription", &[]),
    column("url", &["origUrl", "link"]),
];

/// One sellable thing, as both files state it.
#[derive(Default)]
struct Item {
    code: String,
    ean: Option<String>,
    values: Vec<(String, String)>,
    weight_kg: Option<String>,
    price: Option<String>,
    price_has_vat: bool,
    percent_vat: Option<String>,
    currency: Option<String>,
    action: Option<String>,
    action_has_vat: bool,
    action_from: Option<String>,
    action_until: Option<String>,
    stock: Option<Option<String>>,
    sell_when_out: bool,
    picture: Option<String>,
    hidden: bool,
}

fn day(v: &str) -> Option<NaiveDate> {
    let v = v.split([' ', 'T']).next()?;
    ["%Y-%m-%d", "%d.%m.%Y"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(v, f).ok())
}

/// `$0006-B` is the code `0006-B` written so that a spreadsheet keeps its zeros.
fn code(v: &str) -> String {
    v.strip_prefix('$').unwrap_or(v).trim().to_owned()
}

fn visibility(v: Option<&str>) -> Visibility {
    match v.map(str::to_ascii_lowercase).as_deref() {
        None | Some("visible" | "1") => Visibility::Public,
        Some("showregistered" | "blockunregistered") => Visibility::Restricted,
        Some(_) => Visibility::Hidden,
    }
}

fn category(path: &str) -> Option<CategoryRef> {
    let names: Vec<String> = path
        .split('>')
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .collect();
    (!names.is_empty()).then_some(CategoryRef::Path(names))
}

fn push_new<T: PartialEq>(all: &mut Vec<T>, one: T) {
    if !all.contains(&one) {
        all.push(one);
    }
}

impl Files {
    /// What the customer pays at the moment of reading, and the notes on the way there.
    fn price(&self, item: &Item, at: &str, notes: &mut Vec<Note>) -> Option<Price> {
        let base = number(item.price.as_deref()?)?;
        let today = prague::date(self.defaults.now);
        let from = item.action_from.as_deref().and_then(day);
        let until = item.action_until.as_deref().and_then(day);
        let action = item.action.as_deref().and_then(number);
        // Both days belong to the sale.
        let running = action
            .filter(|a| !a.is_zero())
            .filter(|_| from.is_none_or(|d| d <= today) && until.is_none_or(|d| d >= today));
        if running.is_none() && action.is_some() && from.is_some_and(|d| d > today) {
            notes.push(note("sale_later", at));
        }
        let has_vat = if running.is_some() {
            item.action_has_vat
        } else {
            item.price_has_vat
        };
        let percent = item.percent_vat.as_deref().and_then(number);
        let vat = match (has_vat, percent) {
            (true, Some(p)) => Vat::IncludedAt(p),
            (true, None) => Vat::Included,
            (false, p) => Vat::Excluded(p),
        };
        let sale_ends: Option<DateTime<Utc>> = until
            .filter(|_| running.is_some())
            .and_then(|d| d.succ_opt())
            .map(prague::midnight);
        Some(Price {
            currency: item
                .currency
                .as_deref()
                .unwrap_or(&self.defaults.currency)
                .to_ascii_uppercase(),
            vat,
            amount: running.unwrap_or(base),
            regular: running.map(|_| base),
            sale_ends,
        })
    }

    fn variant(
        &self,
        item: &Item,
        options: &[String],
        pictures: &[Picture],
        notes: &mut Vec<Note>,
    ) -> Variant {
        let at = item.code.as_str();
        let value = |option: &String| {
            let found = item.values.iter().find(|(name, _)| name == option);
            found.map(|(_, v)| v.clone()).unwrap_or_default()
        };
        // Kilograms to grams.
        let grams = item
            .weight_kg
            .as_deref()
            .and_then(number)
            .and_then(|kg| kg.minor(3))
            .filter(|g| *g > 0)
            .and_then(|g| Decimal::parse(&g.to_string()));
        let stock = item.stock.as_ref().map(|quantity| Stock {
            tracking: quantity
                .as_deref()
                .and_then(number)
                .map_or(Tracking::Unknown, Tracking::Tracked),
            sell_when_out: item.sell_when_out,
        });
        let picture = item.picture.as_ref();
        Variant {
            id: item.code.clone(),
            sku: Some(item.code.clone()),
            ean: item.ean.clone(),
            values: options.iter().map(value).collect(),
            grams,
            prices: self.price(item, at, notes).into_iter().collect(),
            stock,
            picture: picture.and_then(|url| pictures.iter().position(|p| p.url == *url)),
        }
    }

    fn finish(&self, mut record: Record, items: Vec<Item>) -> Record {
        let Data::Product(product) = &mut record.data else {
            return record;
        };
        for (name, _) in items.iter().flat_map(|i| &i.values) {
            push_new(&mut product.options, name.clone());
        }
        for item in &items {
            if let Some(url) = &item.picture
                && !product.pictures.iter().any(|p| p.url == *url)
            {
                product.pictures.push(Picture {
                    url: url.clone(),
                    alt: None,
                });
            }
        }
        for item in &items {
            if item.hidden {
                record.notes.push(note("variant_hidden", &*item.code));
                continue;
            }
            let variant =
                self.variant(item, &product.options, &product.pictures, &mut record.notes);
            product.variants.push(variant);
        }
        if items.len() == 1 {
            // One thing needs no picture of its own.
            product.variants.iter_mut().for_each(|v| v.picture = None);
        }
        record
    }

    pub(super) async fn products_csv(
        &self,
        file: &MoveFile,
        after: Option<&str>,
    ) -> Result<Batch, ReadError> {
        let together = |t: &Table<'_>, a: &Row, b: &Row| {
            let same = |f: &str| t.get(a, f).is_some() && t.get(a, f) == t.get(b, f);
            same("guid") || same("pairCode")
        };
        let part = self
            .stored("products", file)
            .groups(after, MAX_BATCH, together)
            .await?;
        let table = Table { file };
        let mut batch = Batch {
            next: part.next,
            ..Batch::default()
        };
        for rows in part.items {
            match self.product_of_rows(&table, &rows) {
                Some(record) => batch.records.push(record),
                None => batch
                    .skipped
                    .push(note("row_incomplete", self.at("products", &rows[0]))),
            }
        }
        Ok(batch)
    }

    fn product_of_rows(&self, t: &Table<'_>, rows: &[Row]) -> Option<Record> {
        // Shoptet leaves what belongs to the whole product empty on the rows after the first.
        let shared = |f: &str| rows.iter().find_map(|r| t.get(r, f));
        let title = shared("name")?;
        let id = shared("guid").or_else(|| shared("pairCode"));
        let id = id.map_or_else(
            || code(t.get(&rows[0], "code")?).into(),
            |i| Some(i.to_owned()),
        )?;
        let mut categories = Vec::new();
        let more: Vec<&str> = t.family("categoryText").map(|(h, _)| h).collect();
        for row in rows {
            let named = more.iter().filter_map(|h| t.cell(row, h));
            for path in t.get(row, "defaultCategory").into_iter().chain(named) {
                if let Some(c) = category(path) {
                    push_new(&mut categories, c);
                }
            }
        }
        let mut pictures: Vec<Picture> = Vec::new();
        let gallery: Vec<&str> = t
            .family("image")
            .filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit()))
            .map(|(h, _)| h)
            .collect();
        for row in rows {
            let alt = t.cell(row, "imageDesc");
            let urls = t.get(row, "defaultImage").into_iter();
            let urls = urls.chain(gallery.iter().filter_map(|h| t.cell(row, h)));
            for url in urls {
                if !pictures.iter().any(|p| p.url == url) {
                    let first = pictures.is_empty();
                    pictures.push(Picture {
                        url: url.to_owned(),
                        alt: alt.filter(|_| first).map(str::to_owned),
                    });
                }
            }
        }
        let mut parameters: Vec<(String, String)> = Vec::new();
        for (header, name) in t.family("filteringProperty:") {
            let values: BTreeSet<&str> = rows.iter().filter_map(|r| t.cell(r, header)).collect();
            if !values.is_empty() {
                let values: Vec<&str> = values.into_iter().collect();
                parameters.push((name.to_owned(), values.join(", ")));
            }
        }
        let mut notes = Vec::new();
        let surcharge = t
            .family("surchargeParameter:")
            .any(|(h, _)| rows.iter().any(|r| t.cell(r, h).is_some()));
        if surcharge {
            notes.push(note("surcharge_left_out", title));
        }
        let urls: Vec<String> = owned(shared("url")).into_iter().collect();
        if urls.is_empty() {
            notes.push(note("old_address_unknown", title));
        }
        let currency = shared("currency").map(str::to_owned);
        if currency.is_none() {
            notes.push(note("currency_assumed", title));
        }
        let items = rows
            .iter()
            .filter_map(|r| {
                // Without the column Shoptet's own default holds: prices with VAT.
                let has_vat = yes(t.get(r, "includingVat")).unwrap_or(true);
                let hidden = t.get(r, "variantVisibility").map(str::to_ascii_lowercase);
                Some(Item {
                    code: code(t.get(r, "code")?),
                    ean: owned(t.get(r, "ean")),
                    values: t
                        .family("variant:")
                        .filter_map(|(h, n)| Some((n.to_owned(), t.cell(r, h)?.to_owned())))
                        .collect(),
                    weight_kg: owned(t.get(r, "weight")),
                    price: owned(t.get(r, "price")),
                    price_has_vat: has_vat,
                    percent_vat: owned(t.get(r, "percentVat")),
                    currency: owned(t.get(r, "currency")).or_else(|| currency.clone()),
                    action: owned(t.get(r, "actionPrice")),
                    action_has_vat: has_vat,
                    action_from: owned(t.get(r, "actionFrom")),
                    action_until: owned(t.get(r, "actionUntil")),
                    stock: t
                        .file
                        .columns
                        .contains_key("stock")
                        .then(|| owned(t.get(r, "stock"))),
                    sell_when_out: yes(t.get(r, "negativeAmount")).unwrap_or(false),
                    picture: owned(t.get(r, "defaultImage")),
                    hidden: matches!(hidden.as_deref(), Some("0" | "hidden" | "false")),
                })
            })
            .collect();
        let record = Record {
            id,
            old_urls: urls,
            notes,
            data: Data::Product(Product {
                texts: vec![Text {
                    locale: self.defaults.locale.clone(),
                    title: Some(title.to_owned()),
                    slug: None,
                    html: owned(shared("description")),
                    brief: owned(shared("shortDescription")),
                    seo_title: owned(shared("seoTitle")),
                    seo_description: owned(shared("metaDescription")),
                }],
                brand: owned(shared("manufacturer")),
                visibility: visibility(shared("productVisibility")),
                categories,
                parameters,
                options: Vec::new(),
                pictures,
                variants: Vec::new(),
            }),
        };
        Some(self.finish(record, items))
    }

    pub(super) async fn products_xml(
        &self,
        file: &MoveFile,
        after: Option<&str>,
    ) -> Result<Batch, ReadError> {
        let part = self
            .stored("products", file)
            .elements(after, MAX_BATCH, "SHOPITEM")
            .await?;
        if after.is_none() && part.items.is_empty() {
            return Err(ReadError::Invalid(note("file_has_no_products", "")));
        }
        let mut batch = Batch {
            next: part.next,
            ..Batch::default()
        };
        for item in &part.items {
            match self.product_of_element(item) {
                Some(record) => batch.records.push(record),
                None => {
                    let at = item.get("NAME").or(item.get("CODE")).unwrap_or_default();
                    batch.skipped.push(note("row_incomplete", at));
                }
            }
        }
        Ok(batch)
    }

    fn product_of_element(&self, e: &Element) -> Option<Record> {
        let title = e.get("NAME")?;
        let variants: Vec<&Element> = e
            .child("VARIANTS")
            .map(|v| v.all("VARIANT").collect())
            .unwrap_or_default();
        let several = !variants.is_empty();
        let sold = if several { variants } else { vec![e] };
        let items: Vec<Item> = sold
            .iter()
            .filter_map(|v| {
                let of = |name: &str| owned(v.get(name).or_else(|| e.get(name)));
                let (gross, net) = (of("PRICE_VAT"), of("PRICE"));
                let (gross_action, net_action) = (of("ACTION_PRICE_VAT"), of("ACTION_PRICE"));
                let stock = v.child("STOCK").or_else(|| e.child("STOCK"));
                let parameters = v.child("PARAMETERS").filter(|_| several);
                let visible = v.get("VISIBLE").or(v.get("VISIBILITY"));
                Some(Item {
                    code: code(v.get("CODE")?),
                    ean: of("EAN"),
                    values: parameters
                        .into_iter()
                        .flat_map(|p| p.all("PARAMETER"))
                        .filter_map(|p| {
                            Some((p.get("NAME")?.to_owned(), p.get("VALUE")?.to_owned()))
                        })
                        .collect(),
                    weight_kg: of("WEIGHT").or_else(|| {
                        let logistic = v.child("LOGISTIC").or_else(|| e.child("LOGISTIC"))?;
                        owned(logistic.get("WEIGHT"))
                    }),
                    price_has_vat: gross.is_some(),
                    price: gross.or(net),
                    percent_vat: of("VAT"),
                    currency: of("CURRENCY"),
                    // The grammar does not say whether the sale price holds VAT; next to
                    // `PRICE_VAT` it is what the customer pays.
                    action_has_vat: gross_action.is_some() || of("PRICE_VAT").is_some(),
                    action: gross_action.or(net_action),
                    action_from: of("ACTION_PRICE_FROM"),
                    action_until: of("ACTION_PRICE_UNTIL"),
                    stock: stock.map(|s| {
                        let amount = s.get("AMOUNT").map(str::to_owned);
                        amount.or_else(|| Some(s.words().to_owned()).filter(|w| !w.is_empty()))
                    }),
                    sell_when_out: yes(v.get("NEGATIVE_AMOUNT")).unwrap_or(false),
                    picture: owned(v.get("IMAGE_REF")),
                    hidden: several && yes(visible) == Some(false),
                })
            })
            .collect();
        let first = items.first()?;
        let id = e
            .get("GUID")
            .map_or_else(|| first.code.clone(), str::to_owned);
        let mut categories = Vec::new();
        let named = e.child("CATEGORIES");
        let main = named.and_then(|c| c.get("DEFAULT_CATEGORY"));
        let others = named.into_iter().flat_map(|c| c.all("CATEGORY"));
        for path in main.into_iter().chain(others.map(Element::words)) {
            if let Some(c) = category(path) {
                push_new(&mut categories, c);
            }
        }
        let mut pictures: Vec<Picture> = Vec::new();
        for image in e.child("IMAGES").into_iter().flat_map(|i| i.all("IMAGE")) {
            let url = image.words().to_owned();
            if !url.is_empty() && !pictures.iter().any(|p| p.url == url) {
                let alt = image.attributes.iter().find(|(n, _)| n == "description");
                pictures.push(Picture {
                    url,
                    alt: alt.map(|(_, v)| v.clone()).filter(|v| !v.is_empty()),
                });
            }
        }
        let mut parameters: Vec<(String, String)> = Vec::new();
        for list in [
            "INFORMATION_PARAMETERS",
            "TEXT_PROPERTIES",
            "FILTERING_PROPERTIES",
        ] {
            for p in e.child(list).into_iter().flat_map(|l| &l.children) {
                if let (Some(name), Some(value)) = (p.get("NAME"), p.get("VALUE"))
                    && !parameters.iter().any(|(n, _)| n == name)
                {
                    parameters.push((name.to_owned(), value.to_owned()));
                }
            }
        }
        let mut notes = Vec::new();
        let old_urls: Vec<String> = owned(e.get("ORIG_URL")).into_iter().collect();
        if old_urls.is_empty() {
            notes.push(note("old_address_unknown", title));
        }
        if first.currency.is_none() {
            notes.push(note("currency_assumed", title));
        }
        let record = Record {
            id,
            old_urls,
            notes,
            data: Data::Product(Product {
                texts: vec![Text {
                    locale: self.defaults.locale.clone(),
                    title: Some(title.to_owned()),
                    slug: None,
                    html: owned(e.get("DESCRIPTION")),
                    brief: owned(e.get("SHORT_DESCRIPTION")),
                    seo_title: owned(e.get("SEO_TITLE")),
                    seo_description: owned(e.get("META_DESCRIPTION")),
                }],
                brand: owned(e.get("MANUFACTURER")),
                visibility: visibility(e.get("VISIBILITY")),
                categories,
                parameters,
                options: Vec::new(),
                pictures,
                variants: Vec::new(),
            }),
        };
        Some(self.finish(record, items))
    }
}
