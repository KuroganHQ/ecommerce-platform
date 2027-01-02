use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::DateTime;

use super::{filled, note, place, regular, sellable};
use crate::catalog::MAX_HTML;
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    Address, At, CategoryRef, Charge, Customer, Data, Decision, Line, Marketing, Note, Order,
    Price, Product, Record, Redirect, Refund, Stock, Text, Tracking, Variant, Vat, Visibility,
};
use crate::portability::product_file::{Col, picture_url, unguard};
use crate::portability::shopify::{self as csv_products, Source, gtin};
use crate::portability::table::{self, FileError};

const MAX_COLUMNS: usize = 500;
const BATCH: usize = 500;

/// What the files do not say and the merchant does.
#[derive(Debug, Clone)]
pub struct Settings {
    pub locale: String,
    pub currency: String,
    pub vat: Vat,
}

/// The files of a Shopify admin, in any number and order; each is known by its header.
#[derive(Debug, Default)]
pub struct Files {
    found: BTreeMap<Part, Found>,
}

#[derive(Debug, Default)]
struct Found {
    records: Vec<Record>,
    skipped: Vec<Note>,
}

struct Row {
    line: u64,
    cells: HashMap<String, String>,
}

impl Row {
    fn get(&self, column: &str) -> Option<&str> {
        self.cells.get(column).map(String::as_str)
    }

    fn text(&self, column: &str) -> Option<String> {
        self.get(column).map(str::to_owned)
    }

    fn says(&self, column: &str, word: &str) -> bool {
        self.get(column)
            .is_some_and(|v| v.eq_ignore_ascii_case(word))
    }

    fn address(&self, prefix: &str) -> Option<Address> {
        let get = |column: &str| self.text(&format!("{prefix} {column}"));
        let street = [get("address1"), get("address2")];
        let street = street.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let address = Address {
            name: get("name"),
            company: get("company"),
            company_id: None,
            vat_id: None,
            street: filled(street),
            city: get("city"),
            postal_code: get("zip"),
            country: get("country").or_else(|| get("country code")),
            phone: get("phone"),
        };
        (address != Address::default()).then_some(address)
    }
}

/// A file made by a program says `24.00`; one saved again in a Czech Excel says `24,00`.
fn number(v: &str) -> Option<Decimal> {
    Decimal::parse_comma(v)
}

fn time(v: &str) -> Option<At> {
    DateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S %z")
        .or_else(|_| DateTime::parse_from_rfc3339(v))
        .ok()
        .map(|t| t.to_utc())
}

impl Files {
    /// `files` are names and contents, the names only for the notes.
    pub fn open(files: &[(&str, &[u8])], settings: &Settings) -> Result<Self, ReadError> {
        let mut all = Self::default();
        for (name, bytes) in files {
            let broken = |e: FileError| {
                ReadError::Invalid(note("broken_file", None, format!("{name}: {e}")))
            };
            let (reader, headers) = table::open(bytes, MAX_COLUMNS, true).map_err(broken)?;
            let has = |column: &str| headers.iter().any(|h| h.eq_ignore_ascii_case(column));
            if csv_products::is_export(&headers) {
                let products = csv_products::products(reader, &headers).map_err(broken)?;
                all.products(name, &products, settings);
                continue;
            }
            let read = match () {
                () if has("lineitem name") && has("name") => Self::orders,
                () if has("redirect from") && has("redirect to") => Self::redirects,
                () if has("first name") && has("email") => Self::customers,
                () => return Err(ReadError::Invalid(note("unknown_file", None, *name))),
            };
            let headers: Vec<String> = headers.iter().map(|h| h.to_ascii_lowercase()).collect();
            let mut rows = Vec::new();
            table::each_row(reader, MAX_HTML, |position, record| {
                let cells = headers.iter().zip(record).filter_map(|(header, cell)| {
                    Some((header.clone(), filled(unguard(cell.trim()))?))
                });
                rows.push(Row {
                    line: position.record() + 1,
                    cells: cells.collect(),
                });
            })
            .map_err(broken)?;
            read(&mut all, name, &rows, settings);
        }
        for found in all.found.values_mut() {
            let mut ids = HashSet::new();
            let Found { records, skipped } = found;
            records.retain(|r| {
                let new = ids.insert(r.id.clone());
                if !new {
                    skipped.push(note("twice_in_the_files", None, &r.id));
                }
                new
            });
        }
        Ok(all)
    }

