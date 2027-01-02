use std::collections::BTreeMap;

use chrono::DateTime;
use platform::storage::Storage;
use uuid::Uuid;

use super::{filled, place, regular, sellable, status, unfinished};
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    Address, At, CategoryRef, Charge, Customer, Data, Decision, Line, Marketing, Note, Order,
    Price, Product, Record, Redirect, Refund, Stock, Text, Tracking, Variant, Vat, Visibility,
};
use crate::moving::redirects;
use crate::moving::shoptet::page;
use crate::moving::source::{Defaults, FileKind};
use crate::moving::stage;
use crate::moving::tabular::{Column, MoveFile, Row, Stored, Table, column, note, required};
use crate::portability::product_file::unguard;
use crate::portability::shopify::{gtin, headings};

const MAX_BATCH: usize = 500;

pub const FILES: &[FileKind] = &[
    file("products", Part::Products, PRODUCTS),
    file("customers", Part::Customers, CUSTOMERS),
    file("orders", Part::Orders, ORDERS),
    file("redirects", Part::Redirects, REDIRECTS),
];

const fn file(name: &'static str, part: Part, columns: &'static [Column]) -> FileKind {
    FileKind {
        name,
        part,
        xml: false,
        columns,
    }
}

const PRODUCTS: &[Column] = &[
    required("handle", headings::HANDLE),
    required("title", &[]),
    column("description", headings::DESCRIPTION),
    column("vendor", &[]),
    column("type", &[]),
    column("status", &[]),
    column("published", &["published on online store"]),
    column("option1Name", &[]),
    column("option1Value", &[]),
    column("option2Name", &[]),
    column("option2Value", &[]),
    column("option3Name", &[]),
    column("option3Value", &[]),
    column("sku", headings::SKU),
    column("barcode", headings::BARCODES),
    column("grams", headings::GRAMS),
    column("price", headings::PRICE),
    column(
        "compareAtPrice",
        &["variant compare at price", "compare-at price"],
    ),
    column("taxable", &["variant taxable", "charge tax"]),
    column("tracker", headings::TRACKER),
    column("stock", headings::QUANTITY),
    column(
        "policy",
        &[
            "variant inventory policy",
            "continue selling when out of stock",
        ],
    ),
    column("image", headings::PICTURE),
    column("imagePosition", &[]),
    column("imageAltText", &[]),
    column("variantImage", headings::VARIANT_PICTURE),
    column("giftCard", &[]),
    column("seoTitle", &[]),
    column("seoDescription", &[]),
];

const CUSTOMERS: &[Column] = &[
    required("email", &[]),
    column("customerId", &[]),
    column("firstName", &[]),
    column("lastName", &[]),
    column("phone", &[]),
    column("accepts", &["accepts email marketing", "accepts marketing"]),
    column("defaultAddressCompany", &["company"]),
    column("defaultAddressAddress1", &["address1"]),
    column("defaultAddressAddress2", &["address2"]),
    column("defaultAddressCity", &["city"]),
    column("defaultAddressCountryCode", &["country code"]),
    column("defaultAddressZip", &["zip"]),
    column("defaultAddressPhone", &[]),
];

const ORDERS: &[Column] = &[
    required("code", &["name"]),
    required("date", &["created at"]),
    required("total", &[]),
    column("currency", &[]),
    column("email", &[]),
    column("id", &[]),
    column("phone", &[]),
    column("financialStatus", &[]),
    column("fulfillmentStatus", &[]),
    column("cancelledAt", &[]),
    column("shipping", &[]),
    column("shippingMethod", &[]),
    column("taxes", &[]),
    column("discountAmount", &[]),
    column("refundedAmount", &[]),
    column("paymentMethod", &[]),
    column("notes", &[]),
    column("itemName", &["lineitem name"]),
    column("itemAmount", &["lineitem quantity"]),
    column("itemUnitPrice", &["lineitem price"]),
    column("lineitemSku", &[]),
    column("lineitemDiscount", &[]),
    column("billingName", &[]),
    column("billingAddress1", &[]),
    column("billingAddress2", &[]),
    column("billingCompany", &[]),
    column("billingCity", &[]),
    column("billingZip", &[]),
    column("billingCountry", &[]),
    column("billingPhone", &[]),
    column("shippingName", &[]),
    column("shippingAddress1", &[]),
    column("shippingAddress2", &[]),
    column("shippingCompany", &[]),
    column("shippingCity", &[]),
    column("shippingZip", &[]),
    column("shippingCountry", &[]),
    column("shippingPhone", &[]),
];

