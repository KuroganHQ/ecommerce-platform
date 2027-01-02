//! Reading a WooCommerce shop (SHOP-310) over its REST API and from its exported files.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use commerce::moving::decimal::Decimal;
use commerce::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use commerce::moving::record::{
    At, Benefit, Category, CategoryRef, Coupon, Customer, Data, Menu, Note, Order, Page, PageKind,
    Place, Product, Record, Review, Target, Tracking, Variant, Vat, Visibility,
};
use commerce::moving::woocommerce::{About, Access, Export, Shop};
use platform::http::SafeClient;
use serde_json::{Value, json};

const REST: &str = include_str!("../../../../fixtures/woocommerce/rest.json");
const PRODUCTS: &str = include_str!("../../../../fixtures/woocommerce/products.csv");
const CZECH: &str = include_str!("../../../../fixtures/woocommerce/header-cs.csv");
const SLOVAK: &str = include_str!("../../../../fixtures/woocommerce/header-sk.csv");
const CONTENT: &str = include_str!("../../../../fixtures/woocommerce/content.wxr.xml");
const KEY: (&str, &str) = ("ck_read", "cs_secret");
const LOGIN: (&str, &str) = ("jana", "abcd efgh ijkl");

fn now() -> At {
    "2027-01-10T12:00:00Z".parse().unwrap()
}

fn dec(s: &str) -> Decimal {
    Decimal::parse(s).unwrap()
}

type Fault = (u16, Vec<(&'static str, String)>, String);

#[derive(Default)]
struct State {
    routes: HashMap<String, Value>,
    /// What a route answers instead of its data.
    faults: HashMap<String, Fault>,
    by_query: bool,
    asked: Vec<String>,
}

/// The old shop: pages, offsets, keys and refusals as WordPress gives them.
#[derive(Clone)]
struct Old {
    state: Arc<Mutex<State>>,
    address: String,
}

impl Old {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let routes = serde_json::from_str(&REST.replace("https://obchod.example", &address));
        let state = Arc::new(Mutex::new(State {
            routes: routes.unwrap(),
            ..State::default()
        }));
        let of_server = state.clone();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let answer = answer(&mut of_server.lock().unwrap(), &uri, &headers);
            async move { answer }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { state, address }
    }

    fn change(&self, route: &str, f: impl FnOnce(&mut Vec<Value>)) {
        let mut state = self.state.lock().unwrap();
        f(state.routes.get_mut(route).unwrap().as_array_mut().unwrap());
    }

    fn fail(&self, route: &str, status: u16, headers: &[(&'static str, &str)], body: &str) {
        let headers = headers.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        let mut state = self.state.lock().unwrap();
        state
            .faults
            .insert(route.into(), (status, headers, body.into()));
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().asked)
    }

    async fn connect_with(
        &self,
        key: (&str, &str),
        login: Option<(&str, &str)>,
    ) -> Result<Shop, ReadError> {
        let http = SafeClient::new(["localhost".to_owned()]).unwrap();
        let access = Access {
            address: &self.address,
            key,
            login,
            locale: "cs",
            now: now(),
        };
        Shop::connect(&http, &access).await
    }

    async fn connect(&self) -> Shop {
        self.connect_with(KEY, None).await.unwrap()
    }
}

fn basic((user, password): (&str, &str)) -> String {
    use base64::Engine;
    let pair = format!("{user}:{password}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(pair)
    )
}

fn refuse(status: u16, code: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    (
        status,
        Json(json!({"code": code, "message": "Ne.", "data": {}})),
    )
        .into_response()
}

fn web_page(status: u16) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    (status, "<!doctype html><p>Stránka nenalezena</p>").into_response()
}

fn answer(state: &mut State, uri: &Uri, headers: &HeaderMap) -> Response {
    state.asked.push(uri.to_string());
    let url = reqwest::Url::parse(&format!("http://x{uri}")).unwrap();
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let route = match (state.by_query, query.get("rest_route")) {
        (true, Some(route)) => route.clone(),
        (false, None) if uri.path().starts_with("/wp-json/") => {
            uri.path()["/wp-json".len()..].into()
        }
        _ => return web_page(404),
    };
    if let Some((status, extra, body)) = state.faults.get(&route) {
        let mut res = (StatusCode::from_u16(*status).unwrap(), body.clone()).into_response();
        for (name, value) in extra {
            res.headers_mut().insert(*name, value.parse().unwrap());
        }
        return res;
    }
    let sent = headers
        .get(header::AUTHORIZATION)
        .map(|v| v.to_str().unwrap());
    let signed_in = sent == Some(basic(LOGIN).as_str());
    if route.starts_with("/wc/") && sent != Some(basic(KEY).as_str()) {
        return refuse(401, "woocommerce_rest_authentication_error");
    }
    if route.starts_with("/wp/v2/menu") && !signed_in {
        return refuse(401, "rest_cannot_view");
    }
    let Some(data) = state.routes.get(&route) else {
        return refuse(404, "rest_no_route");
    };
    let Value::Array(all) = data else {
        return Json(data.clone()).into_response();
    };
    let number = |key: &str| query.get(key).and_then(|v| v.parse::<usize>().ok());
    let is = |v: &Value, key: &str, wanted: &str| v[key].to_string().trim_matches('"') == wanted;
    let included: Option<Vec<&str>> = query.get("include").map(|i| i.split(',').collect());
    let statuses = query.get("status").filter(|_| signed_in);
    let mut found: Vec<Value> = all
        .iter()
        .filter(|v| {
            included
                .as_ref()
                .is_none_or(|ids| ids.iter().any(|id| is(v, "id", id)))
        })
        .filter(|v| query.get("menus").is_none_or(|menu| is(v, "menus", menu)))
        .filter(|v| {
            let shown = statuses.map_or("publish", String::as_str);
            !route.starts_with("/wp/v2/p")
                || v["status"]
                    .as_str()
                    .is_none_or(|s| shown.split(',').any(|o| o == s))
        })
        .cloned()
        .collect();
    if query.get("orderby").is_some_and(|by| by == "id") {
        found.sort_by_key(|v| v["id"].as_u64());
    }
    if !signed_in {
        for v in found
            .iter_mut()
            .filter(|v| v["content"]["protected"] == true)
        {
            v["content"]["rendered"] = json!("");
        }
    }
    let size = number("per_page").unwrap_or(10);
    let from = number("offset").unwrap_or_else(|| (number("page").unwrap_or(1) - 1) * size);
    let total = found.len();
    let mut page: Vec<Value> = found.into_iter().skip(from).take(size).collect();
    if let Some(fields) = query.get("_fields") {
        let wanted: Vec<&str> = fields.split(',').collect();
        for v in page.iter_mut().filter_map(Value::as_object_mut) {
            v.retain(|key, _| wanted.contains(&key.as_str()));
        }
    }
    ([("x-wp-total", total.to_string())], Json(page)).into_response()
}

async fn read_all(reader: &impl Reader, part: Part) -> Result<(Vec<Record>, Vec<Note>), ReadError> {
    let (mut records, mut skipped, mut after) = (Vec::new(), Vec::new(), None);
    loop {
        let batch: Batch = reader.read(&Cursor { part, after }).await?;
        records.extend(batch.records);
        skipped.extend(batch.skipped);
        after = batch.next;
        if after.is_none() {
            return Ok((records, skipped));
        }
    }
}

macro_rules! data {
    ($record:expr, $kind:ident) => {
        match &$record.data {
            Data::$kind(data) => data,
            other => panic!("{other:?}"),
        }
    };
}

fn by_id<'a>(records: &'a [Record], id: &str) -> &'a Record {
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    records
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("{id} is not in {ids:?}"))
}

