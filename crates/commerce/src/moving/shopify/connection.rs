use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use platform::http::SafeClient;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use super::client::{Access, CUSTOMER_DATA, Client, Query};
use super::files::redirect;
use super::{filled, place, regular, sellable, status, unfinished};
use crate::catalog::products::MAX_VARIANTS;
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    Address, At, Benefit, Category, CategoryRef, Charge, Coupon, Customer, Data, Decision, Line,
    Marketing, Menu, MenuItem, Order, Page, PageKind, Picture, Place, Price, Product, Record,
    Redirect, Refund, SourceId, Stock, Target, Text, Tracking, Variant, Vat, Visibility,
};
use crate::moving::redirects;
use crate::moving::source::{Connected, StockPlace};
use crate::moving::tabular::note;
use crate::portability::shopify::gtin;

pub const SCOPES: [&str; 12] = [
    "read_all_orders",
    "read_content",
    "read_customers",
    "read_discounts",
    "read_inventory",
    "read_locales",
    "read_locations",
    "read_online_store_navigation",
    "read_orders",
    "read_products",
    "read_publications",
    "read_translations",
];
const BLOG: &str = "/blog";
const ALL_ORDERS: &str = "read_all_orders";
/// The batch after the last order of a key that sees only the last 60 days.
const OLDER: &str = "older";
const CONDITION: &str = "coupon_condition";
const MAX_IDS: usize = 250;
const FULL: usize = 250;
const TURN: Duration = Duration::from_secs(8);

macro_rules! query {
    ($name:literal) => {
        &Query {
            name: $name,
            text: include_str!(concat!("queries/", $name, ".graphql")),
        }
    };
}

pub struct Connection {
    client: Client,
    places: Vec<SourceId>,
    setup: OnceCell<Setup>,
    listed: OnceCell<Vec<StockPlace>>,
}