    fn part(&mut self, part: Part) -> &mut Found {
        self.found.entry(part).or_default()
    }

    fn products(&mut self, name: &str, products: &csv_products::Products, settings: &Settings) {
        let found = self.part(Part::Products);
        for rows in &products.rows {
            match product(name, rows, products, settings) {
                Ok(record) => found.records.push(record),
                Err(skipped) => found.skipped.push(skipped),
            }
        }
    }

    fn customers(&mut self, name: &str, rows: &[Row], settings: &Settings) {
        for row in rows {
            let parts = [row.get("first name"), row.get("last name")];
            let who = filled(parts.into_iter().flatten().collect::<Vec<_>>().join(" "));
            let Some(email) = row.text("email") else {
                let at = who.unwrap_or_else(|| format!("{name}:{}", row.line));
                let found = self.part(Part::Customers);
                found.skipped.push(note("no_email", None, at));
                continue;
            };
            let id = row.text("customer id").unwrap_or_else(|| email.clone());
            let record = |data| Record {
                id: id.clone(),
                old_urls: vec![],
                notes: vec![],
                data,
            };
            let accepts = ["accepts email marketing", "accepts marketing"];
            if accepts.iter().any(|c| row.says(c, "yes")) {
                let marketing = record(Data::Marketing(Marketing {
                    email: email.clone(),
                    locale: None,
                    decision: Decision::Unproven,
                }));
                self.part(Part::Marketing).records.push(marketing);
            }
            let address = row.address("default address").map(|a| Address {
                name: who.clone(),
                ..a
            });
            let customer = record(Data::Customer(Customer {
                email,
                name: who,
                phone: row.text("phone"),
                locale: Some(settings.locale.clone()),
                addresses: address.into_iter().collect(),
            }));
            self.part(Part::Customers).records.push(customer);
        }
    }

    fn orders(&mut self, name: &str, rows: &[Row], _: &Settings) {
        let found = self.part(Part::Orders);
        let mut orders: Vec<Vec<&Row>> = Vec::new();
        let mut by_number: HashMap<&str, usize> = HashMap::new();
        for row in rows {
            let Some(number) = row.get("name") else {
                let at = format!("{name}:{}", row.line);
                found.skipped.push(note("no_order_number", None, at));
                continue;
            };
            let at = *by_number.entry(number).or_insert_with(|| {
                orders.push(Vec::new());
                orders.len() - 1
            });
            orders[at].push(row);
        }
        for rows in orders {
            match order(&rows) {
                Ok(record) => found.records.push(record),
                Err(field) => {
                    let at = format!("{name}:{} {}", rows[0].line, rows[0].cells["name"]);
                    found
                        .skipped
                        .push(note("unreadable_order", Some(field), at));
                }
            }
        }
    }

    fn redirects(&mut self, name: &str, rows: &[Row], _: &Settings) {
        let found = self.part(Part::Redirects);
        for row in rows {
            match (row.text("redirect from"), row.text("redirect to")) {
                (Some(from), Some(to)) => found.records.push(Record {
                    id: from.clone(),
                    old_urls: vec![],
                    notes: vec![],
                    data: Data::Redirect(Redirect { from, to }),
                }),
                _ => {
                    let at = format!("{name}:{}", row.line);
                    found.skipped.push(note("unfinished_redirect", None, at));
                }
            }
        }
    }
}