fn product<'a>(records: &'a [Record], id: &str) -> &'a Product {
    data!(by_id(records, id), Product)
}

fn stock(v: &Variant) -> Tracking {
    v.stock.as_ref().unwrap().tracking
}

fn notes(notes: &[Note]) -> Vec<(&str, Option<&str>, &str)> {
    notes
        .iter()
        .map(|n| (n.code.as_str(), n.field.as_deref(), n.at.as_str()))
        .collect()
}

#[tokio::test]
async fn prices_that_are_only_on_variations_come_with_them() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    let shirt = by_id(&records, "101");
    assert_eq!(
        shirt.old_urls,
        [format!(
            "{}/obchod/obleceni/tricka-mikiny/tricko-basic/",
            old.address
        )]
    );
    assert_eq!(
        notes(&shirt.notes),
        [("disabled_variant", Some("0006-L"), "Tričko Basic")]
    );
    let p = data!(shirt, Product);
    assert_eq!(p.options, ["Barva"]);
    assert_eq!(
        p.parameters,
        [("Materiál".to_owned(), "bavlna, elastan".to_owned())]
    );
    assert_eq!(p.brand.as_deref(), Some("Nitka"));
    assert_eq!(p.categories, [CategoryRef::Id("11".into())]);
    assert_eq!(
        p.texts[0].brief.as_deref(),
        Some("<p>Každodenní tričko.</p>")
    );
    let [dark, sand] = p.variants.as_slice() else {
        panic!("{:?}", p.variants)
    };
    assert_eq!(
        (dark.id.as_str(), dark.values.as_slice()),
        ("102", &["Inkoust".to_owned()][..])
    );
    assert_eq!(dark.sku.as_deref(), Some("0006-I"));
    assert_eq!(dark.ean.as_deref(), Some("0850012345677"));
    assert_eq!(dark.grams, Some(dec("180")));
    assert_eq!(
        (stock(dark), stock(sand)),
        (Tracking::Tracked(dec("6")), Tracking::Tracked(dec("2")))
    );
    assert_eq!((dark.picture, sand.picture), (Some(0), Some(1)));
    assert_eq!(p.pictures.len(), 2);
    assert_eq!(sand.prices[0].amount, dec("200.00"));
    assert_eq!(sand.prices[0].regular, None);
}