struct Setup {
    currency: String,
    taxes_included: bool,
    locale: String,
    others: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    nodes: Vec<T>,
    #[serde(default)]
    page_info: PageInfo,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Count {
    count: u64,
    precision: String,
}

#[derive(Deserialize)]
struct Root<T> {
    count: Option<Count>,
    page: List<T>,
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

/// `102` of `gid://shopify/Product/102`, as the files of the admin write it.
fn number(gid: &str) -> SourceId {
    gid.rsplit('/').next().unwrap_or(gid).to_owned()
}

fn gid(kind: &str, number: &str) -> String {
    format!("gid://shopify/{kind}/{number}")
}

#[derive(Deserialize)]
struct Words {
    title: Option<String>,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    url: String,
    alt_text: Option<String>,
}

impl From<Image> for Picture {
    fn from(image: Image) -> Self {
        Self {
            url: image.url,
            alt: image.alt_text.and_then(filled),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Collection {
    id: String,
    handle: String,
    title: String,
    description_html: String,
    seo: Words,
    image: Option<Image>,
    sources: Vec<Value>,
    resource_publications_count: Option<Published>,
}

#[derive(Deserialize)]
struct Published {
    count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopProduct {
    id: String,
    handle: String,
    title: String,
    description_html: String,
    vendor: String,
    status: String,
    is_gift_card: bool,
    online_store_url: Option<String>,
    has_only_default_variant: bool,
    seo: Words,
    options: Vec<OptionName>,
    collections: List<InCollection>,
    media: List<Medium>,
    variants: List<ShopVariant>,
}

#[derive(Deserialize)]
struct InCollection {
    id: String,
    handle: String,
}

#[derive(Deserialize)]
struct OptionName {
    name: String,
}

#[derive(Deserialize)]
struct Medium {
    id: String,
    image: Option<Image>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopVariant {
    id: String,
    sku: Option<String>,
    barcode: Option<String>,
    price: Decimal,
    compare_at_price: Option<Decimal>,
    taxable: bool,
    inventory_policy: String,
    inventory_quantity: Option<i32>,
    selected_options: Vec<OptionValue>,
    media: List<Id>,
    inventory_item: InventoryItem,
}

#[derive(Deserialize)]
struct OptionValue {
    value: String,
}

#[derive(Deserialize)]
struct InventoryItem {
    tracked: bool,
    measurement: Measurement,
}

#[derive(Deserialize)]
struct Measurement {
    weight: Option<Weight>,
}

#[derive(Deserialize)]
struct Weight {
    value: serde_json::Number,
    unit: String,
}

impl Weight {
    fn grams(&self) -> Option<Decimal> {
        let grams = match self.unit.as_str() {
            "GRAMS" => "1",
            "KILOGRAMS" => "1000",
            "OUNCES" => "28.3495",
            "POUNDS" => "453.592",
            _ => return None,
        };
        let value = Decimal::parse(&self.value.to_string())?;
        value.times(Decimal::parse(grams)?).filter(|g| !g.is_zero())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    id: String,
    first_name: Option<String>,
    last_name: Option<String>,
    locale: String,
    default_email_address: Option<Email>,
    default_phone_number: Option<Phone>,
    default_address: Option<Id>,
    #[serde(default = "nothing")]
    addresses_v2: List<PersonAddress>,
}

fn nothing<T>() -> List<T> {
    List {
        nodes: Vec::new(),
        page_info: PageInfo::default(),
    }
}

impl Person {
    fn name(&self) -> Option<String> {
        let parts = [&self.first_name, &self.last_name];
        let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
        filled(parts.join(" "))
    }

    fn phone(&self) -> Option<String> {
        let phone = self.default_phone_number.as_ref()?;
        filled(&phone.phone_number)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Email {
    email_address: String,
    marketing_state: Option<String>,
    marketing_opt_in_level: Option<String>,
    marketing_updated_at: Option<At>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Phone {
    phone_number: String,
}

#[derive(Deserialize)]
struct PersonAddress {
    id: String,
    #[serde(flatten)]
    address: ShopAddress,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopAddress {
    name: Option<String>,
    company: Option<String>,
    address1: Option<String>,
    address2: Option<String>,
    city: Option<String>,
    zip: Option<String>,
    country_code_v2: Option<String>,
    phone: Option<String>,
}

impl From<ShopAddress> for Address {
    fn from(a: ShopAddress) -> Self {
        let street = [a.address1, a.address2];
        let street: Vec<String> = street.into_iter().flatten().filter_map(filled).collect();
        Self {
            name: a.name.and_then(filled),
            company: a.company.and_then(filled),
            company_id: None,
            vat_id: None,
            street: filled(street.join(", ")),
            city: a.city.and_then(filled),
            postal_code: a.zip.and_then(filled),
            country: a.country_code_v2,
            phone: a.phone.and_then(filled),
        }
    }
}

fn nowhere(mut has: impl Iterator<Item = bool>) -> bool {
    has.next() == Some(false) && !has.any(|h| h)
}

/// Whether the first page lacks an e-mail, a name or a street everywhere one belongs.
fn withholds(people: &[Person]) -> bool {
    let addresses = || people.iter().flat_map(|p| &p.addresses_v2.nodes);
    nowhere(people.iter().map(|p| p.default_email_address.is_some()))
        || nowhere(addresses().map(|a| a.address.name.is_some()))
        || nowhere(addresses().map(|a| a.address.address1.is_some()))
}

impl ShopOrder {
    fn names_somebody(&self) -> bool {
        let mut addresses = self.billing_address.iter().chain(&self.shipping_address);
        self.email.is_some() || self.phone.is_some() || addresses.any(|a| a.name.is_some())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Money {
    shop_money: Amount,
}

#[derive(Deserialize)]
struct Amount {
    amount: Decimal,
}

impl Money {
    fn amount(&self) -> Decimal {
        self.shop_money.amount
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopOrder {
    id: String,
    name: String,
    test: bool,
    processed_at: At,
    cancelled_at: Option<At>,
    display_financial_status: Option<String>,
    display_fulfillment_status: String,
    email: Option<String>,
    phone: Option<String>,
    note: Option<String>,
    currency_code: String,
    payment_gateway_names: Vec<String>,
    customer: Option<Id>,
    billing_address: Option<ShopAddress>,
    shipping_address: Option<ShopAddress>,
    total_price_set: Money,
    total_tax_set: Option<Money>,
    total_discounts_set: Option<Money>,
    shipping_line: Option<ShippingLine>,
    refunds: Vec<ShopRefund>,
    line_items: List<ShopLine>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShippingLine {
    title: String,
    discounted_price_set: Money,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopRefund {
    created_at: Option<At>,
    note: Option<String>,
    total_refunded_set: Money,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopLine {
    name: String,
    sku: Option<String>,
    quantity: i32,
    product: Option<Id>,
    original_unit_price_set: Money,
    discount_allocations: Vec<Allocation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Allocation {
    allocated_amount_set: Money,
}

impl From<ShopLine> for Line {
    fn from(l: ShopLine) -> Self {
        let unit = l.original_unit_price_set.amount();
        let quantity = Decimal::from(l.quantity);
        let off = l.discount_allocations.iter();
        let total = off
            .map(|a| a.allocated_amount_set.amount())
            .try_fold(unit.times(quantity), |left, off| Some(left?.minus(off)))
            .flatten();
        Self {
            product: l.product.map(|p| number(&p.id)),
            sku: l.sku.and_then(filled),
            name: l.name,
            quantity,
            total,
            unit_price: Some(unit),
        }
    }
}

#[derive(Deserialize)]
struct Metafield {
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShopPage {
    id: String,
    handle: String,
    title: String,
    body: String,
    summary: Option<String>,
    published_at: Option<At>,
    blog: Option<Blog>,
    image: Option<Image>,
    seo_title: Option<Metafield>,
    seo_description: Option<Metafield>,
}

#[derive(Deserialize)]
struct Blog {
    handle: String,
}

#[derive(Deserialize)]
struct ShopMenu {
    id: String,
    handle: String,
    title: String,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    title: String,
    r#type: String,
    url: Option<String>,
    resource_id: Option<String>,
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Discount {
    id: String,
    discount: Rule,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    #[serde(rename = "__typename")]
    kind: String,
    title: String,
    #[serde(flatten)]
    code: Option<CodeRule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeRule {
    status: String,
    starts_at: At,
    ends_at: Option<At>,
    usage_limit: Option<u32>,
    applies_once_per_customer: bool,
    applies_on_one_time_purchase: Option<bool>,
    combines_with: BTreeMap<String, bool>,
    context: Kind,
    minimum_requirement: Option<Minimum>,
    customer_gets: Option<Gets>,
    destination_selection: Option<Kind>,
    maximum_shipping_price: Option<Amount>,
    codes: List<Code>,
}

#[derive(Deserialize)]
struct Kind {
    #[serde(rename = "__typename")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Minimum {
    greater_than_or_equal_to_subtotal: Option<Priced>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Priced {
    amount: Decimal,
    currency_code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gets {
    applies_on_one_time_purchase: bool,
    items: Kind,
    value: Worth,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Worth {
    percentage: Option<f64>,
    amount: Option<Priced>,
    applies_on_each_item: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Code {
    code: String,
    async_usage_count: u32,
}

fn understood(kind: &str, r: &CodeRule) -> Result<(Benefit, Option<String>), &'static str> {
    match r.status.as_str() {
        "EXPIRED" => return Err("coupon_over"),
        "ACTIVE" | "SCHEDULED" => {}
        _ => return Err(CONDITION),
    }
    if r.applies_once_per_customer {
        return Err(CONDITION);
    }
    if r.context.kind != "DiscountBuyerSelectionAll" {
        return Err(CONDITION);
    }
    if r.combines_with.values().any(|c| *c) {
        return Err(CONDITION);
    }
    if r.codes.page_info.has_next_page {
        return Err(CONDITION);
    }
    let minimum = match &r.minimum_requirement {
        Some(m) => {
            let m = m.greater_than_or_equal_to_subtotal.as_ref();
            Some(m.ok_or(CONDITION)?)
        }
        None => None,
    };
    let currency = minimum.map(|m| m.currency_code.clone());
    if kind == "DiscountCodeFreeShipping" {
        let everywhere = r
            .destination_selection
            .as_ref()
            .is_some_and(|d| d.kind == "DiscountCountryAll");
        let plain = everywhere
            && r.maximum_shipping_price.is_none()
            && r.applies_on_one_time_purchase == Some(true);
        return if plain {
            Ok((Benefit::FreeShipping, currency))
        } else {
            Err(CONDITION)
        };
    }
    let gets = r.customer_gets.as_ref().ok_or(CONDITION)?;
    if gets.items.kind != "AllDiscountItems" || !gets.applies_on_one_time_purchase {
        return Err(CONDITION);
    }
    match (&gets.value.percentage, &gets.value.amount) {
        (Some(share), None) => {
            let percent = Decimal::parse(&format!("{:.2}", share * 100.0));
            let percent = percent.filter(|p| !p.is_zero()).ok_or(CONDITION)?;
            Ok((Benefit::Percent(percent), currency))
        }
        (None, Some(off)) if gets.value.applies_on_each_item == Some(false) => {
            Ok((Benefit::Fixed(off.amount), Some(off.currency_code.clone())))
        }
        (None, Some(_)) => Err(CONDITION),
        _ => Err(CONDITION),
    }
}

#[derive(Deserialize)]
struct ShopRedirect {
    id: String,
    path: String,
    target: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Translated {
    resource_id: String,
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    key: String,
    value: Option<String>,
}

impl Translated {
    fn text(self, locale: &str) -> Option<Text> {
        let mut text = Text {
            locale: locale.into(),
            ..Text::default()
        };
        for t in self.translations {
            let Some(value) = t.value.and_then(filled) else {
                continue;
            };
            let field = match t.key.as_str() {
                "title" => &mut text.title,
                "handle" => &mut text.slug,
                "body_html" => &mut text.html,
                "summary_html" => &mut text.brief,
                "meta_title" => &mut text.seo_title,
                "meta_description" => &mut text.seo_description,
                _ => continue,
            };
            *field = Some(value);
        }
        let empty = Text {
            locale: locale.into(),
            ..Text::default()
        };
        (text != empty).then_some(text)
    }
}

fn old_urls(folder: &str, handle: &str, texts: &[Text], others: &[String]) -> Vec<String> {
    let translated = others.iter().map(|locale| {
        let slug = texts.iter().find(|t| t.locale == *locale);
        let slug = slug.and_then(|t| t.slug.as_deref()).unwrap_or(handle);
        format!("/{locale}/{folder}/{slug}")
    });
    std::iter::once(format!("/{folder}/{handle}"))
        .chain(translated)
        .collect()
}

impl Connection {
    /// `base` is `https://` and the shop's [`super::shop_address`]. `places` are the chosen
    /// locations; none means all of them.
    pub fn new(http: SafeClient, base: String, access: Access, places: Vec<SourceId>) -> Self {
        Self {
            client: Client::new(http, base, access),
            places,
            setup: OnceCell::new(),
            listed: OnceCell::new(),
        }
    }

    pub async fn check(&self) -> Result<Connected, ReadError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            shop: Shop,
            current_app_installation: Installation,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Shop {
            name: String,
            primary_domain: Domain,
        }
        #[derive(Deserialize)]
        struct Domain {
            host: String,
        }
        let answer: Answer = self.client.ask(query!("Access"), json!({})).await?;
        let missing = answer.current_app_installation.missing();
        let places = if missing.contains(&"read_locations") {
            Vec::new()
        } else {
            self.listed().await?.to_vec()
        };
        let mut missing_rights: Vec<String> = missing.iter().map(|m| (*m).to_owned()).collect();
        if !missing.contains(&"read_customers") {
            match self.people(query!("Marketing"), None).await {
                Err(ReadError::Scope(right)) => missing_rights.push(right),
                people => {
                    people?;
                }
            }
        }
        Ok(Connected {
            name: answer.shop.name,
            address: answer.shop.primary_domain.host,
            missing_rights,
            places,
        })
    }

    /// Where the shop keeps its stock now. When a chosen place is no longer there, none is chosen.
    async fn listed(&self) -> Result<&[StockPlace], ReadError> {
        #[derive(Deserialize)]
        struct Place {
            id: String,
            name: String,
        }
        let ask = || async {
            let all: Root<Place> = self.client.ask(query!("Places"), json!({})).await?;
            let all = all.page.nodes.into_iter().map(|p| (number(&p.id), p.name));
            let all: Vec<(SourceId, String)> = all.collect();
            let there = |chosen: &SourceId| all.iter().any(|(id, _)| id == chosen);
            let valid = self.places.iter().all(there);
            let chosen = |id: &SourceId| self.places.is_empty() || self.places.contains(id);
            let places = all.iter().map(|(id, name)| StockPlace {
                chosen: valid && chosen(id),
                id: id.clone(),
                name: name.clone(),
            });
            Ok::<_, ReadError>(places.collect())
        };
        Ok(self.listed.get_or_try_init(ask).await?)
    }

    async fn setup(&self) -> Result<&Setup, ReadError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            shop: Shop,
            shop_locales: Vec<Locale>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Shop {
            currency_code: String,
            taxes_included: bool,
        }
        #[derive(Deserialize)]
        struct Locale {
            locale: String,
            primary: bool,
        }
        let ask = || async {
            let a: Answer = self.client.ask(query!("Setup"), json!({})).await?;
            let (primary, others): (Vec<_>, Vec<_>) =
                a.shop_locales.into_iter().partition(|l| l.primary);
            let primary = primary
                .into_iter()
                .next()
                .ok_or_else(|| ReadError::Invalid(note("answer_unclear", "")))?;
            Ok(Setup {
                currency: a.shop.currency_code,
                taxes_included: a.shop.taxes_included,
                locale: primary.locale,
                others: others.into_iter().map(|l| l.locale).collect(),
            })
        };
        self.setup.get_or_try_init(ask).await
    }

    /// The entities from the id in `after` on, and the id the next batch starts at. Shopify ends
    /// every list of cursors at 25,000, ranges of ids have no end.
    async fn page<T: DeserializeOwned>(
        &self,
        query: &Query,
        after: Option<&str>,
        id: impl Fn(&T) -> &str,
    ) -> Result<(Vec<T>, Batch), ReadError> {
        let range = after.map(|from| format!("id:>={from}"));
        let mut variables = json!({ "range": range });
        if query.text.contains("$first") {
            variables["first"] = after.is_none().into();
        }
        let root: Root<T> = self.client.ask(query, variables).await?;
        let last = root.page.nodes.last().map(|n| number(id(n)));
        let next = match last.as_deref().map(str::parse::<u64>) {
            Some(Ok(last)) if root.page.page_info.has_next_page => Some((last + 1).to_string()),
            _ if root.page.page_info.has_next_page => {
                return Err(ReadError::Invalid(note(
                    "answer_unclear",
                    last.unwrap_or_default(),
                )));
            }
            _ => None,
        };
        let count = root.count.filter(|c| c.precision == "EXACT");
        let batch = Batch {
            total: count.map(|c| c.count),
            next,
            ..Batch::default()
        };
        Ok((root.page.nodes, batch))
    }

    async fn rest<T: DeserializeOwned>(
        &self,
        query: &Query,
        id: &str,
        list: &mut List<T>,
        most: usize,
    ) -> Result<(), ReadError> {
        #[derive(Deserialize)]
        struct Answer<T> {
            node: Option<Items<T>>,
        }
        #[derive(Deserialize)]
        struct Items<T> {
            items: List<T>,
        }
        while list.page_info.has_next_page && list.nodes.len() <= most {
            let variables = json!({ "id": id, "after": list.page_info.end_cursor });
            let answer: Answer<T> = self.client.ask(query, variables).await?;
            let Some(node) = answer.node else {
                return Err(ReadError::Invalid(note("shop_keeps_changing", id)));
            };
            list.nodes.extend(node.items.nodes);
            list.page_info = node.items.page_info;
        }
        Ok(())
    }

    async fn translations(&self, ids: Vec<&str>) -> Result<HashMap<String, Vec<Text>>, ReadError> {
        let mut texts: HashMap<String, Vec<Text>> = HashMap::new();
        if ids.is_empty() {
            return Ok(texts);
        }
        for locale in &self.setup().await?.others {
            let variables = json!({ "ids": ids, "locale": locale });
            let root: Root<Translated> = self.client.ask(query!("Translations"), variables).await?;
            for t in root.page.nodes {
                let id = t.resource_id.clone();
                texts.entry(id).or_default().extend(t.text(locale));
            }
        }
        Ok(texts)
    }

    async fn collections(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (nodes, mut batch) = self
            .page(query!("Collections"), after, |c: &Collection| &c.id)
            .await?;
        let mut translated = self
            .translations(nodes.iter().map(|c| c.id.as_str()).collect())
            .await?;
        let setup = self.setup().await?;
        for c in nodes {
            let mut texts = vec![Text {
                locale: setup.locale.clone(),
                title: Some(c.title.clone()),
                slug: Some(c.handle.clone()),
                html: filled(c.description_html),
                brief: None,
                seo_title: c.seo.title.and_then(filled),
                seo_description: c.seo.description.and_then(filled),
            }];
            texts.extend(translated.remove(&c.id).unwrap_or_default());
            let by_rules = !c.sources.is_empty();
            let notes = by_rules.then(|| note("category_rules_lost", c.title));
            let hidden = c.resource_publications_count.is_some_and(|p| p.count == 0);
            batch.records.push(Record {
                id: number(&c.id),
                old_urls: old_urls("collections", &c.handle, &texts, &setup.others),
                notes: notes.into_iter().collect(),
                data: Data::Category(Category {
                    parent: None,
                    texts,
                    image: c.image.map(Into::into),
                    position: None,
                    visibility: if hidden {
                        Visibility::Hidden
                    } else {
                        Visibility::Public
                    },
                }),
            });
        }
        Ok(batch)
    }

    async fn products(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (nodes, mut batch) = self
            .page(query!("Products"), after, |p: &ShopProduct| &p.id)
            .await?;
        let mut kept = Vec::new();
        for mut p in nodes {
            if p.is_gift_card {
                batch.skipped.push(note("gift_card", p.title));
                continue;
            }
            self.rest(
                query!("ProductVariants"),
                &p.id,
                &mut p.variants,
                MAX_VARIANTS,
            )
            .await?;
            if p.variants.nodes.len() > MAX_VARIANTS {
                batch.skipped.push(note("too_many_variants", p.title));
                continue;
            }
            self.rest(query!("ProductMedia"), &p.id, &mut p.media, usize::MAX)
                .await?;
            let collections = query!("ProductCollections");
            self.rest(collections, &p.id, &mut p.collections, usize::MAX)
                .await?;
            kept.push(p);
        }
        let mut translated = self
            .translations(kept.iter().map(|p| p.id.as_str()).collect())
            .await?;
        let chosen = self.stock(&kept).await?;
        let setup = self.setup().await?;
        for p in kept {
            let translated = translated.remove(&p.id).unwrap_or_default();
            batch
                .records
                .push(product(p, setup, translated, chosen.as_ref()));
        }
        Ok(batch)
    }

    async fn stock(
        &self,
        products: &[ShopProduct],
    ) -> Result<Option<HashMap<String, Decimal>>, ReadError> {
        #[derive(Deserialize)]
        struct Answer {
            nodes: Vec<Option<Stocked>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Stocked {
            id: String,
            inventory_item: Item,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Item {
            inventory_level: Option<Level>,
        }
        #[derive(Deserialize)]
        struct Level {
            quantities: Vec<Quantity>,
        }
        #[derive(Deserialize)]
        struct Quantity {
            quantity: i32,
        }
        if self.places.is_empty() {
            return Ok(None);
        }
        if !self.listed().await?.iter().any(|p| p.chosen) {
            return Err(ReadError::Stop(note("places_gone", "")));
        }
        let variants = products.iter().flat_map(|p| &p.variants.nodes);
        let ids: Vec<&str> = variants.map(|v| v.id.as_str()).collect();
        let mut stock = HashMap::new();
        for ids in ids.chunks(MAX_IDS) {
            for at in &self.places {
                let variables = json!({ "ids": ids, "place": gid("Location", at) });
                let answer: Answer = self.client.ask(query!("Stock"), variables).await?;
                for v in answer.nodes.into_iter().flatten() {
                    let level = v.inventory_item.inventory_level;
                    let here = level.into_iter().flat_map(|l| l.quantities);
                    let here = Decimal::from(here.map(|q| q.quantity).sum::<i32>());
                    let sum: &mut Decimal = stock.entry(v.id).or_default();
                    *sum = sum.plus(here).unwrap_or(*sum);
                }
            }
        }
        Ok(Some(stock))
    }

    async fn people(
        &self,
        query: &Query,
        after: Option<&str>,
    ) -> Result<(Vec<Person>, Batch), ReadError> {
        let (people, batch) = self.page(query, after, |p: &Person| &p.id).await?;
        if after.is_none() && withholds(&people) {
            return Err(ReadError::Scope(CUSTOMER_DATA.into()));
        }
        Ok((people, batch))
    }

    async fn customers(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (people, mut batch) = self.people(query!("Customers"), after).await?;
        for p in people {
            let (name, phone) = (p.name(), p.phone());
            let Some(email) = p.default_email_address else {
                let who = number(&p.id);
                batch.skipped.push(note("customer_without_email", who));
                continue;
            };
            let mut addresses = p.addresses_v2.nodes;
            let first = p.default_address.map(|a| a.id);
            addresses.sort_by_key(|a| first.as_ref() != Some(&a.id));
            batch.records.push(Record {
                id: number(&p.id),
                old_urls: vec![],
                notes: vec![],
                data: Data::Customer(Customer {
                    email: email.email_address,
                    name,
                    phone,
                    locale: filled(p.locale),
                    addresses: addresses.into_iter().map(|a| a.address.into()).collect(),
                }),
            });
        }
        Ok(batch)
    }

    async fn marketing(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (people, mut batch) = self.people(query!("Marketing"), after).await?;
        batch.total = None;
        for p in people {
            let Some(email) = p.default_email_address else {
                continue;
            };
            let at = email.marketing_updated_at;
            let decision = match email.marketing_state.as_deref() {
                Some("SUBSCRIBED") => match at {
                    Some(at) => Decision::Granted {
                        at,
                        source: match email.marketing_opt_in_level.as_deref() {
                            Some("CONFIRMED_OPT_IN") => "Shopify, confirmed by e-mail",
                            _ => "Shopify",
                        }
                        .into(),
                    },
                    None => Decision::Unproven,
                },
                Some("UNSUBSCRIBED") => Decision::Refused { at },
                Some("PENDING") => Decision::Unproven,
                _ => continue,
            };
            batch.records.push(Record {
                id: number(&p.id),
                old_urls: vec![],
                notes: vec![],
                data: Data::Marketing(Marketing {
                    email: email.email_address,
                    locale: filled(p.locale),
                    decision,
                }),
            });
        }
        Ok(batch)
    }

    async fn orders(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        if after == Some(OLDER) {
            return Err(ReadError::Scope(ALL_ORDERS.into()));
        }
        let (orders, mut batch) = self
            .page(query!("Orders"), after, |o: &ShopOrder| &o.id)
            .await?;
        let of_customers = orders.iter().filter(|o| o.customer.is_some());
        if after.is_none() && nowhere(of_customers.map(ShopOrder::names_somebody)) {
            return Err(ReadError::Scope(CUSTOMER_DATA.into()));
        }
        for mut o in orders {
            if o.test {
                batch.skipped.push(note("test_order", o.name));
                continue;
            }
            self.rest(query!("OrderLines"), &o.id, &mut o.line_items, usize::MAX)
                .await?;
            batch.records.push(order(o));
        }
        if batch.next.is_none() && !self.may_see_all_orders().await? {
            batch.next = Some(OLDER.into());
        }
        Ok(batch)
    }

    async fn may_see_all_orders(&self) -> Result<bool, ReadError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            current_app_installation: Installation,
        }
        let answer: Answer = self.client.ask(query!("Access"), json!({})).await?;
        let missing = answer.current_app_installation.missing();
        Ok(!missing.contains(&ALL_ORDERS))
    }

    /// Pages, then the posts of all blogs; `posts` marks where the second list begins.
    async fn pages(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let posts = after.and_then(|a| a.strip_prefix("posts:"));
        let (kind, query, from) = match posts {
            Some(from) => (PageKind::BlogPost, query!("Articles"), filled(from)),
            None => (PageKind::Page, query!("Pages"), after.map(Into::into)),
        };
        let (nodes, mut batch) = self
            .page(query, from.as_deref(), |p: &ShopPage| &p.id)
            .await?;
        batch.next = match (kind, batch.next) {
            (PageKind::BlogPost, next) => next.map(|n| format!("posts:{n}")),
            (PageKind::Page, None) => Some("posts:".into()),
            (PageKind::Page, next) => next,
        };
        let mut translated = self
            .translations(nodes.iter().map(|p| p.id.as_str()).collect())
            .await?;
        let setup = self.setup().await?;
        for p in nodes {
            let mut texts = vec![Text {
                locale: setup.locale.clone(),
                title: Some(p.title),
                slug: Some(p.handle.clone()),
                html: filled(p.body),
                brief: p.summary.and_then(filled),
                seo_title: p.seo_title.and_then(|m| filled(m.value)),
                seo_description: p.seo_description.and_then(|m| filled(m.value)),
            }];
            texts.extend(translated.remove(&p.id).unwrap_or_default());
            let folder = match &p.blog {
                Some(blog) => format!("blogs/{}", blog.handle),
                None => "pages".into(),
            };
            batch.records.push(Record {
                id: page_id(&p.id),
                old_urls: old_urls(&folder, &p.handle, &texts, &setup.others),
                notes: vec![],
                data: Data::Page(Page {
                    kind,
                    texts,
                    published_at: p.published_at,
                    image: p.image.map(Into::into),
                }),
            });
        }
        Ok(batch)
    }

    async fn menus(&self) -> Result<Batch, ReadError> {
        let root: Root<ShopMenu> = self.client.ask(query!("Menus"), json!({})).await?;
        let setup = self.setup().await?;
        let mut batch = Batch::default();
        for m in root.page.nodes {
            let place = match m.handle.as_str() {
                "main-menu" => Place::Main,
                "footer" => Place::Footer,
                _ => {
                    batch.skipped.push(note("menu_without_place", m.title));
                    continue;
                }
            };
            let untranslated = !setup.others.is_empty();
            let notes = untranslated.then(|| note("menu_in_one_language", m.title));
            batch.records.push(Record {
                id: number(&m.id),
                old_urls: vec![],
                notes: notes.into_iter().collect(),
                data: Data::Menu(Menu {
                    place,
                    items: items(m.items, &setup.locale),
                }),
            });
        }
        Ok(batch)
    }

    async fn coupons(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let (discounts, mut batch) = self
            .page(query!("Discounts"), after, |d: &Discount| &d.id)
            .await?;
        for d in discounts {
            let Rule { kind, title, code } = d.discount;
            let Some(rule) = code else {
                let skipped = if kind.starts_with("DiscountAutomatic") {
                    note("automatic_discount", title)
                } else {
                    note("coupon_condition", title)
                };
                batch.skipped.push(skipped);
                continue;
            };
            let (benefit, currency) = match understood(&kind, &rule) {
                Ok(known) => known,
                Err(why) => {
                    batch.skipped.push(note(why, title));
                    continue;
                }
            };
            let minimum = rule.minimum_requirement;
            let minimum = minimum.and_then(|m| m.greater_than_or_equal_to_subtotal);
            let minimum = minimum.map(|m| m.amount);
            for c in rule.codes.nodes {
                let uses_left = rule
                    .usage_limit
                    .map(|l| l.saturating_sub(c.async_usage_count));
                if uses_left == Some(0) {
                    batch.skipped.push(note("coupon_over", c.code));
                    continue;
                }
                batch.records.push(Record {
                    id: format!("{}/{}", number(&d.id), c.code),
                    old_urls: vec![],
                    notes: vec![],
                    data: Data::Coupon(Coupon {
                        code: c.code,
                        benefit,
                        currency: currency.clone(),
                        minimum,
                        starts_at: Some(rule.starts_at),
                        ends_at: rule.ends_at,
                        uses_left,
                    }),
                });
            }
        }
        Ok(batch)
    }

    async fn redirects(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let mut blogs = Vec::new();
        if after.is_none() {
            match self.client.ask(query!("Blogs"), json!({})).await {
                Ok(Root::<Blog> { page, .. }) => blogs = page.nodes,
                Err(ReadError::Scope(_)) => {}
                Err(e) => return Err(e),
            }
        }
        let (nodes, mut batch) = self
            .page(query!("Redirects"), after, |r: &ShopRedirect| &r.id)
            .await?;
        let blogs = blogs.into_iter().map(|b| Redirect {
            from: format!("/blogs/{}", b.handle),
            to: BLOG.into(),
        });
        let nodes = nodes.into_iter().map(|r| Redirect {
            from: r.path,
            to: r.target,
        });
        let ordered = redirects::in_order(blogs.chain(nodes).collect());
        batch.records = ordered.targets_first.iter().map(redirect).collect();
        let circles = ordered.circles.iter();
        batch.skipped = circles
            .map(|r| note("redirect_circle", r.from.as_str()))
            .collect();
        batch.total = None;
        Ok(batch)
    }

    async fn part(&self, part: Part, after: Option<&str>) -> Result<Batch, ReadError> {
        match part {
            Part::Categories => self.collections(after).await,
            Part::Products => self.products(after).await,
            Part::Customers => self.customers(after).await,
            Part::Marketing => self.marketing(after).await,
            Part::Orders => self.orders(after).await,
            Part::Pages => self.pages(after).await,
            Part::Menus => self.menus().await,
            Part::Coupons => self.coupons(after).await,
            Part::Redirects => self.redirects(after).await,
            Part::Reviews => Ok(Batch::default()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Installation {
    access_scopes: Vec<Scope>,
}

#[derive(Deserialize)]
struct Scope {
    handle: String,
}

impl Installation {
    fn missing(&self) -> Vec<&'static str> {
        let granted = |scope: &str| {
            let writes = scope.replacen("read_", "write_", 1);
            let mut all = self.access_scopes.iter();
            all.any(|s| s.handle == scope || s.handle == writes)
        };
        SCOPES.into_iter().filter(|s| !granted(s)).collect()
    }
}

/// Pages and posts are numbered apart in Shopify and are one kind of record here.
fn page_id(gid: &str) -> SourceId {
    let kind = if gid.contains("/Article/") {
        "article"
    } else {
        "page"
    };
    format!("{kind}/{}", number(gid))
}

fn items(list: Vec<Item>, locale: &str) -> Vec<MenuItem> {
    let item = |i: Item| {
        let url = i.url.unwrap_or_else(|| "/".into());
        let target = match (i.r#type.as_str(), &i.resource_id) {
            ("FRONTPAGE", _) => Target::Home,
            ("PRODUCT", Some(id)) => Target::Product(number(id)),
            ("COLLECTION", Some(id)) => Target::Category(number(id)),
            ("PAGE" | "ARTICLE", Some(id)) => Target::Page(page_id(id)),
            ("HTTP", _) => Target::Url(url),
            ("BLOG", _) => Target::Url(BLOG.into()),
            ("SEARCH", _) => Target::Url("/search".into()),
            (other, _) => Target::Page(other.into()),
        };
        MenuItem {
            labels: BTreeMap::from([(locale.to_owned(), i.title)]),
            target,
            children: items(i.items, locale),
        }
    };
    list.into_iter().map(item).collect()
}

fn product(
    p: ShopProduct,
    setup: &Setup,
    translated: Vec<Text>,
    chosen: Option<&HashMap<String, Decimal>>,
) -> Record {
    let mut texts = vec![Text {
        locale: setup.locale.clone(),
        title: Some(p.title.clone()),
        slug: Some(p.handle.clone()),
        html: filled(p.description_html),
        brief: None,
        seo_title: p.seo.title.and_then(filled),
        seo_description: p.seo.description.and_then(filled),
    }];
    texts.extend(translated);
    let mut notes = Vec::new();
    let mut pictures = Vec::new();
    let mut at = HashMap::new();
    for medium in p.media.nodes {
        match medium.image {
            Some(i) => {
                let alt = i.alt_text.and_then(filled);
                at.insert(medium.id, place(&mut pictures, &i.url, alt));
            }
            None => notes.push(note("video_left_out", &*p.title)),
        }
    }
    let variants = p.variants.nodes.into_iter().map(|v| {
        let values: Vec<String> = v.selected_options.into_iter().map(|o| o.value).collect();
        let ean = v.barcode.and_then(filled);
        let ean = ean.map(|b| gtin(&b).unwrap_or(b));
        let vat = match (setup.taxes_included, v.taxable) {
            (true, true) => Vat::Included,
            (true, false) => Vat::IncludedAt(Decimal::default()),
            (false, true) => Vat::Excluded(None),
            (false, false) => Vat::Excluded(Some(Decimal::default())),
        };
        let quantity = match chosen {
            Some(stock) => Some(stock.get(&v.id).copied().unwrap_or_default()),
            None => v.inventory_quantity.map(Decimal::from),
        };
        let tracking = match quantity {
            _ if !v.inventory_item.tracked => Tracking::Untracked,
            Some(quantity) => Tracking::Tracked(sellable(quantity)),
            None => Tracking::Unknown,
        };
        Variant {
            id: number(&v.id),
            sku: v.sku.and_then(filled),
            ean,
            values: if p.has_only_default_variant {
                vec![]
            } else {
                values
            },
            grams: v.inventory_item.measurement.weight.and_then(|w| w.grams()),
            prices: vec![Price {
                currency: setup.currency.clone(),
                vat,
                amount: v.price,
                regular: regular(v.price, v.compare_at_price),
                sale_ends: None,
            }],
            stock: Some(Stock {
                tracking,
                sell_when_out: v.inventory_policy == "CONTINUE",
            }),
            picture: v.media.nodes.first().and_then(|m| at.get(&m.id).copied()),
        }
    });
    let variants = variants.collect();
    let mut addresses = old_urls("products", &p.handle, &texts, &setup.others);
    let within = p.collections.nodes.iter().map(|c| c.handle.as_str());
    let within = std::iter::once("all").chain(within);
    addresses.extend(within.map(|c| format!("/collections/{c}/products/{}", p.handle)));
    let public = p.status == "ACTIVE" && p.online_store_url.is_some();
    Record {
        id: number(&p.id),
        old_urls: addresses,
        notes,
        data: Data::Product(Product {
            texts,
            brand: filled(p.vendor),
            visibility: if public {
                Visibility::Public
            } else {
                Visibility::Hidden
            },
            categories: p
                .collections
                .nodes
                .iter()
                .map(|c| CategoryRef::Id(number(&c.id)))
                .collect(),
            parameters: vec![],
            options: if p.has_only_default_variant {
                vec![]
            } else {
                p.options.into_iter().map(|o| o.name).collect()
            },
            pictures,
            variants,
        }),
    }
}

fn order(o: ShopOrder) -> Record {
    let paid = o.display_financial_status.as_deref();
    let words = [paid, Some(&*o.display_fulfillment_status)];
    let cancelled = o.cancelled_at.is_some();
    let open = unfinished(words, cancelled);
    let status = status(words, cancelled);
    Record {
        id: number(&o.id),
        old_urls: vec![],
        notes: open
            .then(|| note("order_open", &*o.name))
            .into_iter()
            .collect(),
        data: Data::Order(Box::new(Order {
            number: o.name,
            placed_at: o.processed_at,
            customer: o.customer.map(|c| number(&c.id)),
            email: o.email.and_then(filled),
            phone: o.phone.and_then(filled),
            status,
            currency: o.currency_code,
            total: o.total_price_set.amount(),
            tax: o.total_tax_set.map(|m| m.amount()),
            discount: o
                .total_discounts_set
                .map(|m| m.amount())
                .filter(|d| !d.is_zero()),
            shipping: o.shipping_line.map(|s| Charge {
                name: s.title,
                amount: Some(s.discounted_price_set.amount()),
            }),
            payment: filled(o.payment_gateway_names.join(", "))
                .map(|name| Charge { name, amount: None }),
            lines: o.line_items.nodes.into_iter().map(Into::into).collect(),
            refunds: o
                .refunds
                .into_iter()
                .filter(|r| !r.total_refunded_set.amount().is_zero())
                .map(|r| Refund {
                    at: r.created_at,
                    amount: r.total_refunded_set.amount(),
                    reason: r.note.and_then(filled),
                })
                .collect(),
            billing: o.billing_address.map(Into::into),
            delivery: o.shipping_address.map(Into::into),
            note: o.note.and_then(filled),
        })),
    }
}

impl Reader for Connection {
    fn parts(&self) -> Vec<Part> {
        vec![
            Part::Categories,
            Part::Products,
            Part::Customers,
            Part::Marketing,
            Part::Orders,
            Part::Pages,
            Part::Menus,
            Part::Coupons,
            Part::Redirects,
        ]
    }

    /// Shopify's pages are small and every read asks for a new token, so one read takes several.
    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let started = Instant::now();
        let mut read = self.part(cursor.part, cursor.after.as_deref()).await?;
        while let Some(after) = read.next.clone()
            && read.records.len() <= FULL
            && started.elapsed() < TURN
        {
            let more = match self.part(cursor.part, Some(&after)).await {
                Ok(more) => more,
                Err(ReadError::RetryAt(at)) => {
                    read.wait_until = Some(at);
                    break;
                }
                Err(_) => break,
            };
            read.records.extend(more.records);
            read.skipped.extend(more.skipped);
            read.next = more.next;
        }
        Ok(read)
    }
}
