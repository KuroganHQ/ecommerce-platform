//! Shoptet: the files its admin gives out, uploaded or behind their permanent links. An ordinary
//! merchant gets no API key. Column names come from Shoptet's help where it lists them; an order
//! file is not documented, so what is not recognized there is matched by the merchant.

mod people;
mod products;
mod words;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use object_store::path::Path;
use platform::storage::Storage;
use uuid::Uuid;

use super::decimal::Decimal;
use super::html::OldShop;
use super::reader::{Batch, Cursor, Part, ReadError, Reader};
use super::record::{
    Category, Data, Decision, Marketing, Note, Record, Redirect, Text, Visibility,
};
use super::redirects;
use super::source::{Defaults, FileKind};
use super::stage;
use super::tabular::{Column, Format, MoveFile, Row, Stored, Table, column, note, required};

const MAX_BATCH: usize = 500;

pub const FILES: &[FileKind] = &[
    FileKind {
        name: "categories",
        part: Part::Categories,
        xml: false,
        columns: CATEGORIES,
    },
    FileKind {
        name: "products",
        part: Part::Products,
        xml: true,
        columns: products::COLUMNS,
    },
    FileKind {
        name: "customers",
        part: Part::Customers,
        xml: false,
        columns: people::CUSTOMERS,
    },
    FileKind {
        name: "unsubscribed",
        part: Part::Marketing,
        xml: false,
        columns: LIST,
    },
    FileKind {
        name: "newsletter",
        part: Part::Marketing,
        xml: false,
        columns: LIST,
    },
    FileKind {
        name: "orders",
        part: Part::Orders,
        xml: false,
        columns: people::ORDERS,
    },
    FileKind {
        name: "coupons",
        part: Part::Coupons,
        xml: false,
        columns: COUPONS,
    },
    FileKind {
        name: "redirects",
        part: Part::Redirects,
        xml: false,
        columns: REDIRECTS,
    },
];

const CATEGORIES: &[Column] = &[
    required("id", &[]),
    required("title", &["název"]),
    column("parentId", &[]),
    column("parentUrl", &[]),
    column("visible", &[]),
    column("access", &[]),
    column("priority", &[]),
    column("url", &[]),
    column("topDescription", &[]),
    column("bottomDescription", &[]),
    column("metaTitle", &[]),
    column("metaDescription", &[]),
];

const LIST: &[Column] = &[
    required("email", &["E-mail", "E-mailová adresa"]),
    column(
        "date",
        &["registrationDate", "added", "unsubscribedAt", "Datum"],
    ),
];

const COUPONS: &[Column] = &[required("code", &["Kód", "Kód kupónu"])];

const REDIRECTS: &[Column] = &[
    required("fromUrl", &["Původní URL", "from"]),
    required("toUrl", &["Nová URL", "to"]),
];

pub struct Files {
    pub storage: Storage,
    pub tenant: Uuid,
    pub id: Uuid,
    pub files: BTreeMap<String, MoveFile>,
    pub shop: OldShop,
    pub defaults: Defaults,
}

fn yes(v: Option<&str>) -> Option<bool> {
    match v?.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "ano" | "áno" => Some(true),
        "0" | "false" | "no" | "ne" | "nie" => Some(false),
        _ => None,
    }
}

/// An amount or quantity with a decimal comma or point.
fn number(v: &str) -> Option<Decimal> {
    Decimal::parse_comma(v)
}

fn owned(v: Option<&str>) -> Option<String> {
    v.map(str::to_owned)
}

impl Files {
    fn stored<'a>(&'a self, kind: &str, file: &'a MoveFile) -> Stored<'a> {
        let key: Path = stage::file_key(self.tenant, self.id, kind);
        Stored {
            storage: &self.storage,
            key,
            file,
        }
    }

    fn file(&self, kind: &str) -> Option<&MoveFile> {
        self.files.get(kind).filter(|f| f.checked)
    }

    fn at(&self, kind: &str, row: &Row) -> String {
        let name = self.file(kind).and_then(|f| f.name.as_deref());
        format!("{}:{}", name.unwrap_or(kind), row.line)
    }