#[tokio::test]
async fn a_sale_runs_by_the_clock_of_the_old_shop() {
    let old = Old::start().await;
    let http = SafeClient::new(["localhost".to_owned()]).unwrap();
    for (now, amount, regular) in [
        ("2027-01-01T22:59:59Z", "200.00", None),
        ("2027-01-01T23:00:00Z", "180.00", Some("200.00")),
        ("2027-01-20T22:59:59Z", "180.00", Some("200.00")),
        ("2027-01-20T23:00:00Z", "200.00", None),
    ] {
        let access = Access {
            address: &old.address,
            key: KEY,
            login: None,
            locale: "cs",
            now: now.parse().unwrap(),
        };
        let shop = Shop::connect(&http, &access).await.unwrap();
        let (records, _) = read_all(&shop, Part::Products).await.unwrap();
        let price = &product(&records, "101").variants[0].prices[0];
        assert_eq!(price.amount, dec(amount), "{now}");
        assert_eq!(price.regular, regular.map(dec), "{now}");
        let ends = regular.map(|_| "2027-01-20T22:59:59Z".parse().unwrap());
        assert_eq!(price.sale_ends, ends, "{now}");
    }
}

#[tokio::test]
async fn a_variation_for_any_value_becomes_one_variant_per_value() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    let record = by_id(&records, "110");
    let p = data!(record, Product);
    let found: Vec<(&str, String, Option<&str>)> = p
        .variants
        .iter()
        .map(|v| (v.id.as_str(), v.values.join("/"), v.sku.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("111:Popel/S", "Popel/S".to_owned(), None),
            ("111:Popel/M", "Popel/M".to_owned(), None),
            ("111:Popel/L", "Popel/L".to_owned(), None),
            ("112", "Jíl/M".to_owned(), Some("MIKINA-JIL-M")),
        ]
    );
    assert_eq!(stock(&p.variants[0]), Tracking::Shared(dec("4")));
    assert_eq!(stock(&p.variants[3]), Tracking::Untracked);
    assert_eq!(
        p.variants[3].picture,
        Some(1),
        "the variation's own picture joins the gallery"
    );
    assert!(notes(&record.notes).contains(&("any_value", Some("Velikost"), "Mikina")));
}

#[tokio::test]
async fn stock_of_the_parent_is_shared_and_not_given_to_each_variant() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    let caps = by_id(&records, "120");
    let shared = data!(caps, Product)
        .variants
        .iter()
        .map(stock)
        .collect::<Vec<_>>();
    assert_eq!(
        shared,
        [Tracking::Shared(dec("8")), Tracking::Shared(dec("8"))]
    );
    assert_eq!(notes(&caps.notes), [("shared_stock", None, "Kšiltovka")]);
    let codes = data!(caps, Product).variants.iter();
    assert!(
        codes.map(|v| &v.sku).all(Option::is_none),
        "the product's own code is not theirs"
    );
    let book = &product(&records, "130").variants[0];
    assert_eq!(stock(book), Tracking::Tracked(dec("0")), "sold below zero");
    assert!(book.stock.as_ref().unwrap().sell_when_out);
    let socks = &product(&records, "161").variants[0];
    assert_eq!(stock(socks), Tracking::Tracked(dec("0")));
    assert_eq!(
        stock(&product(&records, "131").variants[0]),
        Tracking::Untracked
    );
}

#[tokio::test]
async fn a_price_says_which_vat_rate_belongs_to_it() {
    let old = Old::start().await;
    let vat = async |id: &str| {
        let (records, _) = read_all(&old.connect().await, Part::Products)
            .await
            .unwrap();
        product(&records, id).variants[0].prices[0].vat
    };
    assert_eq!(vat("131").await, Vat::Excluded(Some(dec("21"))));
    assert_eq!(vat("130").await, Vat::Excluded(Some(dec("12"))));
    assert_eq!(vat("132").await, Vat::Included, "not taxed");
    old.change("/wc/v3/settings/tax", |s| s[0]["value"] = json!("yes"));
    assert_eq!(vat("130").await, Vat::IncludedAt(dec("12")));
    old.change("/wc/v3/taxes", |rates| rates.clear());
    assert_eq!(vat("130").await, Vat::Included);
    old.change("/wc/v3/settings/tax", |s| s[0]["value"] = json!("no"));
    assert_eq!(vat("130").await, Vat::Excluded(None));
    old.change("/wc/v3/settings/general", |s| s[2]["value"] = json!("no"));
    assert_eq!(
        vat("130").await,
        Vat::Included,
        "a shop that charges no VAT"
    );
}

#[tokio::test]
async fn products_that_are_not_public_stay_hidden_and_keep_no_old_address() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    for (id, visibility, addresses) in [
        ("150", Visibility::Hidden, 0),
        ("151", Visibility::Hidden, 0),
        ("152", Visibility::Restricted, 1),
        ("153", Visibility::Hidden, 1),
        ("130", Visibility::Public, 1),
    ] {
        assert_eq!(product(&records, id).visibility, visibility, "{id}");
        assert_eq!(by_id(&records, id).old_urls.len(), addresses, "{id}");
    }
    let plain = format!("{}/?product=kniha-o-strizich", old.address);
    assert_eq!(by_id(&records, "130").old_urls, [plain]);
}