fn product(
    file: &str,
    rows: &[csv_products::Record],
    products: &csv_products::Products,
    settings: &Settings,
) -> Result<Record, Note> {
    let first = |source: Source| rows.iter().find_map(|r| r.get(source));
    let col = |col: Col| first(Source::Same(col));
    let line = format!("{file}:{}", rows[0].line);
    let handle = col(Col::Handle).ok_or_else(|| note("no_handle", None, &line))?;
    let title = col(Col::Title).unwrap_or(handle).to_owned();
    if first(Source::GiftCard).is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return Err(note("gift_card", None, title));
    }
    if rows.iter().any(|r| r.too_long) {
        return Err(note("malformed_row", None, line));
    }
    let mut notes = Vec::new();
    let mut listed: Vec<_> = rows
        .iter()
        .filter_map(|r| Some((r, r.get(Source::Picture)?)))
        .collect();
    listed.sort_by_key(|(r, _)| {
        let position = r.get(Source::PicturePosition);
        position.and_then(|p| p.parse().ok()).unwrap_or(u32::MAX)
    });
    let mut pictures = Vec::new();
    for (r, url) in listed {
        if picture_url(url).is_ok() {
            let alt = r.get(Source::PictureAlt).and_then(filled);
            place(&mut pictures, url, alt);
        } else {
            notes.push(note("invalid_picture", Some("pictures"), &title));
        }
    }
    let options: Vec<&str> = (0..3).map_while(|n| col(Col::OptionName(n))).collect();
    let single = rows.iter().any(|r| {
        r.col(Col::OptionValue(0))
            .is_some_and(|v| v.eq_ignore_ascii_case("default title"))
    });
    let options = if single { vec![] } else { options };
    let mut variants = Vec::new();
    for r in rows.iter().filter(|r| r.is_variant()) {
        let values: Vec<String> = (0..options.len())
            .map(|n| r.col(Col::OptionValue(n)).unwrap_or_default().to_owned())
            .collect();
        let at = filled(format!("{title} {}", values.join(" / "))).unwrap_or_default();
        let ean = r.get(Source::Barcodes).and_then(gtin);
        if ean.is_none() && r.get(Source::Barcodes).is_some() {
            notes.push(note("invalid_ean", Some("ean"), &at));
        }
        let amount = r.col(Col::Price(0)).and_then(number);
        if amount.is_none() && r.col(Col::Price(0)).is_some() {
            notes.push(note("invalid_price", Some("price"), &at));
        }
        let untaxed = r
            .get(Source::Taxable)
            .is_some_and(|v| v.eq_ignore_ascii_case("false"));
        let vat = match settings.vat {
            Vat::Excluded(_) if untaxed => Vat::Excluded(Some(Decimal::default())),
            vat => vat,
        };
        let price = amount.map(|amount| Price {
            currency: settings.currency.clone(),
            vat,
            amount,
            regular: regular(amount, r.get(Source::CompareAt).and_then(number)),
            sale_ends: None,
        });
        let untracked = products.has(Source::Tracker) && r.get(Source::Tracker).is_none();
        let tracking = match r.get(Source::Quantity).and_then(number) {
            _ if untracked => Tracking::Untracked,
            Some(quantity) => Tracking::Tracked(sellable(quantity)),
            None => Tracking::Unknown,
        };
        let picture = r
            .get(Source::VariantPicture)
            .filter(|url| picture_url(url).is_ok())
            .map(|url| place(&mut pictures, url, None));
        variants.push(Variant {
            id: std::iter::once(handle)
                .chain(values.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("/"),
            sku: r.col(Col::Sku).map(Into::into),
            ean,
            grams: r
                .get(Source::Grams)
                .and_then(number)
                .filter(|g| !g.is_zero()),
            prices: price.into_iter().collect(),
            stock: Some(Stock {
                tracking,
                sell_when_out: r.get(Source::Policy).is_some_and(|v| {
                    v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("continue")
                }),
            }),
            picture,
            values,
        });
    }
    let is = |source, word: &str| first(source).is_none_or(|v| v.eq_ignore_ascii_case(word));
    let public = is(Source::Status, "active") && is(Source::Published, "true");
    Ok(Record {
        id: handle.to_owned(),
        old_urls: vec![format!("/products/{handle}")],
        notes,
        data: Data::Product(Product {
            texts: vec![Text {
                locale: settings.locale.clone(),
                title: Some(title),
                slug: Some(handle.to_owned()),
                html: col(Col::Description).map(Into::into),
                brief: None,
                seo_title: first(Source::SeoTitle).map(Into::into),
                seo_description: first(Source::SeoDescription).map(Into::into),
            }],
            brand: col(Col::Brand).map(Into::into),
            visibility: if public {
                Visibility::Public
            } else {
                Visibility::Hidden
            },
            categories: col(Col::Categories)
                .map(|kind| CategoryRef::Path(vec![kind.to_owned()]))
                .into_iter()
                .collect(),
            parameters: vec![],
            options: options.into_iter().map(Into::into).collect(),
            pictures,
            variants,
        }),
    })
}