const REDIRECTS: &[Column] = &[
    required("fromUrl", &["redirect from"]),
    required("toUrl", &["redirect to"]),
];

/// The files a Shopify admin exports.
pub struct Files {
    pub storage: Storage,
    pub tenant: Uuid,
    pub id: Uuid,
    pub files: BTreeMap<String, MoveFile>,
    pub prices_without_vat: bool,
    pub defaults: Defaults,
}

struct Cells<'a> {
    table: Table<'a>,
}

impl Cells<'_> {
    fn get<'r>(&self, row: &'r Row, field: &str) -> Option<&'r str> {
        self.table.get(row, field).map(unguard)
    }

    fn text(&self, row: &Row, field: &str) -> Option<String> {
        self.get(row, field).map(str::to_owned)
    }

    fn number(&self, row: &Row, field: &str) -> Option<Decimal> {
        self.get(row, field).and_then(Decimal::parse_comma)
    }

    fn says(&self, row: &Row, field: &str, word: &str) -> bool {
        self.get(row, field)
            .is_some_and(|v| v.eq_ignore_ascii_case(word))
    }

    fn address(&self, row: &Row, kind: &str, country: &str) -> Option<Address> {
        let get = |field: &str| self.text(row, &format!("{kind}{field}"));
        let street = [get("Address1"), get("Address2")];
        let street = street.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let address = Address {
            name: get("Name"),
            company: get("Company"),
            company_id: None,
            vat_id: None,
            street: filled(street),
            city: get("City"),
            postal_code: get("Zip"),
            country: get(country),
            phone: get("Phone"),
        };
        (address != Address::default()).then_some(address)
    }
}

fn time(v: &str) -> Option<At> {
    DateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S %z")
        .or_else(|_| DateTime::parse_from_rfc3339(v))
        .ok()
        .map(|t| t.to_utc())
}

impl Files {
    fn file(&self, kind: &str) -> Option<&MoveFile> {
        self.files.get(kind).filter(|f| f.checked)
    }

    fn at(&self, kind: &str, row: &Row) -> String {
        let name = self.file(kind).and_then(|f| f.name.as_deref());
        format!("{}:{}", name.unwrap_or(kind), row.line)
    }

    fn stored<'a>(&'a self, kind: &str, file: &'a MoveFile) -> Stored<'a> {
        Stored {
            storage: &self.storage,
            key: stage::file_key(self.tenant, self.id, kind),
            file,
        }
    }

    /// One record of every run of rows with the same `key`, in the file's order.
    async fn grouped(
        &self,
        kind: &str,
        key: &str,
        after: Option<&str>,
        record: impl Fn(&Cells<'_>, &[Row]) -> Result<Option<Record>, Note>,
    ) -> Result<Batch, ReadError> {
        let Some(file) = self.file(kind) else {
            return Ok(Batch::default());
        };
        let together = |t: &Table<'_>, a: &Row, b: &Row| {
            t.get(a, key).is_some() && t.get(a, key) == t.get(b, key)
        };
        let stored = self.stored(kind, file);
        let part = stored.groups(after, MAX_BATCH, together).await?;
        let cells = Cells {
            table: Table { file },
        };
        let mut batch = Batch {
            next: part.next,
            ..Batch::default()
        };
        for rows in part.items {
            match record(&cells, &rows) {
                Ok(record) => batch.records.extend(record),
                Err(skipped) => batch.skipped.push(skipped),
            }
        }
        Ok(batch)
    }