#[tokio::test]
async fn products_we_cannot_sell_are_named() {
    let old = Old::start().await;
    let (records, skipped) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    assert_eq!(
        notes(&skipped),
        [
            ("unsupported_type", Some("grouped"), "Letní sada"),
            ("unsupported_type", Some("external"), "Kniha jinde"),
            ("unsupported_type", Some("subscription"), "Klub"),
            ("no_variants", None, "Prázdné tričko"),
        ]
    );
    assert_eq!(
        notes(&by_id(&records, "132").notes),
        [("downloadable", None, "Dobrovolný příspěvek")]
    );
}

#[tokio::test]
async fn all_variations_are_joined_before_a_product_is_handed_over() {
    let old = Old::start().await;
    old.change("/wc/v3/products/120/variations", |all| {
        let first = all[0].clone();
        all.clear();
        for n in 0..230 {
            let mut v = first.clone();
            v["id"] = json!(1000 + n);
            v["attributes"][0]["option"] = json!(format!("{n}"));
            all.push(v);
        }
    });
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    assert_eq!(product(&records, "120").variants.len(), 230);
}

#[tokio::test]
async fn nothing_is_missed_or_doubled_when_the_shop_changes_while_we_read() {
    let old = Old::start().await;
    old.change("/wc/v3/products", |all| {
        let first = all.iter().find(|p| p["id"] == 131).unwrap().clone();
        all.clear();
        for id in 1..=100 {
            let mut p = first.clone();
            p["id"] = json!(id * 10);
            all.push(p);
        }
    });
    let shop = old.connect().await;
    let (mut ids, mut after) = (Vec::new(), None);
    let mut turn = 0;
    loop {
        let batch = shop
            .read(&Cursor {
                part: Part::Products,
                after,
            })
            .await
            .unwrap();
        ids.extend(
            batch
                .records
                .into_iter()
                .map(|r| r.id.parse::<u64>().unwrap()),
        );
        after = batch.next;
        if after.is_none() {
            break;
        }
        turn += 1;
        old.change("/wc/v3/products", |all| match turn {
            1 => {
                all.drain(0..3);
                let mut added = all[0].clone();
                added["id"] = json!(5000);
                all.push(added);
            }
            2 => {
                all.drain(0..30);
            }
            _ => {}
        });
    }
    let wanted: Vec<u64> = (1..=100).map(|n| n * 10).chain([5000]).collect();
    assert_eq!(ids, wanted);
}

#[tokio::test]
async fn categories_come_after_their_parents_with_their_old_address() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Categories)
        .await
        .unwrap();
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["12", "20", "11"]);
    let shirts: &Category = data!(records[2], Category);
    assert_eq!(shirts.parent.as_deref(), Some("20"));
    assert_eq!(shirts.texts[0].title.as_deref(), Some("Trička & mikiny"));
    assert_eq!(shirts.position, Some(1));
    assert_eq!(
        shirts.image.as_ref().unwrap().alt.as_deref(),
        Some("Tmavé tričko")
    );
    let address = format!("{}/kategorie-produktu/obleceni/tricka-mikiny/", old.address);
    assert_eq!(records[2].old_urls, [address]);

    old.change("/wc/v3/products/categories", |all| {
        all[2]["parent"] = json!(11)
    });
    old.fail(
        "/wp/v2/product_cat",
        404,
        &[],
        r#"{"code":"rest_no_route"}"#,
    );
    let (records, _) = read_all(&old.connect().await, Part::Categories)
        .await
        .unwrap();
    assert_eq!(
        records.len(),
        3,
        "two categories that are each other's parent"
    );
    assert_eq!(
        notes(&records[0].notes),
        [("no_old_address", None, "Doplňky")]
    );
}

#[tokio::test]
async fn customers_bring_both_addresses_once() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect().await, Part::Customers)
        .await
        .unwrap();
    let jana: &Customer = data!(by_id(&records, "501"), Customer);
    assert_eq!(jana.name.as_deref(), Some("Jana Nováková"));
    assert_eq!(jana.phone.as_deref(), Some("+420 777 123 456"));
    let streets: Vec<&str> = jana
        .addresses
        .iter()
        .filter_map(|a| a.street.as_deref())
        .collect();
    assert_eq!(streets, ["Dlouhá 12", "Krátká 3, 2. patro"]);
    let petr: &Customer = data!(by_id(&records, "502"), Customer);
    assert_eq!((petr.name.as_deref(), petr.addresses.len()), (None, 0));
    old.change("/wc/v3/customers", |all| {
        all[0]["shipping"] = all[0]["billing"].clone()
    });
    let (records, _) = read_all(&old.connect().await, Part::Customers)
        .await
        .unwrap();
    let jana: &Customer = data!(by_id(&records, "501"), Customer);
    assert_eq!(jana.addresses.len(), 1);
}