    /// A moment in the shop's local time. `None` when unreadable or in the future.
    fn moment(&self, v: Option<&str>) -> Option<DateTime<Utc>> {
        crate::portability::table::past_time(v?, self.defaults.now).ok()
    }

    async fn categories(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("categories") else {
            return Ok(Batch::default());
        };
        let table = Table { file };
        let rows = self.stored("categories", file).all().await?;
        let by_url: BTreeMap<&str, &str> = rows
            .iter()
            .filter_map(|r| Some((table.get(r, "url")?, table.get(r, "id")?)))
            .collect();
        let parent = |r: &Row| {
            let id = table.get(r, "parentId").filter(|p| *p != "0");
            id.or_else(|| by_url.get(table.get(r, "parentUrl")?).copied())
                .map(str::to_owned)
        };
        let mut children: BTreeMap<Option<String>, Vec<&Row>> = BTreeMap::new();
        let ids: std::collections::BTreeSet<&str> =
            rows.iter().filter_map(|r| table.get(r, "id")).collect();
        for r in &rows {
            // A parent that is not in the file: the category moves to the top.
            let parent = parent(r).filter(|p| ids.contains(p.as_str()));
            children.entry(parent).or_default().push(r);
        }
        for siblings in children.values_mut() {
            siblings.sort_by_key(|r| {
                let priority = table.get(r, "priority").and_then(|p| p.parse::<i64>().ok());
                (priority.unwrap_or(i64::MAX), r.line)
            });
        }
        let mut level = children.remove(&None).unwrap_or_default();
        let mut sorted: Vec<&Row> = Vec::new();
        while !level.is_empty() {
            let below = level
                .iter()
                .filter_map(|r| table.get(r, "id"))
                .flat_map(|id| children.remove(&Some(id.to_owned())).unwrap_or_default())
                .collect();
            sorted.append(&mut level);
            level = below;
        }
        let mut batch = Batch {
            total: Some(rows.len() as u64),
            ..Batch::default()
        };
        // Rows whose parents only lead to each other.
        if after.is_none() {
            let circles = children.into_values().flatten();
            batch.skipped = circles
                .map(|r| note("category_circle", self.at("categories", r)))
                .collect();
        }
        let (rows, next) = page(&sorted, after);
        batch.next = next;
        for row in rows {
            let (Some(id), Some(title)) = (table.get(row, "id"), table.get(row, "title")) else {
                let missing = note("row_incomplete", self.at("categories", row));
                batch.skipped.push(missing);
                continue;
            };
            let html: Vec<&str> = ["topDescription", "bottomDescription"]
                .iter()
                .filter_map(|f| table.get(row, f))
                .collect();
            let visibility = match (yes(table.get(row, "visible")), table.get(row, "access")) {
                (Some(false), _) => Visibility::Hidden,
                (_, None | Some("1" | "0" | "all" | "public")) => Visibility::Public,
                _ => Visibility::Restricted,
            };
            let slug = owned(table.get(row, "url")).map(|u| u.trim_matches('/').to_owned());
            batch.records.push(Record {
                id: id.to_owned(),
                old_urls: slug.iter().map(|s| format!("/{s}/")).collect(),
                notes: Vec::new(),
                data: Data::Category(Category {
                    parent: parent(row).filter(|p| ids.contains(p.as_str())),
                    texts: vec![Text {
                        locale: self.defaults.locale.clone(),
                        title: Some(title.to_owned()),
                        slug,
                        html: (!html.is_empty()).then(|| html.join("\n")),
                        brief: None,
                        seo_title: owned(table.get(row, "metaTitle")),
                        seo_description: owned(table.get(row, "metaDescription")),
                    }],
                    image: None,
                    position: None,
                    visibility,
                }),
            });
        }
        Ok(batch)
    }