/// `Err` names the column without which there is no order.
fn order(rows: &[&Row]) -> Result<Record, &'static str> {
    let head = rows[0];
    let amount = |column: &str| head.get(column).and_then(number);
    let discount = amount("discount amount").filter(|d| !d.is_zero());
    let line = |row: &&Row| -> Option<Result<Line, &'static str>> {
        let name = row.text("lineitem name")?;
        let unit_price = row.get("lineitem price").and_then(number);
        let quantity = row.get("lineitem quantity").and_then(number);
        let off = row.get("lineitem discount").and_then(number);
        Some(quantity.ok_or("lineitem quantity").map(|quantity| {
            Line {
                product: None,
                sku: row.text("lineitem sku"),
                name,
                quantity,
                // The file does not say how a discount of the whole order falls on its lines.
                total: unit_price
                    .filter(|_| discount.is_none())
                    .and_then(|unit| unit.times(quantity)?.minus(off.unwrap_or_default())),
                unit_price,
            }
        }))
    };
    let cancelled = head.get("cancelled at").map(|_| "cancelled".to_owned());
    let status = [
        cancelled,
        head.text("financial status"),
        head.text("fulfillment status"),
    ];
    let status: Vec<String> = status.into_iter().flatten().collect();
    let number = head.text("name").ok_or("name")?;
    Ok(Record {
        id: head.text("id").unwrap_or_else(|| number.clone()),
        old_urls: vec![],
        notes: vec![],
        data: Data::Order(Box::new(Order {
            number,
            placed_at: head.get("created at").and_then(time).ok_or("created at")?,
            customer: None,
            email: head.text("email"),
            phone: head.text("phone"),
            status: filled(status.join(", ")),
            currency: head.text("currency").ok_or("currency")?,
            total: amount("total").ok_or("total")?,
            tax: amount("taxes"),
            discount,
            shipping: head.text("shipping method").map(|name| Charge {
                name,
                amount: amount("shipping"),
            }),
            payment: head
                .text("payment method")
                .map(|name| Charge { name, amount: None }),
            lines: rows.iter().filter_map(line).collect::<Result<_, _>>()?,
            refunds: amount("refunded amount")
                .filter(|a| !a.is_zero())
                .map(|amount| Refund {
                    at: None,
                    amount,
                    reason: None,
                })
                .into_iter()
                .collect(),
            billing: head.address("billing"),
            delivery: head.address("shipping"),
            note: head.text("notes"),
        })),
    })
}

impl Reader for Files {
    fn parts(&self) -> Vec<Part> {
        self.found.keys().copied().collect()
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let Some(found) = self.found.get(&cursor.part) else {
            return Ok(Batch::default());
        };
        let start = match &cursor.after {
            Some(after) => after
                .parse()
                .map_err(|_| ReadError::Invalid(note("bad_cursor", None, after)))?,
            None => 0,
        };
        let end = found.records.len().min(start + BATCH);
        Ok(Batch {
            records: found.records.get(start..end).unwrap_or_default().to_vec(),
            skipped: if start == 0 {
                found.skipped.clone()
            } else {
                vec![]
            },
            total: Some(found.records.len() as u64),
            next: (end < found.records.len()).then(|| end.to_string()),
        })
    }
}