#[tokio::test]
async fn an_order_states_what_was_paid_with_vat_and_what_came_back() {
    let old = Old::start().await;
    let (records, skipped) = read_all(&old.connect().await, Part::Orders).await.unwrap();
    assert_eq!(
        notes(&skipped),
        [("open_order", Some("processing"), "1050")]
    );
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["1042", "1052"], "a cart is no order");
    let o: &Order = data!(records[0], Order);
    assert_eq!(
        (o.customer.as_deref(), o.email.as_deref()),
        (Some("501"), Some("jana@example.com"))
    );
    assert_eq!((o.total, o.tax), (dec("492.04"), Some(dec("85.40"))));
    assert_eq!(o.discount, Some(dec("43.56")));
    let shipping = o.shipping.as_ref().unwrap();
    assert_eq!(
        (shipping.name.as_str(), shipping.amount),
        ("Zásilkovna", Some(dec("100")))
    );
    assert_eq!(o.lines[0].total, Some(dec("392.04")));
    assert_eq!(
        (o.lines[0].product.as_deref(), o.lines[0].quantity),
        (Some("101"), dec("2"))
    );
    assert_eq!(o.refunds.len(), 1);
    assert_eq!(o.refunds[0].amount, dec("196.02"));
    assert_eq!(
        o.refunds[0].at,
        Some("2026-12-15T18:05:01Z".parse().unwrap())
    );
    assert_eq!(o.placed_at, "2026-12-10T17:14:11Z".parse::<At>().unwrap());
    assert_eq!(o.note.as_deref(), Some("Zvonek nefunguje"));
    let guest: &Order = data!(records[1], Order);
    assert_eq!(
        (guest.number.as_str(), guest.customer.as_deref()),
        ("2026-0052", None)
    );
    let payment = guest.payment.as_ref().unwrap();
    assert_eq!(
        (payment.name.as_str(), payment.amount),
        ("Dobírka", Some(dec("40")))
    );
    assert_eq!(guest.delivery, None);
}

#[tokio::test]
async fn only_coupons_whose_whole_rule_is_known_are_taken() {
    let old = Old::start().await;
    let (records, skipped) = read_all(&old.connect().await, Part::Coupons).await.unwrap();
    let ten: &Coupon = data!(by_id(&records, "780"), Coupon);
    assert_eq!(
        (ten.code.as_str(), ten.benefit),
        ("leto10", Benefit::Percent(dec("10.00")))
    );
    assert_eq!(ten.uses_left, Some(97));
    assert_eq!(ten.ends_at, Some("2027-08-31T22:00:00Z".parse().unwrap()));
    assert_eq!(
        data!(by_id(&records, "781"), Coupon).benefit,
        Benefit::FreeShipping
    );
    assert_eq!(
        notes(&skipped),
        [
            ("coupon_left_out", Some("without_vat"), "sto"),
            ("coupon_left_out", Some("categories"), "trika"),
            ("coupon_left_out", Some("expired"), "loni"),
            ("coupon_left_out", Some("used_up"), "prvnich5"),
            ("coupon_left_out", Some("per_customer"), "jednou"),
        ]
    );
    old.change("/wc/v3/settings/tax", |s| s[0]["value"] = json!("yes"));
    let (records, _) = read_all(&old.connect().await, Part::Coupons).await.unwrap();
    let fixed: &Coupon = data!(by_id(&records, "782"), Coupon);
    assert_eq!(fixed.benefit, Benefit::Fixed(dec("100.00")));
    assert_eq!(
        (fixed.minimum, fixed.currency.as_deref()),
        (Some(dec("500.00")), Some("CZK"))
    );
}

#[tokio::test]
async fn a_review_needs_its_stars() {
    let old = Old::start().await;
    let (records, skipped) = read_all(&old.connect().await, Part::Reviews).await.unwrap();
    let review: &Review = data!(records[0], Review);
    assert_eq!((review.product.as_str(), review.rating), ("101", 5));
    assert_eq!(
        notes(&skipped),
        [("incomplete_review", Some("rating"), "Petr")]
    );
    let asked = old.asked();
    let reviews = asked
        .iter()
        .find(|uri| uri.contains("/reviews?_fields="))
        .unwrap();
    assert!(!reviews.contains("reviewer_email"));
}

fn published(records: &[Record]) -> Vec<(&str, PageKind, bool)> {
    records
        .iter()
        .map(|r| {
            let page: &Page = data!(r, Page);
            (r.id.as_str(), page.kind, page.published_at.is_some())
        })
        .collect()
}

#[tokio::test]
async fn public_pages_and_posts_need_no_second_key() {
    let old = Old::start().await;
    let shop = old.connect().await;
    assert!(!shop.parts().contains(&Part::Menus));
    let (records, skipped) = read_all(&shop, Part::Pages).await.unwrap();
    assert_eq!(
        published(&records),
        [
            ("721", PageKind::Page, true),
            ("733", PageKind::Page, true),
            ("723", PageKind::BlogPost, true),
        ]
    );
    let care: &Page = data!(records[0], Page);
    assert_eq!(
        care.texts[0].title.as_deref(),
        Some("Péče o oblečení – rady")
    );
    assert!(care.image.as_ref().unwrap().url.ends_with("/tee-sand.jpg"));
    assert_eq!(
        records[0].old_urls,
        [format!("{}/o-nas/pece-o-obleceni/", old.address)]
    );
    assert_eq!(notes(&records[1].notes), [("shortcode", None, "Kontakt")]);
    assert_eq!(
        notes(&skipped),
        [
            ("home_page", None, "Domů"),
            ("page_of_the_shop", None, "Obchod"),
            ("page_of_the_shop", None, "Košík"),
            ("page_with_password", None, "Ceník pro partnery"),
        ]
    );
}

