//! What a reader says about the old shop. `None` always means "the old shop did not say", never
//! "clear it". Ids and codes are strings and keep their leading zeros.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::decimal::Decimal;

/// The entity's id in the old shop, unique within the shop and the kind of record.
pub type SourceId = String;
pub type At = DateTime<Utc>;

/// Something left out or assumed, for the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Note {
    /// Stable snake_case; the admin translates it.
    pub code: String,
    pub field: Option<String>,
    /// Where a person finds it in the old shop: a file and line, a product's name, a number.
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: SourceId,
    /// Addresses the entity had: absolute, or a path of the old shop.
    #[serde(default)]
    pub old_urls: Vec<String>,
    #[serde(default)]
    pub notes: Vec<Note>,
    pub data: Data,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Data {
    Category(Category),
    Product(Product),
    Customer(Customer),
    Marketing(Marketing),
    Order(Box<Order>),
    Page(Page),
    Menu(Menu),
    Coupon(Coupon),
    Review(Review),
    Redirect(Redirect),
}

/// The words of an entity in one language. The first `Text` of an entity is in the old shop's main
/// language and has a title; the others hold only what is translated.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Text {
    pub locale: String,
    pub title: Option<String>,
    pub slug: Option<String>,
    /// As in the old shop; the writer copies its pictures, rewrites its links and sanitizes it.
    pub html: Option<String>,
    /// A product's short description, a page's excerpt.
    pub brief: Option<String>,
    pub seo_title: Option<String>,
    pub seo_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub url: String,
    pub alt: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Hidden,
    /// Only for some visitors (signed in, wholesale). Never published here.
    Restricted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Category {
    /// Arrives before its children.
    pub parent: Option<SourceId>,
    pub texts: Vec<Text>,
    pub image: Option<Picture>,
    pub position: Option<i32>,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryRef {
    Id(SourceId),
    /// Names from the root down, when the source knows no id.
    Path(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Product {
    pub texts: Vec<Text>,
    pub brand: Option<String>,
    pub visibility: Visibility,
    /// The main category first.
    pub categories: Vec<CategoryRef>,
    /// Name and value, shown on the product page; not the options.
    pub parameters: Vec<(String, String)>,
    /// Names of the options; `Variant::values` has one value for each, in the same order.
    pub options: Vec<String>,
    /// In display order, without doubles, with the pictures of variants.
    pub pictures: Vec<Picture>,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub id: SourceId,
    pub sku: Option<String>,
    pub ean: Option<String>,
    pub values: Vec<String>,
    pub grams: Option<Decimal>,
    pub prices: Vec<Price>,
    pub stock: Option<Stock>,
    /// Index into `Product::pictures`.
    pub picture: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vat {
    Included,
    /// Included, and the old shop names the rate: the product keeps a reduced rate here.
    IncludedAt(Decimal),
    /// The rate, when the old shop names it; else the standard rate of the market's country.
    Excluded(Option<Decimal>),
}

/// What a customer pays in the old shop at the moment of reading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub currency: String,
    pub vat: Vat,
    /// The price of today: the sale price while a sale runs.
    pub amount: Decimal,
    /// The price without the sale, when a sale runs. Goes to the report, not to the shop.
    pub regular: Option<Decimal>,
    pub sale_ends: Option<At>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tracking {
    /// `quantity` is what can be sold now, over all chosen places, without reserved pieces.
    Tracked(Decimal),
    /// The old shop sells it without counting.
    Untracked,
    /// The variants share one number; it must not be given to each of them.
    Shared(Decimal),
    /// The old shop counts it, the number is missing. Never sold as unlimited.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stock {
    pub tracking: Tracking,
    pub sell_when_out: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub company: Option<String>,
    pub company_id: Option<String>,
    pub vat_id: Option<String>,
    /// Street with the house number, and the second line.
    pub street: Option<String>,
    pub city: Option<String>,
    pub postal_code: Option<String>,
    /// ISO 3166-1 alpha-2.
    pub country: Option<String>,
    pub phone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Customer {
    pub email: String,
    pub name: Option<String>,
    pub phone: Option<String>,
    pub locale: Option<String>,
    /// The default address first.
    pub addresses: Vec<Address>,
}

/// A decision about newsletters. Registration or an order is not one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marketing {
    pub email: String,
    pub locale: Option<String>,
    pub decision: Decision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Agreed, with the evidence the old shop keeps.
    Granted { at: At, source: String },
    /// Said no, or unsubscribed. Always wins over a grant.
    Refused { at: Option<At> },
    /// On a list without evidence: never marketable, counted in the report.
    Unproven,
}

/// A finished order, for the archive. Amounts are in `currency`, as the old shop states them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub number: String,
    pub placed_at: At,
    pub customer: Option<SourceId>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// The old shop's words.
    pub status: Option<String>,
    pub currency: String,
    /// With VAT, before refunds.
    pub total: Decimal,
    pub tax: Option<Decimal>,
    pub discount: Option<Decimal>,
    pub shipping: Option<Charge>,
    pub payment: Option<Charge>,
    /// Goods only.
    pub lines: Vec<Line>,
    pub refunds: Vec<Refund>,
    pub billing: Option<Address>,
    pub delivery: Option<Address>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Charge {
    pub name: String,
    pub amount: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub product: Option<SourceId>,
    pub sku: Option<String>,
    pub name: String,
    pub quantity: Decimal,
    /// What the customer paid for the whole line, after discounts.
    pub total: Option<Decimal>,
    pub unit_price: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refund {
    pub at: Option<At>,
    /// Positive.
    pub amount: Decimal,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageKind {
    Page,
    BlogPost,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub kind: PageKind,
    pub texts: Vec<Text>,
    /// `None` is a draft; a later moment is a scheduled page.
    pub published_at: Option<At>,
    pub image: Option<Picture>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Main,
    Footer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    pub place: Place,
    pub items: Vec<MenuItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MenuItem {
    /// Locale to words.
    pub labels: BTreeMap<String, String>,
    pub target: Target,
    pub children: Vec<MenuItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Home,
    Product(SourceId),
    Category(SourceId),
    Page(SourceId),
    Url(String),
}

/// Only a code whose whole rule is stated here. A reader that meets any other condition
/// (products, groups, first order, combination) leaves the code out with a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coupon {
    pub code: String,
    pub benefit: Benefit,
    /// For `Benefit::Fixed` and `minimum`.
    pub currency: Option<String>,
    pub minimum: Option<Decimal>,
    pub starts_at: Option<At>,
    pub ends_at: Option<At>,
    /// What is left of it, not what it was.
    pub uses_left: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Benefit {
    Percent(Decimal),
    Fixed(Decimal),
    FreeShipping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub product: SourceId,
    pub author: String,
    pub locale: Option<String>,
    /// 1 to 5.
    pub rating: u8,
    pub title: Option<String>,
    /// May hold HTML; the writer keeps the text.
    pub body: String,
    pub written_at: At,
}

/// A redirect the old shop already had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redirect {
    pub from: String,
    pub to: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_survives_staging() {
        let record = Record {
            id: "0006-B".into(),
            old_urls: vec!["/hrnek/".into()],
            notes: vec![],
            data: Data::Product(Product {
                texts: vec![Text {
                    locale: "cs".into(),
                    title: Some("Hrnek".into()),
                    ..Text::default()
                }],
                brand: None,
                visibility: Visibility::Public,
                categories: vec![CategoryRef::Path(vec!["Kuchyň".into(), "Hrnky".into()])],
                parameters: vec![("Materiál".into(), "Keramika".into())],
                options: vec!["Barva".into()],
                pictures: vec![],
                variants: vec![Variant {
                    id: "0006-B/M".into(),
                    sku: Some("0006-B/M".into()),
                    ean: None,
                    values: vec!["Modrá".into()],
                    grams: Decimal::parse("320"),
                    prices: vec![Price {
                        currency: "CZK".into(),
                        vat: Vat::Excluded(Decimal::parse("21")),
                        amount: Decimal::parse("239.67").unwrap(),
                        regular: None,
                        sale_ends: None,
                    }],
                    stock: Some(Stock {
                        tracking: Tracking::Tracked(Decimal::parse("6").unwrap()),
                        sell_when_out: false,
                    }),
                    picture: None,
                }],
            }),
        };
        let line = serde_json::to_string(&record).unwrap();
        assert!(line.contains(r#""data":{"product":{"#), "{line}");
        assert_eq!(serde_json::from_str::<Record>(&line).unwrap(), record);
    }
}
