use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use platform::http::SafeClient;
use serde_json::Value;

use super::answer::{id, list, number, picture, rendered, text};
use super::content::{self, Article, Entry};
use super::product::{self, Basis};
use super::site::{Api, SETTINGS, Site, Window};
use super::{plain, sales};
use crate::moving::decimal::Decimal;
use crate::moving::html::OldShop;
use crate::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use crate::moving::record::{
    At, Category, Data, Note, PageKind, Picture, Place, Record, SourceId, Vat, Visibility,
};
use crate::moving::source::Defaults;
use crate::moving::tabular::note;
use crate::portability::woocommerce::grams_in;

const MAX_RECORDS: usize = 500;
/// Each variable product costs a request of its own, each refunded order too.
const PRODUCTS: u64 = 20;
const ORDERS: u64 = 50;
const OTHERS: u64 = 100;

const CUSTOMER: &str = "_fields=id,email,first_name,last_name,billing,shipping";
const ORDER: &str = "_fields=id,number,status,currency,date_created_gmt,discount_total,\
    discount_tax,shipping_total,shipping_tax,total,total_tax,customer_id,customer_note,billing,\
    shipping,payment_method_title,line_items,shipping_lines,fee_lines,refunds";
const REVIEW: &str = "_fields=id,date_created_gmt,product_id,reviewer,review,rating";

pub const KEYS: &[&str] = &["consumer_key", "consumer_secret"];
/// A login of WordPress with an application password: drafts, private pages and menus.
pub const OPTIONAL_KEYS: &[&str] = &[USER, PASSWORD];
const USER: &str = "wordpress_user";
const PASSWORD: &str = "wordpress_password";
const ENOUGH: usize = 300;
/// Before a cursor of pages: the login turned out not to open more than the public ones.
const PUBLIC: &str = "public:";
const TURN: Duration = Duration::from_secs(8);

pub struct Connection {
    pub fetch: SafeClient,
    pub shop: OldShop,
    pub access: BTreeMap<String, String>,
    pub defaults: Defaults,
    /// The login may not edit pages: what it cannot see is not gone.
    pub public_pages_only: Arc<AtomicBool>,
}

impl Connection {
    fn login(&self) -> Option<(&str, &str)> {
        let given = |name: &str| self.access.get(name).map(String::as_str);
        Some((given(USER)?, given(PASSWORD)?))
    }
}

impl Reader for Connection {
    fn parts(&self) -> Vec<Part> {
        let menus = self.login().map(|_| Part::Menus);
        [
            Part::Categories,
            Part::Products,
            Part::Customers,
            Part::Orders,
            Part::Pages,
        ]
        .into_iter()
        .chain(menus)
        .chain([Part::Coupons, Part::Reviews])
        .collect()
    }

    /// Drafts and private pages come only with the login.
    fn sees_all(&self, part: Part) -> bool {
        let public_only = self.public_pages_only.load(Ordering::Relaxed);
        part != Part::Pages || (self.login().is_some() && !public_only)
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let started = Instant::now();
        let shop = Shop::connect(self).await?;
        let mut all = shop.read(cursor).await?;
        while let Some(after) = all.next.clone()
            && all.records.len() + all.skipped.len() < ENOUGH
            && started.elapsed() < TURN
        {
            let on = Cursor {
                part: cursor.part,
                after: Some(after),
            };
            let more = match shop.read(&on).await {
                Ok(more) => more,
                Err(ReadError::RetryAt(at)) => {
                    all.wait_until = Some(at);
                    break;
                }
                Err(_) => break,
            };
            all.records.extend(more.records);
            all.skipped.extend(more.skipped);
            all.total = more.total.or(all.total);
            all.next = more.next;
        }
        Ok(all)
    }
}

struct Shop {
    site: Site,
    public_pages_only: Arc<AtomicBool>,
    locale: String,
    now: At,
    settings: Settings,
}

struct Settings {
    currency: String,
    taxed: bool,
    with_vat: bool,
    country: String,
    grams_per_unit: Option<Decimal>,
    rates: Vec<Value>,
    own_pages: Vec<SourceId>,
}