#[tokio::test]
async fn a_login_adds_drafts_that_are_never_published() {
    let old = Old::start().await;
    let shop = old.connect_with(KEY, Some(LOGIN)).await.unwrap();
    let (records, _) = read_all(&shop, Part::Pages).await.unwrap();
    for (id, code) in [
        ("731", Some("page_with_password")),
        ("732", None),
        ("736", Some("private_page")),
    ] {
        let page: &Page = data!(by_id(&records, id), Page);
        assert_eq!(page.published_at, None, "{id}");
        assert!(by_id(&records, id).old_urls.is_empty(), "{id}");
        let found = by_id(&records, id).notes.first().map(|n| n.code.as_str());
        assert_eq!(found, code, "{id}");
    }
}

#[tokio::test]
async fn menus_point_to_what_moves() {
    let old = Old::start().await;
    let shop = old.connect_with(KEY, Some(LOGIN)).await.unwrap();
    assert!(shop.parts().contains(&Part::Menus));
    let (records, _) = read_all(&shop, Part::Menus).await.unwrap();
    let mut places = HashMap::new();
    for record in &records {
        let menu: &Menu = data!(record, Menu);
        places.insert(matches!(menu.place, Place::Main), menu);
    }
    let main = places[&true];
    let targets: Vec<&Target> = main.items.iter().map(|i| &i.target).collect();
    assert_eq!(
        targets,
        [
            &Target::Home,
            &Target::Category("20".into()),
            &Target::Product("131".into()),
            &Target::Url(format!("{}/obchod/", old.address)),
            &Target::Url("https://instagram.example/obchod".into()),
        ]
    );
    let child = &main.items[1].children[0];
    assert_eq!(child.labels["cs"], "Trička & mikiny");
    assert_eq!(places[&false].items[0].target, Target::Page("733".into()));

    old.fail(
        "/wp/v2/menu-locations",
        403,
        &[],
        r#"{"code":"rest_cannot_view"}"#,
    );
    let refused = read_all(&shop, Part::Menus).await.unwrap_err();
    assert!(matches!(refused, ReadError::Scope(what) if what == "menus"));
}

#[tokio::test]
async fn a_site_without_permalinks_is_read_through_its_query_route() {
    let old = Old::start().await;
    old.state.lock().unwrap().by_query = true;
    let (records, _) = read_all(&old.connect().await, Part::Products)
        .await
        .unwrap();
    assert_eq!(product(&records, "101").variants.len(), 2);
    assert!(
        old.asked()
            .iter()
            .skip(1)
            .all(|uri| uri.starts_with("/?rest_route=/w"))
    );
}