    fn product(&self, t: &Cells<'_>, rows: &[Row]) -> Result<Record, Note> {
        let shared = |f: &str| rows.iter().find_map(|r| t.get(r, f));
        let incomplete = || note("row_incomplete", self.at("products", &rows[0]));
        let handle = shared("handle").ok_or_else(incomplete)?;
        let title = shared("title").ok_or_else(incomplete)?;
        if rows.iter().any(|r| t.says(r, "giftCard", "true")) {
            return Err(note("gift_card", title));
        }
        let mut notes = vec![note("currency_assumed", title)];
        let vat = if !self.prices_without_vat {
            notes.push(note("vat_assumed", title));
            Vat::Included
        } else {
            Vat::Excluded(None)
        };
        let mut listed: Vec<_> = rows
            .iter()
            .filter_map(|r| Some((r, t.get(r, "image")?)))
            .collect();
        listed.sort_by_key(|(r, _)| {
            let position = t.get(r, "imagePosition").and_then(|p| p.parse().ok());
            position.unwrap_or(u32::MAX)
        });
        let mut pictures = Vec::new();
        for (r, url) in listed {
            place(&mut pictures, url, t.text(r, "imageAltText"));
        }
        let single = rows
            .iter()
            .any(|r| t.says(r, "option1Value", "default title"));
        let options: Vec<String> = ["option1Name", "option2Name", "option3Name"]
            .iter()
            .map_while(|f| shared(f).map(str::to_owned))
            .filter(|_| !single)
            .collect();
        let is_variant = |r: &&Row| {
            ["option1Value", "sku", "price"]
                .iter()
                .any(|f| t.get(r, f).is_some())
        };
        let counts = t.table.file.columns.contains_key("tracker");
        let mut variants = Vec::new();
        for r in rows.iter().filter(is_variant) {
            let values: Vec<String> = ["option1Value", "option2Value", "option3Value"]
                .iter()
                .take(options.len())
                .map(|f| t.text(r, f).unwrap_or_default())
                .collect();
            let amount = t.number(r, "price");
            if amount.is_none() && t.get(r, "price").is_some() {
                let at = filled(format!("{title} {}", values.join(" / ")));
                notes.push(note("price_unreadable", at.unwrap_or_default()));
            }
            let tracking = match t.number(r, "stock") {
                _ if counts && t.get(r, "tracker").is_none() => Tracking::Untracked,
                Some(quantity) => Tracking::Tracked(sellable(quantity)),
                None => Tracking::Unknown,
            };
            variants.push(Variant {
                id: std::iter::once(handle)
                    .chain(values.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("/"),
                sku: t.text(r, "sku"),
                ean: t
                    .get(r, "barcode")
                    .map(|b| gtin(b).unwrap_or_else(|| b.into())),
                grams: t.number(r, "grams").filter(|g| !g.is_zero()),
                prices: amount
                    .map(|amount| Price {
                        currency: self.defaults.currency.clone(),
                        vat: match vat {
                            Vat::Excluded(_) if t.says(r, "taxable", "false") => {
                                Vat::Excluded(Some(Decimal::default()))
                            }
                            vat => vat,
                        },
                        amount,
                        regular: regular(amount, t.number(r, "compareAtPrice")),
                        sale_ends: None,
                    })
                    .into_iter()
                    .collect(),
                stock: Some(Stock {
                    tracking,
                    sell_when_out: t.says(r, "policy", "true") || t.says(r, "policy", "continue"),
                }),
                picture: t
                    .get(r, "variantImage")
                    .map(|url| place(&mut pictures, url, None)),
                values,
            });
        }
        let is = |f: &str, word: &str| shared(f).is_none_or(|v| v.eq_ignore_ascii_case(word));
        let public = is("status", "active") && is("published", "true");
        Ok(Record {
            id: handle.to_owned(),
            old_urls: vec![format!("/products/{handle}")],
            notes,
            data: Data::Product(Product {
                texts: vec![Text {
                    locale: self.defaults.locale.clone(),
                    title: Some(title.to_owned()),
                    slug: Some(handle.to_owned()),
                    html: shared("description").map(Into::into),
                    brief: None,
                    seo_title: shared("seoTitle").map(Into::into),
                    seo_description: shared("seoDescription").map(Into::into),
                }],
                brand: shared("vendor").map(Into::into),
                visibility: if public {
                    Visibility::Public
                } else {
                    Visibility::Hidden
                },
                categories: shared("type")
                    .map(|kind| CategoryRef::Path(vec![kind.to_owned()]))
                    .into_iter()
                    .collect(),
                parameters: vec![],
                options,
                pictures,
                variants,
            }),
        })
    }

    fn person(&self, t: &Cells<'_>, row: &Row) -> Result<(String, String), Note> {
        let email = t.get(row, "email").filter(|e| e.contains('@'));
        let email =
            email.ok_or_else(|| note("customer_without_email", self.at("customers", row)))?;
        let email = email.to_lowercase();
        let id = t.text(row, "customerId").unwrap_or_else(|| email.clone());
        Ok((id, email))
    }

    fn customer(&self, t: &Cells<'_>, rows: &[Row]) -> Result<Record, Note> {
        let row = &rows[0];
        let (id, email) = self.person(t, row)?;
        let name = [t.get(row, "firstName"), t.get(row, "lastName")];
        let name = filled(name.into_iter().flatten().collect::<Vec<_>>().join(" "));
        let address = t.address(row, "defaultAddress", "CountryCode");
        Ok(Record {
            id,
            old_urls: vec![],
            notes: vec![],
            data: Data::Customer(Customer {
                email,
                phone: t.text(row, "phone"),
                locale: None,
                addresses: address
                    .map(|a| Address {
                        name: name.clone(),
                        ..a
                    })
                    .into_iter()
                    .collect(),
                name,
            }),
        })
    }

    async fn marketing(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let agreed = |t: &Cells<'_>, rows: &[Row]| {
            let (id, email) = self.person(t, &rows[0])?;
            if !t.says(&rows[0], "accepts", "yes") {
                return Ok(None);
            }
            Ok(Some(Record {
                id,
                old_urls: vec![],
                notes: vec![],
                data: Data::Marketing(Marketing {
                    email,
                    locale: None,
                    decision: Decision::Unproven,
                }),
            }))
        };
        let batch = self.grouped("customers", "email", after, agreed).await?;
        Ok(Batch {
            skipped: vec![],
            ..batch
        })
    }