impl Settings {
    async fn read(site: &Site, general: &[Value]) -> Result<Self, ReadError> {
        let group = async |name: &str| {
            let route = format!("/wc/v3/settings/{name}");
            let (options, _) = site.rows(Api::Shop, &route, "", SETTINGS).await?;
            Ok::<_, ReadError>(options)
        };
        let value = |group: &[Value], key: &str| {
            let option = group.iter().find(|o| text(o, "id").as_deref() == Some(key));
            option.and_then(|o| text(o, "value"))
        };
        let products = group("products").await?;
        let advanced = group("advanced").await?;
        let taxed = value(general, "woocommerce_calc_taxes").as_deref() == Some("yes");
        let (tax, rates) = if taxed {
            let rates = site.every(Api::Shop, "/wc/v3/taxes", "", "taxes").await?;
            (group("tax").await?, rates)
        } else {
            (Vec::new(), Vec::new())
        };
        let country = value(general, "woocommerce_default_country").unwrap_or_default();
        let unit = value(&products, "woocommerce_weight_unit").unwrap_or_else(|| "kg".into());
        let own_pages = [
            (&products, "woocommerce_shop_page_id"),
            (&advanced, "woocommerce_cart_page_id"),
            (&advanced, "woocommerce_checkout_page_id"),
            (&advanced, "woocommerce_myaccount_page_id"),
        ];
        Ok(Self {
            currency: value(general, "woocommerce_currency")
                .ok_or_else(|| ReadError::Invalid(note("answer_unclear", SETTINGS)))?,
            taxed,
            with_vat: value(&tax, "woocommerce_prices_include_tax").as_deref() == Some("yes"),
            country: country.split(':').next().unwrap_or_default().to_owned(),
            grams_per_unit: grams_in(&unit).and_then(|g| Decimal::parse(&g.to_string())),
            rates,
            own_pages: own_pages
                .iter()
                .filter_map(|(group, key)| value(group, key))
                .collect(),
        })
    }

    fn vat(&self, status: Option<&str>, class: Option<&str>) -> Vat {
        if !self.taxed || status.is_some_and(|s| s != "taxable") {
            return Vat::Included;
        }
        let rate = self.rate(class.unwrap_or("standard"));
        match (self.with_vat, rate) {
            (false, rate) => Vat::Excluded(rate),
            (true, Some(rate)) => Vat::IncludedAt(rate),
            (true, None) => Vat::Included,
        }
    }

    fn rate(&self, class: &str) -> Option<Decimal> {
        let of = |country: &str| {
            let rates: HashSet<Decimal> = self
                .rates
                .iter()
                .filter(|r| text(r, "class").as_deref() == Some(class))
                .filter(|r| text(r, "state").is_none())
                .filter(|r| text(r, "country").unwrap_or_default() == country)
                .filter_map(|r| number(r, "rate")?.times(Decimal::parse("1")?))
                .collect();
            rates
        };
        let own = Some(of(&self.country)).filter(|rates| !rates.is_empty());
        let rates = own.unwrap_or_else(|| of(""));
        let mut rates = rates.into_iter();
        rates.next().filter(|_| rates.next().is_none())
    }
}

impl Shop {
    async fn connect(c: &Connection) -> Result<Self, ReadError> {
        let key = |name: &str| c.access.get(name).map_or("", String::as_str);
        let key = (key(KEYS[0]), key(KEYS[1]));
        let (site, general) = Site::open(&c.fetch, &c.shop, key, c.login()).await?;
        Ok(Self {
            settings: Settings::read(&site, &general).await?,
            site,
            public_pages_only: c.public_pages_only.clone(),
            locale: c.defaults.locale.clone(),
            now: c.defaults.now,
        })
    }

    async fn categories(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let route = "/wc/v3/products/categories";
        let all = self.site.every(Api::Shop, route, "", "products").await?;
        let addresses = self
            .site
            .every(Api::Content, "/wp/v2/product_cat", "_fields=id,link", "")
            .await;
        let addresses: HashMap<SourceId, String> = match addresses {
            Err(wait @ ReadError::RetryAt(_)) => return Err(wait),
            found => found
                .unwrap_or_default()
                .iter()
                .filter_map(|c| Some((id(c, "id")?, text(c, "link")?)))
                .collect(),
        };
        let records = categories(&all, &addresses, &self.locale);
        let total = records.len();
        let done: usize = after.and_then(|a| a.parse().ok()).unwrap_or(0);
        Ok(Batch {
            records: records.into_iter().skip(done).take(MAX_RECORDS).collect(),
            total: Some(total as u64),
            next: (done + MAX_RECORDS < total).then(|| (done + MAX_RECORDS).to_string()),
            ..Batch::default()
        })
    }