#[tokio::test]
async fn every_refusal_has_its_own_name() {
    let old = Old::start().await;
    let wrong = old
        .connect_with(("ck_read", "cs_other"), None)
        .await
        .err()
        .unwrap();
    assert!(matches!(wrong, ReadError::Credentials), "{wrong:?}");
    let shop = old.connect().await;
    let orders = "/wc/v3/orders";
    let code = |code: &str| format!(r#"{{"code":"{code}"}}"#);
    let html = "<html>Ověřujeme, že nejste robot</html>";
    let read = async |status: u16, headers: &[(&'static str, &str)], body: &str| {
        old.fail(orders, status, headers, body);
        read_all(&shop, Part::Orders).await.unwrap_err()
    };
    let e = read(401, &[], &code("woocommerce_rest_authentication_error")).await;
    assert!(matches!(e, ReadError::Credentials), "{e:?}");
    let e = read(403, &[], &code("woocommerce_rest_cannot_view")).await;
    assert!(
        matches!(&e, ReadError::Scope(what) if what == "orders"),
        "{e:?}"
    );
    for (status, body) in [
        (401, html.to_owned()),
        (401, code("rest_login_required")),
        (403, html.to_owned()),
        (200, html.to_owned()),
        (500, html.to_owned()),
    ] {
        let e = read(status, &[], &body).await;
        assert!(matches!(e, ReadError::Blocked(_)), "{status} {body}: {e:?}");
    }
    let at = |s: &str| s.parse::<At>().unwrap();
    for (status, wait, until) in [
        (429, Some("30"), "2027-01-10T12:00:30Z"),
        (429, None, "2027-01-10T12:01:00Z"),
        (
            503,
            Some("Sun, 10 Jan 2027 12:05:00 GMT"),
            "2027-01-10T12:05:00Z",
        ),
        (429, Some("99999999"), "2027-01-10T13:00:00Z"),
    ] {
        let headers: Vec<(&'static str, &str)> =
            wait.map(|w| ("retry-after", w)).into_iter().collect();
        let e = read(status, &headers, html).await;
        assert!(
            matches!(e, ReadError::RetryAt(t) if t == at(until)),
            "{e:?}"
        );
    }
}

#[tokio::test]
async fn a_moved_shop_is_told_by_its_new_address_and_gets_no_key() {
    let old = Old::start().await;
    let new = "https://www.obchod.example/wp-json/wc/v3/settings/general?consumer=x";
    old.fail("/wc/v3/settings/general", 301, &[("location", new)], "");
    let Some(ReadError::Invalid(note)) = old.connect_with(KEY, None).await.err() else {
        panic!("a redirect is not an answer")
    };
    assert_eq!(
        (note.code.as_str(), note.at.as_str()),
        ("moved_address", "https://www.obchod.example")
    );
}

#[tokio::test]
async fn a_site_without_woocommerce_says_so() {
    let old = Old::start().await;
    old.state.lock().unwrap().routes.clear();
    let Some(ReadError::Invalid(note)) = old.connect_with(KEY, None).await.err() else {
        panic!("there is no shop")
    };
    assert_eq!(note.code, "not_woocommerce");
    old.fail("/wc/v3/settings/general", 404, &[], "<p>Nic tu není</p>");
    let Some(ReadError::Invalid(note)) = old.connect_with(KEY, None).await.err() else {
        panic!("there is no WordPress")
    };
    assert_eq!(note.code, "not_woocommerce");
}

fn about() -> About<'static> {
    About {
        locale: "cs",
        currency: "CZK",
        prices_with_vat: true,
        now: now(),
    }
}

fn open(products: Option<&str>, content: Option<&str>) -> Result<Export, ReadError> {
    Export::open(
        products.map(str::as_bytes),
        content.map(str::as_bytes),
        &about(),
    )
}

#[tokio::test]
async fn the_product_file_gives_what_the_key_would() {
    let export = open(Some(PRODUCTS), Some(CONTENT)).unwrap();
    assert_eq!(export.parts(), [Part::Products, Part::Pages, Part::Menus]);
    let (records, skipped) = read_all(&export, Part::Products).await.unwrap();
    assert_eq!(
        notes(&skipped),
        [
            ("unsupported_type", Some("grouped"), "Sada nádobí"),
            ("unsupported_type", Some("external"), "Kniha jinde"),
            ("no_variants", None, "Prázdné tričko"),
            ("missing_parent", Some("id:999"), "Ztracená - L"),
        ]
    );
    let mug = by_id(&records, "10");
    assert_eq!(
        mug.old_urls,
        ["https://obchod.example/produkt/hrnek-rano-modry/"]
    );
    let p = data!(mug, Product);
    let path = |names: &[&str]| CategoryRef::Path(names.iter().map(|n| (*n).to_owned()).collect());
    assert_eq!(
        p.categories,
        [path(&["Kuchyně", "Hrnky, šálky"]), path(&["Dárky"])]
    );
    let v = &p.variants[0];
    assert_eq!(
        (v.sku.as_deref(), v.grams),
        (Some("00123"), Some(dec("350")))
    );
    assert_eq!(
        (v.prices[0].amount, v.prices[0].regular),
        (dec("149"), Some(dec("199.5")))
    );
    assert_eq!(p.pictures.len(), 2);
    assert!(
        p.texts[0]
            .html
            .as_ref()
            .unwrap()
            .contains("<strong>0,3 l</strong>")
    );

    let shirt = by_id(&records, "11");
    let p = data!(shirt, Product);
    assert_eq!(p.options, ["Barva", "Velikost"]);
    assert_eq!(p.parameters, [("Materiál".to_owned(), "bavlna".to_owned())]);
    let rows: Vec<String> = p.variants.iter().map(|v| v.values.join("/")).collect();
    assert_eq!(rows, ["Modrá/S", "Bílá, krémová/M", "Modrá/M"]);
    assert_eq!(
        notes(&shirt.notes),
        [
            ("disabled_variant", Some("TRICKO-M-M"), "Tričko Basic"),
            ("any_value", Some("Velikost"), "Tričko Basic"),
        ]
    );
    let hoodie = product(&records, "24");
    assert_eq!(stock(&hoodie.variants[0]), Tracking::Shared(dec("8")));
    assert_eq!(
        stock(&product(&records, "20").variants[0]),
        Tracking::Tracked(dec("0"))
    );
    assert_eq!(
        notes(&by_id(&records, "19").notes),
        [("downloadable", None, "Střih v PDF")]
    );
}

#[tokio::test]
async fn the_czech_and_slovak_file_say_the_same_as_the_english_one() {
    let (_, rows) = PRODUCTS.split_once('\n').unwrap();
    let english = read_all(&open(Some(PRODUCTS), None).unwrap(), Part::Products)
        .await
        .unwrap();
    for header in [CZECH, SLOVAK] {
        let file = format!("{}\n{rows}", header.trim_end());
        let other = read_all(&open(Some(&file), None).unwrap(), Part::Products)
            .await
            .unwrap();
        assert_eq!(other, english);
    }
}

#[tokio::test]
async fn the_product_file_knows_sales_and_classes_of_vat() {
    let file = "ID,Type,SKU,Name,Published,Visibility in catalog,Tax status,Tax class,Backorders allowed?,Stock,Sale price,Regular price,Date sale price starts,Date sale price ends,Brands,Images,Image alt text
1,simple,A,Běží,1,visible,taxable,snizena,notify,3,80,100,2027-01-10,2027-01-10,Nitka,\"https://x.example/a.jpg, https://x.example/b.jpg\", | Zezadu
2,simple,B,Skončila,1,hidden,none,,0,3,80,100,2027-01-01 0:00:00,2027-01-09 23:59:59,,,
3,simple,C,Začne,-1,visible,taxable,,0,,80,100,2027-01-10 13:00:01,,,,
";
    let net = About {
        prices_with_vat: false,
        ..about()
    };
    let export = Export::open(Some(file.as_bytes()), None, &net).unwrap();
    let (records, _) = read_all(&export, Part::Products).await.unwrap();
    let price = |id: &str| product(&records, id).variants[0].prices[0].clone();
    assert_eq!(
        (price("1").amount, price("1").regular),
        (dec("80"), Some(dec("100")))
    );
    assert_eq!(
        price("1").sale_ends,
        Some("2027-01-10T22:59:59Z".parse().unwrap())
    );
    assert_eq!(price("1").vat, Vat::Excluded(None));
    assert_eq!(
        (price("2").amount, price("2").vat),
        (dec("100"), Vat::Included)
    );
    assert_eq!(price("3").amount, dec("100"));
    let first = by_id(&records, "1");
    assert_eq!(
        notes(&first.notes),
        [("unknown_vat_rate", Some("snizena"), "Běží")]
    );
    let p = product(&records, "1");
    assert_eq!(p.brand.as_deref(), Some("Nitka"));
    assert!(p.variants[0].stock.as_ref().unwrap().sell_when_out);
    let alts: Vec<Option<&str>> = p.pictures.iter().map(|p| p.alt.as_deref()).collect();
    assert_eq!(alts, [None, Some("Zezadu")]);
    for id in ["2", "3"] {
        assert_eq!(product(&records, id).visibility, Visibility::Hidden);
    }
}

#[tokio::test]
async fn the_wordpress_file_gives_pages_posts_and_menus() {
    let export = open(None, Some(CONTENT)).unwrap();
    let (records, skipped) = read_all(&export, Part::Pages).await.unwrap();
    assert_eq!(notes(&skipped), [("page_of_the_shop", None, "Košík")]);
    assert_eq!(
        published(&records),
        [
            ("721", PageKind::Page, true),
            ("731", PageKind::Page, false),
            ("733", PageKind::BlogPost, false),
        ]
    );
    let care: &Page = data!(records[0], Page);
    assert_eq!(care.texts[0].title.as_deref(), Some("Péče & rady"));
    let html = care.texts[0].html.as_deref().unwrap();
    assert!(
        html.starts_with("<p>Perte na 30 °C.<br>Nesušte v sušičce.</p>"),
        "{html}"
    );
    let image = care.image.as_ref().unwrap();
    assert!(image.url.ends_with("/hrnek.jpg"));
    assert_eq!(image.alt.as_deref(), Some("Hrnek na stole"));
    assert_eq!(
        notes(&records[0].notes),
        [("shortcode", None, "Péče & rady")]
    );

    let (records, _) = read_all(&export, Part::Menus).await.unwrap();
    let main: &Menu = data!(records[0], Menu);
    assert_eq!(main.place, Place::Main);
    assert_eq!(
        notes(&records[0].notes),
        [("menu_place_guessed", None, "navigace")]
    );
    assert_eq!(main.items[0].target, Target::Category("20".into()));
    let child = &main.items[0].children[0];
    assert_eq!(child.target, Target::Page("721".into()));
    assert_eq!(
        child.labels["cs"], "Péče & rady",
        "the menu leaves the name to the page"
    );
}

#[test]
fn a_file_that_is_not_the_right_one_is_refused_by_name() {
    let code = |products: Option<&str>, content: Option<&str>| match open(products, content).err() {
        Some(ReadError::Invalid(note)) => note.code,
        other => panic!("{other:?}"),
    };
    let german = "ID,Typ,Artikelnummer,Name,Regulärer Preis\n42,simple,MUG-1,Mug,149\n";
    assert_eq!(code(Some(german), None), "file_in_another_language");
    assert_eq!(code(Some("sku,price\nA,1\n"), None), "not_product_export");
    let half = &CONTENT[..CONTENT.len() / 2 + 1];
    assert_eq!(code(None, Some(half)), "file_cut_off");
    let (between_items, _) = CONTENT.rsplit_once("<item>").unwrap();
    assert_eq!(code(None, Some(between_items)), "file_cut_off");
    assert_eq!(
        code(None, Some("<rss><channel></channel></rss>")),
        "not_wordpress_export"
    );
    assert_eq!(code(None, Some("<rss></channel>")), "unreadable_file");
    let bomb = r#"<!DOCTYPE r [<!ENTITY a "aaaa"><!ENTITY x SYSTEM "file:///etc/passwd">]><rss><channel><link>&a;&x;</link></channel></rss>"#;
    assert_eq!(code(None, Some(bomb)), "not_wordpress_export");
    let deep = "<a>".repeat(100);
    assert_eq!(code(None, Some(&deep)), "unreadable_file");
}