    fn order(&self, t: &Cells<'_>, rows: &[Row]) -> Result<Record, Note> {
        let head = &rows[0];
        let refused = |code: &str| note(code, self.at("orders", head));
        let number = t
            .get(head, "code")
            .ok_or_else(|| refused("row_incomplete"))?;
        let placed_at = t.get(head, "date").and_then(time);
        let total = t.number(head, "total").filter(|n| !n.is_negative());
        let discount = t.number(head, "discountAmount").filter(|d| !d.is_zero());
        let words = ["financialStatus", "fulfillmentStatus"].map(|f| t.get(head, f));
        let cancelled = t.get(head, "cancelledAt").is_some();
        let mut lines = Vec::new();
        for row in rows {
            let Some(name) = t.text(row, "itemName") else {
                continue;
            };
            let quantity = t.number(row, "itemAmount").unwrap_or(Decimal::from(1));
            let unit_price = t.number(row, "itemUnitPrice");
            let off = t.number(row, "lineitemDiscount").unwrap_or_default();
            lines.push(Line {
                product: None,
                sku: t.text(row, "lineitemSku"),
                name,
                quantity,
                total: unit_price
                    .filter(|_| discount.is_none())
                    .and_then(|unit| unit.times(quantity)?.minus(off)),
                unit_price,
            });
        }
        Ok(Record {
            id: t.text(head, "id").unwrap_or_else(|| number.to_owned()),
            old_urls: vec![],
            notes: unfinished(words, cancelled)
                .then(|| note("order_open", number))
                .into_iter()
                .collect(),
            data: Data::Order(Box::new(Order {
                number: number.to_owned(),
                placed_at: placed_at.ok_or_else(|| refused("order_date_unreadable"))?,
                customer: None,
                email: t.get(head, "email").map(str::to_lowercase),
                phone: t.text(head, "phone"),
                status: status(words, cancelled),
                currency: t
                    .text(head, "currency")
                    .unwrap_or_else(|| self.defaults.currency.clone()),
                total: total.ok_or_else(|| refused("order_total_unreadable"))?,
                tax: t.number(head, "taxes"),
                discount,
                shipping: t.text(head, "shippingMethod").map(|name| Charge {
                    name,
                    amount: t.number(head, "shipping"),
                }),
                payment: t
                    .text(head, "paymentMethod")
                    .map(|name| Charge { name, amount: None }),
                lines,
                refunds: t
                    .number(head, "refundedAmount")
                    .filter(|a| !a.is_zero())
                    .map(|amount| Refund {
                        at: None,
                        amount,
                        reason: None,
                    })
                    .into_iter()
                    .collect(),
                billing: t.address(head, "billing", "Country"),
                delivery: t.address(head, "shipping", "Country"),
                note: t.text(head, "notes"),
            })),
        })
    }