    async fn products(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        const FIELDS: &str = "_fields=id,name,slug,permalink,type,status,catalog_visibility,\
            post_password,description,short_description,sku,global_unique_id,price,regular_price,\
            sale_price,date_on_sale_from_gmt,date_on_sale_to_gmt,tax_status,tax_class,\
            manage_stock,stock_quantity,stock_status,backorders,weight,downloadable,categories,\
            brands,attributes,images";
        const VARIATION: &str = "_fields=id,status,sku,global_unique_id,price,regular_price,\
            sale_price,date_on_sale_from_gmt,date_on_sale_to_gmt,tax_status,tax_class,\
            manage_stock,stock_quantity,stock_status,backorders,weight,attributes,image,menu_order";
        let list = ("/wc/v3/products", FIELDS, "products");
        let window = self.site.window(Api::Shop, list, PRODUCTS, after).await?;
        let vat = |status: Option<&str>, class: Option<&str>| self.settings.vat(status, class);
        let basis = Basis {
            locale: &self.locale,
            currency: &self.settings.currency,
            grams_per_unit: self.settings.grams_per_unit,
            now: self.now,
            vat: &vat,
        };
        let mut read = Vec::new();
        for v in &window.items {
            let variations = match (text(v, "type").as_deref(), id(v, "id")) {
                (Some("variable"), Some(of)) => {
                    let route = format!("/wc/v3/products/{of}/variations");
                    let found = self
                        .site
                        .every(Api::Shop, &route, VARIATION, "products")
                        .await;
                    match found {
                        Err(ReadError::Invalid(why)) if why.code == "gone_there" => {
                            let name = plain(&text(v, "name").unwrap_or_default());
                            read.push(Err(note("gone_there", name)));
                            continue;
                        }
                        found => found?,
                    }
                }
                _ => Vec::new(),
            };
            read.push(product::record(v, &variations, &basis));
        }
        Ok(batch(read, &window))
    }

    async fn orders(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let list = ("/wc/v3/orders", ORDER, "orders");
        let window = self.site.window(Api::Shop, list, ORDERS, after).await?;
        let mut read = Vec::new();
        for v in window.items.iter().filter(|v| !sales::is_cart(v)) {
            let refunds = match id(v, "id") {
                Some(of) if !self::list(v, "refunds").is_empty() => {
                    let route = format!("/wc/v3/orders/{of}/refunds");
                    self.site.every(Api::Shop, &route, "", "orders").await?
                }
                _ => Vec::new(),
            };
            read.push(sales::order(v, &refunds));
        }
        Ok(batch(read, &window))
    }

    async fn simple(
        &self,
        list: (&str, &str, &str),
        after: Option<&str>,
        record: impl Fn(&Value) -> Result<Record, Note>,
    ) -> Result<Batch, ReadError> {
        let window = self.site.window(Api::Shop, list, OTHERS, after).await?;
        let read = window.items.iter().map(record).collect();
        Ok(batch(read, &window))
    }