    /// The unsubscribed come before the list, so a refusal is known when a name on it is met.
    async fn marketing(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (kind, after) = match after.and_then(|a| a.split_once('|')) {
            Some((kind, rest)) => (kind, Some(rest).filter(|r| !r.is_empty())),
            None => ("unsubscribed", None),
        };
        let refused = kind == "unsubscribed";
        let then = refused.then(|| "newsletter|".to_owned());
        let Some(file) = self.file(kind) else {
            return Ok(Batch {
                next: then,
                ..Batch::default()
            });
        };
        let table = Table { file };
        let part = self
            .stored(kind, file)
            .groups(after, MAX_BATCH, |_, _, _| false)
            .await?;
        let mut batch = Batch {
            next: part.next.map(|n| format!("{kind}|{n}")).or(then),
            ..Batch::default()
        };
        for row in part.items.into_iter().flatten() {
            let Some(email) = table.get(&row, "email").filter(|e| e.contains('@')) else {
                batch
                    .skipped
                    .push(note("row_incomplete", self.at(kind, &row)));
                continue;
            };
            let decision = if refused {
                Decision::Refused {
                    at: self.moment(table.get(&row, "date")),
                }
            } else {
                Decision::Unproven
            };
            let email = email.to_lowercase();
            batch.records.push(Record {
                id: email.clone(),
                old_urls: Vec::new(),
                notes: Vec::new(),
                data: Data::Marketing(Marketing {
                    email,
                    locale: None,
                    decision,
                }),
            });
        }
        Ok(batch)
    }

    /// The rules of a code live in a template that no export names: every code is listed.
    async fn coupons(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("coupons") else {
            return Ok(Batch::default());
        };
        let table = Table { file };
        let part = self
            .stored("coupons", file)
            .groups(after, MAX_BATCH, |_, _, _| false)
            .await?;
        Ok(Batch {
            skipped: part
                .items
                .iter()
                .flatten()
                .filter_map(|r| table.get(r, "code"))
                .map(|code| note("coupon_rule_unknown", code))
                .collect(),
            next: part.next,
            ..Batch::default()
        })
    }

    async fn redirects(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("redirects") else {
            return Ok(Batch::default());
        };
        let table = Table { file };
        let rows = self.stored("redirects", file).all().await?;
        let all: Vec<Redirect> = rows
            .iter()
            .filter_map(|r| {
                Some(Redirect {
                    from: table.get(r, "fromUrl")?.to_owned(),
                    to: table.get(r, "toUrl")?.to_owned(),
                })
            })
            .collect();
        let total = all.len() as u64;
        let (sorted, circles) = redirects::in_order(all);
        let (page, next) = page(&sorted, after);
        Ok(Batch {
            records: page
                .iter()
                .map(|r| Record {
                    id: r.from.clone(),
                    old_urls: Vec::new(),
                    notes: Vec::new(),
                    data: Data::Redirect(r.clone()),
                })
                .collect(),
            skipped: circles
                .iter()
                .filter(|_| after.is_none())
                .map(|r| note("redirect_circle", r.from.as_str()))
                .collect(),
            total: Some(total),
            next,
        })
    }
}

fn page<'a, T>(all: &'a [T], after: Option<&str>) -> (&'a [T], Option<String>) {
    let from = after
        .and_then(|a| a.parse::<usize>().ok())
        .unwrap_or(0)
        .min(all.len());
    let to = (from + MAX_BATCH).min(all.len());
    (&all[from..to], (to < all.len()).then(|| to.to_string()))
}

impl Reader for Files {
    fn parts(&self) -> Vec<Part> {
        let mut parts: Vec<Part> = FILES
            .iter()
            .filter(|k| self.file(k.name).is_some())
            .map(|k| k.part)
            .collect();
        parts.sort();
        parts.dedup();
        parts
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let after = cursor.after.as_deref();
        match cursor.part {
            Part::Categories => self.categories(after).await,
            Part::Products => match self.file("products") {
                Some(file) if file.format == Format::Xml => self.products_xml(file, after).await,
                Some(file) => self.products_csv(file, after).await,
                None => Ok(Batch::default()),
            },
            Part::Customers => self.customers(after).await,
            Part::Marketing => self.marketing(after).await,
            Part::Orders => self.orders(after).await,
            Part::Coupons => self.coupons(after).await,
            Part::Redirects => self.redirects(after).await,
            Part::Pages | Part::Menus | Part::Reviews => Ok(Batch::default()),
        }
    }
}

fn said(code: &str, field: &str, at: &str) -> Note {
    Note {
        code: code.into(),
        field: Some(field.into()),
        at: at.into(),
    }
}