    async fn redirects(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("redirects") else {
            return Ok(Batch::default());
        };
        let table = Table { file };
        let rows = self.stored("redirects", file).all().await?;
        let mut skipped = Vec::new();
        let mut all = Vec::new();
        for row in &rows {
            match (table.get(row, "fromUrl"), table.get(row, "toUrl")) {
                (Some(from), Some(to)) => all.push(Redirect {
                    from: from.to_owned(),
                    to: to.to_owned(),
                }),
                _ => skipped.push(note("row_incomplete", self.at("redirects", row))),
            }
        }
        let total = all.len() as u64;
        let ordered = redirects::in_order(all);
        let circles = ordered.circles.iter();
        skipped.extend(circles.map(|r| note("redirect_circle", r.from.as_str())));
        let (shown, next) = page(&ordered.targets_first, after);
        Ok(Batch {
            records: shown.iter().map(redirect).collect(),
            skipped: if after.is_none() { skipped } else { vec![] },
            total: Some(total),
            next,
        })
    }
}

pub(super) fn redirect(r: &Redirect) -> Record {
    Record {
        id: r.from.clone(),
        old_urls: vec![],
        notes: vec![],
        data: Data::Redirect(r.clone()),
    }
}

impl Reader for Files {
    fn parts(&self) -> Vec<Part> {
        let mut parts: Vec<Part> = FILES
            .iter()
            .filter(|k| self.file(k.name).is_some())
            .map(|k| k.part)
            .collect();
        let accepts = self.file("customers");
        if accepts.is_some_and(|f| f.columns.contains_key("accepts")) {
            parts.push(Part::Marketing);
        }
        parts.sort();
        parts
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let after = cursor.after.as_deref();
        match cursor.part {
            Part::Products => {
                let product = |t: &Cells<'_>, rows: &[Row]| self.product(t, rows).map(Some);
                self.grouped("products", "handle", after, product).await
            }
            Part::Customers => {
                let customer = |t: &Cells<'_>, rows: &[Row]| self.customer(t, rows).map(Some);
                self.grouped("customers", "email", after, customer).await
            }
            Part::Marketing => self.marketing(after).await,
            Part::Orders => {
                let order = |t: &Cells<'_>, rows: &[Row]| self.order(t, rows).map(Some);
                self.grouped("orders", "code", after, order).await
            }
            Part::Redirects => self.redirects(after).await,
            _ => Ok(Batch::default()),
        }
    }
}