    async fn pages(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let public_only = after.is_some_and(|a| a.starts_with(PUBLIC));
        let after = after.map(|a| a.strip_prefix(PUBLIC).unwrap_or(a));
        let (kind, after) = match after.and_then(|a| a.split_once('/')) {
            Some((kind, after)) => (kind, Some(after).filter(|a| !a.is_empty())),
            None => ("pages", None),
        };
        let fields = "_fields=id,slug,link,status,date_gmt,title,content,excerpt,featured_media";
        let route = format!("/wp/v2/{kind}");
        let all =
            format!("{fields},password&context=edit&status=publish,future,draft,pending,private");
        let window = async |query: &str| {
            let list = (route.as_str(), query, kind);
            self.site.window(Api::Content, list, OTHERS, after).await
        };
        let window_of_all = if self.site.signed_in && !public_only {
            match window(&all).await {
                Err(ReadError::Invalid(why)) if why.code == "login_without_right" => None,
                found => Some(found?),
            }
        } else {
            None
        };
        let turned_public = self.site.signed_in && !public_only && window_of_all.is_none();
        let public_only = public_only || turned_public;
        if public_only {
            self.public_pages_only.store(true, Ordering::Relaxed);
        }
        let window = match window_of_all {
            Some(window) => window,
            None => window(fields).await?,
        };
        let images = self.images(&window.items).await?;
        let read = window.items.iter().map(|v| {
            let article = Article {
                id: id(v, "id").ok_or_else(|| note("row_incomplete", kind))?,
                kind: match kind {
                    "pages" => PageKind::Page,
                    _ => PageKind::BlogPost,
                },
                status: text(v, "status").unwrap_or_default(),
                title: rendered(v, "title").unwrap_or_default(),
                slug: text(v, "slug"),
                link: text(v, "link"),
                html: rendered(v, "content"),
                excerpt: rendered(v, "excerpt"),
                date: super::answer::time(v, "date_gmt"),
                image: id(v, "featured_media").and_then(|i| images.get(&i).cloned()),
                has_password: text(v, "password").is_some()
                    || v.get("content")
                        .is_some_and(|c| super::answer::yes(c, "protected")),
            };
            article.record(self.site.address(), &self.settings.own_pages, &self.locale)
        });
        let mut batch = batch(read.collect(), &window);
        if turned_public {
            let told = note("pages_public_only", "");
            match batch.records.first_mut() {
                Some(first) => first.notes.push(told),
                None => batch.skipped.push(told),
            }
        }
        batch.total = None;
        let mark = if public_only { PUBLIC } else { "" };
        batch.next = match (batch.next, kind) {
            (Some(next), _) => Some(format!("{mark}{kind}/{next}")),
            (None, "pages") => Some(format!("{mark}posts/")),
            _ => None,
        };
        Ok(batch)
    }

    async fn images(&self, articles: &[Value]) -> Result<HashMap<SourceId, Picture>, ReadError> {
        let wanted: HashSet<SourceId> = articles
            .iter()
            .filter_map(|v| id(v, "featured_media"))
            .collect();
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let wanted: Vec<SourceId> = wanted.into_iter().collect();
        let query = format!(
            "_fields=id,source_url,alt_text&include={}",
            wanted.join(",")
        );
        let found = self
            .site
            .every(Api::Content, "/wp/v2/media", &query, "media")
            .await?;
        let picture = |v: &Value| {
            let picture = Picture {
                url: text(v, "source_url")?,
                alt: text(v, "alt_text"),
            };
            Some((id(v, "id")?, picture))
        };
        Ok(found.iter().filter_map(picture).collect())
    }

    async fn menus(&self) -> Result<Batch, ReadError> {
        let locations = self
            .site
            .object(Api::Content, "/wp/v2/menu-locations", "menus")
            .await?;
        let mut chosen: Vec<(Place, SourceId)> = Vec::new();
        for (name, location) in locations.as_object().into_iter().flatten() {
            let words = text(location, "description").unwrap_or_default();
            let place = content::place(name).or_else(|| content::place(&words));
            if let (Some(place), Some(menu)) = (place, id(location, "menu"))
                && !chosen.iter().any(|(p, _)| *p == place)
            {
                chosen.push((place, menu));
            }
        }
        let mut read = Vec::new();
        for (place, menu) in chosen {
            let query = format!("menus={menu}");
            let items = self
                .site
                .every(Api::Content, "/wp/v2/menu-items", &query, "menus")
                .await?;
            let entry = |v: &Value| {
                Some(Entry {
                    id: id(v, "id")?,
                    parent: id(v, "parent"),
                    order: v.get("menu_order").and_then(Value::as_i64).unwrap_or(0),
                    label: rendered(v, "title")?,
                    kind: text(v, "type").unwrap_or_default(),
                    object: text(v, "object").unwrap_or_default(),
                    object_id: id(v, "object_id"),
                    url: text(v, "url").unwrap_or_default(),
                })
            };
            let entries: Vec<Entry> = items.iter().filter_map(entry).collect();
            if entries.is_empty() {
                continue;
            }
            let about = (self.site.address(), self.locale.as_str());
            read.push(Ok(content::menu(menu, place, entries, about)));
        }
        if read.is_empty() {
            read.push(Err(note("menu_not_there", "")));
        }
        Ok(batch(
            read,
            &Window {
                items: Vec::new(),
                total: None,
                next: None,
            },
        ))
    }
}

fn batch(read: Vec<Result<Record, Note>>, window: &Window) -> Batch {
    let mut batch = Batch {
        total: window.total,
        next: window.next.clone(),
        ..Batch::default()
    };
    for one in read {
        match one {
            Ok(record) => batch.records.push(record),
            Err(note) => batch.skipped.push(note),
        }
    }
    batch
}

/// Parents first; `all` in the shape of the API.
pub(super) fn categories(
    all: &[Value],
    addresses: &HashMap<SourceId, String>,
    locale: &str,
) -> Vec<Record> {
    parents_first(all)
        .into_iter()
        .filter_map(|(v, parent)| category(v, parent, addresses, locale))
        .collect()
}

fn category(
    v: &Value,
    parent: Option<SourceId>,
    addresses: &HashMap<SourceId, String>,
    locale: &str,
) -> Option<Record> {
    let source = id(v, "id")?;
    let mut words = super::text(locale, &text(v, "name")?, text(v, "slug"));
    words.html = text(v, "description");
    let address = addresses.get(&source).cloned();
    let name = words.title.as_deref().unwrap_or_default();
    let unknown = address
        .is_none()
        .then(|| note("category_address_unknown", name));
    Some(Record {
        notes: unknown.into_iter().collect(),
        old_urls: address.into_iter().collect(),
        data: Data::Category(Category {
            parent,
            image: v.get("image").and_then(picture),
            position: v
                .get("menu_order")
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok()),
            visibility: Visibility::Public,
            texts: vec![words],
        }),
        id: source,
    })
}

fn parents_first(all: &[Value]) -> Vec<(&Value, Option<SourceId>)> {
    let ids: HashSet<SourceId> = all.iter().filter_map(|v| id(v, "id")).collect();
    let parent = |v: &Value| id(v, "parent").filter(|p| ids.contains(p));
    let mut out: Vec<(&Value, Option<SourceId>)> = Vec::new();
    let mut placed: HashSet<SourceId> = HashSet::new();
    let mut rest: Vec<&Value> = all.iter().collect();
    while !rest.is_empty() {
        let (now, later): (Vec<&Value>, Vec<&Value>) = rest
            .iter()
            .partition(|v| parent(v).is_none_or(|p| placed.contains(&p)));
        if now.is_empty() {
            out.extend(later.into_iter().map(|v| (v, None)));
            break;
        }
        placed.extend(now.iter().filter_map(|v| id(v, "id")));
        out.extend(now.into_iter().map(|v| (v, parent(v))));
        rest = later;
    }
    out
}

impl Shop {
    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        let after = cursor.after.as_deref();
        match cursor.part {
            Part::Categories => self.categories(after).await,
            Part::Products => self.products(after).await,
            Part::Customers => {
                self.simple(
                    ("/wc/v3/customers", CUSTOMER, "customers"),
                    after,
                    sales::customer,
                )
                .await
            }
            Part::Orders => self.orders(after).await,
            Part::Pages => self.pages(after).await,
            Part::Menus if self.site.signed_in => self.menus().await,
            Part::Coupons => {
                let net = self.settings.taxed && !self.settings.with_vat;
                let coupon = |v: &Value| sales::coupon(v, &self.settings.currency, net, self.now);
                self.simple(("/wc/v3/coupons", "", "coupons"), after, coupon)
                    .await
            }
            Part::Reviews => {
                let review = |v: &Value| sales::review(v, &self.locale);
                self.simple(
                    ("/wc/v3/products/reviews", REVIEW, "reviews"),
                    after,
                    review,
                )
                .await
            }
            Part::Menus | Part::Marketing | Part::Redirects => Ok(Batch::default()),
        }
    }
}
