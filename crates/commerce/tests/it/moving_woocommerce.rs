//! Reading a WooCommerce shop (SHOP-310) over its REST API and from its exported files.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use chrono::{TimeDelta, Utc};
use commerce::moving::decimal::Decimal;
use commerce::moving::html::OldShop;
use commerce::moving::reader::{Batch, Cursor, Part, Platform, ReadError, Reader};
use commerce::moving::record::{
    At, Benefit, Category, CategoryRef, Coupon, Customer, Data, Menu, Note, Order, Page, PageKind,
    Place, Product, Record, Review, Target, Tracking, Variant, Vat, Visibility,
};
use commerce::moving::run::{self, NewMove, Parts, Worker};
use commerce::moving::source::{Defaults, Way};
use commerce::moving::tabular::{Columns, MoveFile, inspect};
use commerce::moving::woocommerce::{Connection, FILES, Files};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::crypto::SecretBox;
use platform::db::tenant_tx;
use platform::http::SafeClient;
use serde_json::{Value, json};
use uuid::Uuid;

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
    faults: HashMap<String, Fault>,
    by_query: bool,
    only_at: Option<String>,
    meanwhile: Vec<fn(&mut Vec<Value>)>,
    busy_from: Option<usize>,
    only_reader: bool,
    hosts: Vec<String>,
    asked: Vec<String>,
}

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

    fn connect_at(&self, key: (&str, &str), login: Option<(&str, &str)>, now: At) -> Connection {
        let mut access = BTreeMap::from([
            ("consumer_key".to_owned(), key.0.to_owned()),
            ("consumer_secret".to_owned(), key.1.to_owned()),
        ]);
        if let Some((user, password)) = login {
            access.insert("wordpress_user".into(), user.into());
            access.insert("wordpress_password".into(), password.into());
        }
        Connection {
            fetch: SafeClient::new(["localhost".to_owned()]).unwrap(),
            shop: OldShop::parse(&self.address).unwrap(),
            access,
            defaults: defaults(now),
            public_pages_only: Default::default(),
        }
    }

    fn connect_with(&self, key: (&str, &str), login: Option<(&str, &str)>) -> Connection {
        self.connect_at(key, login, now())
    }

    fn connect(&self) -> Connection {
        self.connect_with(KEY, None)
    }

    async fn refusal(&self) -> ReadError {
        read_all(&self.connect(), Part::Orders).await.unwrap_err()
    }
}

fn defaults(now: At) -> Defaults {
    Defaults {
        locale: "cs".into(),
        currency: "CZK".into(),
        now,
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
    let host = headers.get(header::HOST).unwrap().to_str().unwrap();
    state.hosts.push(host.to_owned());
    let url = reqwest::Url::parse(&format!("http://x{uri}")).unwrap();
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let route = match (state.by_query, query.get("rest_route")) {
        (true, Some(route)) => route.clone(),
        (false, None) if uri.path().starts_with("/wp-json/") => {
            uri.path()["/wp-json".len()..].into()
        }
        _ => return web_page(404),
    };
    let host = headers
        .get(header::HOST)
        .map_or("", |h| h.to_str().unwrap());
    let faulty = state
        .only_at
        .as_ref()
        .is_none_or(|at| host.starts_with(at.as_str()));
    if let Some((status, extra, body)) = state.faults.get(&route).filter(|_| faulty) {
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
    if query.get("context").is_none_or(|c| c != "edit") {
        for v in found
            .iter_mut()
            .filter(|v| v["content"]["protected"] == true)
        {
            v["content"]["rendered"] = json!("");
        }
    }
    if state.only_reader && signed_in && query.get("context").is_some_and(|c| c == "edit") {
        return refuse(400, "rest_invalid_param");
    }
    if state
        .busy_from
        .is_some_and(|from| number("offset").is_some_and(|o| o >= from))
    {
        let wait = [("retry-after", "600")];
        return (StatusCode::TOO_MANY_REQUESTS, wait, "").into_response();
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
    if route == "/wc/v3/products" && !state.meanwhile.is_empty() {
        let change = state.meanwhile.remove(0);
        change(
            state
                .routes
                .get_mut(&route)
                .unwrap()
                .as_array_mut()
                .unwrap(),
        );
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

fn notes(notes: &[Note]) -> Vec<(&str, &str)> {
    notes
        .iter()
        .map(|n| (n.code.as_str(), n.at.as_str()))
        .collect()
}

#[tokio::test]
async fn prices_that_are_only_on_variations_come_with_them() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
        [("variant_hidden", "Tričko Basic: 0006-L")]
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
    for (now, amount, regular) in [
        ("2027-01-01T22:59:59Z", "200.00", None),
        ("2027-01-01T23:00:00Z", "180.00", Some("200.00")),
        ("2027-01-20T22:59:59Z", "180.00", Some("200.00")),
        ("2027-01-20T23:00:00Z", "200.00", None),
    ] {
        let shop = old.connect_at(KEY, None, now.parse().unwrap());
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
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
    assert!(notes(&record.notes).contains(&("any_value", "Mikina")));
}

#[tokio::test]
async fn stock_of_the_parent_is_shared_and_not_given_to_each_variant() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
    assert!(caps.notes.is_empty(), "the writer says it");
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
        let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
async fn a_variation_of_the_standard_class_does_not_take_the_class_of_its_product() {
    let old = Old::start().await;
    old.change("/wc/v3/products", |all| {
        let shirt = all.iter_mut().find(|p| p["id"] == 101).unwrap();
        shirt["tax_class"] = json!("snizena-sazba");
    });
    let rates = async |class: Value| {
        old.change("/wc/v3/products/101/variations", |all| {
            all.iter_mut().for_each(|v| v["tax_class"] = class.clone());
        });
        let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
        product(&records, "101").variants[0].prices[0].vat
    };
    assert_eq!(rates(json!("")).await, Vat::Excluded(Some(dec("21"))));
    for inherits in [json!("parent"), Value::Null] {
        assert_eq!(rates(inherits).await, Vat::Excluded(Some(dec("12"))));
    }
}

#[tokio::test]
async fn products_that_are_not_public_stay_hidden_and_keep_no_old_address() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
    let (records, skipped) = read_all(&old.connect(), Part::Products).await.unwrap();
    assert_eq!(
        notes(&skipped),
        [
            ("product_kind_unknown", "Letní sada"),
            ("product_kind_unknown", "Kniha jinde"),
            ("product_kind_unknown", "Klub"),
            ("nothing_to_sell", "Prázdné tričko"),
        ]
    );
    assert_eq!(
        notes(&by_id(&records, "132").notes),
        [("downloadable", "Dobrovolný příspěvek")]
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
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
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
    old.state.lock().unwrap().meanwhile = vec![
        |all| {
            all.drain(0..3);
            let mut added = all[0].clone();
            added["id"] = json!(5000);
            all.push(added);
        },
        |_| {},
        |all| {
            all.drain(0..30);
        },
    ];
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
    let ids: Vec<u64> = records.iter().map(|r| r.id.parse().unwrap()).collect();
    let wanted: Vec<u64> = (1..=100).map(|n| n * 10).chain([5000]).collect();
    assert_eq!(ids, wanted);
}

#[tokio::test]
async fn categories_come_after_their_parents_with_their_old_address() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect(), Part::Categories).await.unwrap();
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
    let (records, _) = read_all(&old.connect(), Part::Categories).await.unwrap();
    assert_eq!(
        records.len(),
        3,
        "two categories that are each other's parent"
    );
    assert_eq!(
        notes(&records[0].notes),
        [("category_address_unknown", "Doplňky")]
    );
}

#[tokio::test]
async fn customers_bring_both_addresses_once() {
    let old = Old::start().await;
    let (records, _) = read_all(&old.connect(), Part::Customers).await.unwrap();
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
    let (records, _) = read_all(&old.connect(), Part::Customers).await.unwrap();
    let jana: &Customer = data!(by_id(&records, "501"), Customer);
    assert_eq!(jana.addresses.len(), 1);
}

#[tokio::test]
async fn an_order_states_what_was_paid_with_vat_and_what_came_back() {
    let old = Old::start().await;
    let (records, skipped) = read_all(&old.connect(), Part::Orders).await.unwrap();
    assert_eq!(notes(&skipped), [("order_open", "1050")]);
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
    let (records, skipped) = read_all(&old.connect(), Part::Coupons).await.unwrap();
    let ten: &Coupon = data!(by_id(&records, "780"), Coupon);
    assert_eq!(
        (ten.code.as_str(), ten.benefit),
        ("leto10", Benefit::Percent(dec("10.00")))
    );
    assert_eq!(ten.uses_left, Some(97));
    assert_eq!(ten.ends_at, Some("2027-08-31T22:00:00Z".parse().unwrap()));
    assert_eq!(records.len(), 1);
    assert_eq!(
        notes(&skipped),
        [
            ("coupon_condition", "doprava"),
            ("coupon_condition", "sto"),
            ("coupon_condition", "trika"),
            ("coupon_over", "loni"),
            ("coupon_over", "prvnich5"),
            ("coupon_condition", "jednou"),
        ]
    );
    old.change("/wc/v3/settings/tax", |s| s[0]["value"] = json!("yes"));
    let (records, _) = read_all(&old.connect(), Part::Coupons).await.unwrap();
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
    let (records, skipped) = read_all(&old.connect(), Part::Reviews).await.unwrap();
    let review: &Review = data!(records[0], Review);
    assert_eq!((review.product.as_str(), review.rating), ("101", 5));
    assert_eq!(notes(&skipped), [("review_incomplete", "")]);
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
    let shop = old.connect();
    assert!(!shop.parts().contains(&Part::Menus));
    assert!(
        !shop.sees_all(Part::Pages),
        "a draft that does not come is not gone"
    );
    assert!(shop.sees_all(Part::Products));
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
    assert_eq!(notes(&records[1].notes), [("shortcode", "Kontakt")]);
    assert_eq!(
        notes(&skipped),
        [
            ("home_page_there", "Domů"),
            ("page_of_the_shop", "Obchod"),
            ("page_of_the_shop", "Košík"),
            ("page_locked", "Ceník pro partnery"),
        ]
    );
}

#[tokio::test]
async fn a_login_adds_drafts_that_are_never_published() {
    let old = Old::start().await;
    let shop = old.connect_with(KEY, Some(LOGIN));
    assert!(shop.sees_all(Part::Pages));
    let (records, _) = read_all(&shop, Part::Pages).await.unwrap();
    for (id, code) in [
        ("731", Some("page_as_draft")),
        ("732", None),
        ("736", Some("page_as_draft")),
    ] {
        let page: &Page = data!(by_id(&records, id), Page);
        assert_eq!(page.published_at, None, "{id}");
        assert!(by_id(&records, id).old_urls.is_empty(), "{id}");
        let found = by_id(&records, id).notes.first().map(|n| n.code.as_str());
        assert_eq!(found, code, "{id}");
    }
}

#[tokio::test]
async fn a_login_that_may_not_edit_still_brings_what_everybody_reads() {
    let old = Old::start().await;
    old.state.lock().unwrap().only_reader = true;
    let shop = old.connect_with(KEY, Some(LOGIN));
    let (records, _) = read_all(&shop, Part::Pages).await.unwrap();
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["721", "733", "723"]);
    let told = |r: &&Record| r.notes.iter().any(|n| n.code == "pages_public_only");
    assert_eq!(records.iter().filter(told).count(), 1);
    assert!(!shop.sees_all(Part::Pages), "its drafts are not gone");
}

#[tokio::test]
async fn menus_point_to_what_moves() {
    let old = Old::start().await;
    let shop = old.connect_with(KEY, Some(LOGIN));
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
            &Target::Page("729".into()),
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
    assert_eq!(reason(&refused), "login_without_right");
}

#[tokio::test]
async fn a_site_without_permalinks_is_read_through_its_query_route() {
    let old = Old::start().await;
    old.state.lock().unwrap().by_query = true;
    let (records, _) = read_all(&old.connect(), Part::Products).await.unwrap();
    assert_eq!(product(&records, "101").variants.len(), 2);
    assert!(
        old.asked()
            .iter()
            .skip(1)
            .all(|uri| uri.starts_with("/?rest_route=/w"))
    );
}

fn reason(e: &ReadError) -> &str {
    match e {
        ReadError::Invalid(n) | ReadError::Stop(n) => &n.code,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn every_refusal_has_its_own_name() {
    let old = Old::start().await;
    let wrong = old.connect_with(("ck_read", "cs_other"), None);
    let e = read_all(&wrong, Part::Orders).await.unwrap_err();
    assert!(matches!(e, ReadError::Credentials), "{e:?}");
    let code = |code: &str| format!(r#"{{"code":"{code}"}}"#);
    let html = "<html>Ověřujeme, že nejste robot</html>";
    let cannot = code("woocommerce_rest_cannot_view");
    old.fail("/wc/v3/orders", 403, &[], &cannot);
    let e = old.refusal().await;
    assert!(matches!(e, ReadError::Invalid(_)), "other parts go on");
    assert_eq!(reason(&e), "user_without_right");
    for (status, body) in [
        (401, html.to_owned()),
        (401, code("rest_login_required")),
        (403, html.to_owned()),
        (200, html.to_owned()),
        (500, html.to_owned()),
    ] {
        old.fail("/wc/v3/orders", status, &[], &body);
        let e = old.refusal().await;
        assert!(matches!(e, ReadError::Blocked(_)), "{status} {body}: {e:?}");
    }
    old.fail("/wc/v3/settings/products", 403, &[], &cannot);
    let e = old.refusal().await;
    assert!(matches!(e, ReadError::Stop(_)), "nothing else can be read");
    assert_eq!(reason(&e), "key_of_wrong_user");
}

#[tokio::test]
async fn a_busy_shop_gets_the_time_it_asks_for() {
    let old = Old::start().await;
    let date = (Utc::now() + TimeDelta::minutes(5)).to_rfc2822();
    for (status, wait, seconds) in [
        (429, Some("30"), 30),
        (429, None, 60),
        (503, Some(date.as_str()), 300),
        (429, Some("99999999"), 3600),
    ] {
        let headers: Vec<(&'static str, &str)> =
            wait.map(|w| ("retry-after", w)).into_iter().collect();
        old.fail("/wc/v3/orders", status, &headers, "");
        let e = old.refusal().await;
        let ReadError::RetryAt(at) = e else {
            panic!("{e:?}")
        };
        let asked = (at - Utc::now()).num_seconds();
        assert!(
            (seconds - 5..=seconds).contains(&asked),
            "{wait:?}: {asked}"
        );
    }
}

#[tokio::test]
async fn pages_that_wordpress_keeps_for_itself_cost_only_the_pages() {
    let old = Old::start().await;
    for (login, status, body, why) in [
        (
            None,
            401,
            r#"{"code":"rest_cannot_access"}"#,
            "content_blocked",
        ),
        (None, 403, "<html>", "content_blocked"),
        (
            Some(LOGIN),
            401,
            r#"{"code":"incorrect_password"}"#,
            "login_refused",
        ),
        (
            Some(LOGIN),
            403,
            r#"{"code":"rest_forbidden_context"}"#,
            "login_without_right",
        ),
    ] {
        old.fail("/wp/v2/pages", status, &[], body);
        let shop = old.connect_with(KEY, login);
        let e = read_all(&shop, Part::Pages).await.unwrap_err();
        assert!(matches!(e, ReadError::Invalid(_)), "{e:?}");
        assert_eq!(reason(&e), why);
    }
}

#[tokio::test]
async fn another_spelling_of_the_address_is_followed_and_another_shop_is_not() {
    let old = Old::start().await;
    let elsewhere = "https://jinam.example/wp-json/wc/v3/settings/general?consumer=x";
    old.fail(
        "/wc/v3/settings/general",
        301,
        &[("location", elsewhere)],
        "",
    );
    let e = old.refusal().await;
    assert!(
        matches!(&e, ReadError::Stop(n) if n.at == "jinam.example"),
        "{e:?}"
    );
    assert_eq!(reason(&e), "moved_address");

    let www = format!("http://www.{}", &old.address["http://".len()..]);
    let to = format!("{www}/wp-json/wc/v3/settings/general");
    old.fail("/wc/v3/settings/general", 301, &[("location", &to)], "");
    old.state.lock().unwrap().only_at = Some("localhost".into());
    let mut shop = old.connect();
    shop.fetch = SafeClient::new(["localhost".to_owned(), "www.localhost".to_owned()]).unwrap();
    let (orders, _) = read_all(&shop, Part::Orders).await.unwrap();
    assert_eq!(orders.len(), 2);
}

#[tokio::test]
async fn the_key_goes_to_the_host_that_was_typed() {
    let old = Old::start().await;
    let typed = format!("www.{}", &old.address["http://".len()..]);
    let mut shop = old.connect();
    shop.fetch = SafeClient::new(["localhost".to_owned(), "www.localhost".to_owned()]).unwrap();
    shop.shop = OldShop::parse(&typed).unwrap();
    read_all(&shop, Part::Orders).await.unwrap();
    let hosts = std::mem::take(&mut old.state.lock().unwrap().hosts);
    assert!(hosts.iter().all(|host| *host == typed), "{hosts:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wait_asked_for_in_the_middle_of_a_turn_is_kept(owner: sqlx::PgPool) {
    let old = Old::start().await;
    old.change("/wc/v3/products", |all| {
        let one = all.iter().find(|p| p["id"] == 131).unwrap().clone();
        *all = (1..=50)
            .map(|id| json!({"id": id, "sku": format!("T{id}")}))
            .collect();
        for p in all.iter_mut() {
            let own = p.as_object().unwrap().clone();
            *p = one.clone();
            p.as_object_mut().unwrap().extend(own);
        }
    });
    old.state.lock().unwrap().busy_from = Some(15);
    let db = testkit::runtime_pool(&owner, 4).await;
    let shop = testkit::storefront::shop(&db, "novy").await;
    let worker = Worker {
        storage: testkit::memory_storage(),
        fetch: SafeClient::new(["localhost".to_owned()]).unwrap(),
        secrets: Some(SecretBox::new(&[7; 32])),
        shopify_url: commerce::moving::shopify::ADMIN_URL.into(),
    };
    let tx = async || tenant_tx(&db, shop.tenant).await.unwrap();
    let mut t = tx().await;
    let input = NewMove {
        platform: Platform::Woocommerce,
        way: Way::Connection,
        address: old.address.clone(),
        market_id: shop.cz,
    };
    let id = run::create(&mut t, "owner", &input).await.unwrap().id;
    let access = run::Access {
        values: old.connect().access,
    };
    let (secrets, fetch) = (worker.secrets.as_ref().unwrap(), &worker.fetch);
    run::set_access(&mut t, secrets, fetch, "owner", id, &access)
        .await
        .unwrap();
    let parts = Parts {
        parts: Some(vec![Part::Products]),
    };
    run::read(&mut t, "owner", id, &parts).await.unwrap();
    t.commit().await.unwrap();
    let turn = async || -> i32 {
        sqlx::query_scalar("SELECT turn FROM shop_moves WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx().await)
            .await
            .unwrap()
    };
    let step = async || {
        run::step(&db, &worker, shop.tenant, id, turn().await)
            .await
            .unwrap();
        run::get(&mut tx().await, id).await.unwrap()
    };
    let m = step().await;
    assert_eq!(m.report.get(Part::Products).unwrap().read, 20);
    let asked = (m.waiting_until.expect("the wait is shown") - Utc::now()).num_seconds();
    assert!((590..=600).contains(&asked), "{asked}");
    let next: bool = sqlx::query_scalar(
        "SELECT bool_and(run_at > now() + interval '9 minutes') FROM queue.jobs
         WHERE kind = 'moving.step' AND (payload->>'turn')::int = $1",
    )
    .bind(turn().await)
    .fetch_one(&owner)
    .await
    .unwrap();
    assert!(next, "the next turn waits too");
    old.state.lock().unwrap().busy_from = None;
    let m = step().await;
    assert_eq!((m.status, m.waiting_until), (run::MoveStatus::Ready, None));
    assert_eq!(m.report.get(Part::Products).unwrap().read, 50);
}

#[tokio::test]
async fn an_address_without_a_shop_says_so() {
    let old = Old::start().await;
    old.state.lock().unwrap().routes.clear();
    assert_eq!(reason(&old.refusal().await), "not_woocommerce");
    old.fail("/wc/v3/settings/general", 404, &[], "<p>Nic tu není</p>");
    assert_eq!(reason(&old.refusal().await), "not_woocommerce");
    let mut nobody = old.connect();
    nobody.shop = OldShop::parse("http://localhost:1").unwrap();
    let e = read_all(&nobody, Part::Orders).await.unwrap_err();
    assert_eq!(reason(&e), "shop_no_answer");
}

#[tokio::test]
async fn one_job_connects_once_and_reads_on() {
    let old = Old::start().await;
    old.change("/wc/v3/products", |all| {
        let one = all.iter().find(|p| p["id"] == 131).unwrap().clone();
        all.clear();
        for id in 1..=400 {
            let mut p = one.clone();
            p["id"] = json!(id);
            all.push(p);
        }
    });
    let shop = old.connect();
    let cursor = |after| Cursor {
        part: Part::Products,
        after,
    };
    let first = shop.read(&cursor(None)).await.unwrap();
    assert!((300..400).contains(&first.records.len()));
    let asked = old.asked();
    let settings = |uri: &&String| uri.contains("/settings/general");
    assert_eq!(asked.iter().filter(settings).count(), 1);
    let rest = shop.read(&cursor(first.next)).await.unwrap();
    assert_eq!(first.records.len() + rest.records.len(), 400);
}

async fn open(
    products: Option<&str>,
    content: Option<&str>,
    by_hand: &[(&str, &str)],
) -> Result<Files, Note> {
    let mut given = Files {
        storage: testkit::memory_storage(),
        tenant: Uuid::now_v7(),
        id: Uuid::now_v7(),
        files: BTreeMap::new(),
        prices_without_vat: false,
        defaults: defaults(now()),
    };
    let chosen: Columns = by_hand
        .iter()
        .map(|(field, header)| ((*field).to_owned(), (*header).to_owned()))
        .collect();
    for (name, body) in [("products", products), ("content", content)] {
        let Some(body) = body else { continue };
        let kind = FILES.iter().find(|k| k.name == name).unwrap();
        let file = MoveFile::expected(Some(name.into()), body.len() as u64);
        let seen = inspect(body.as_bytes(), &file, kind.columns, kind.xml, &chosen)?;
        given.files.insert(name.into(), seen);
        let key = format!("moves/{}/{}/files/{name}", given.tenant, given.id);
        let body = body.as_bytes().to_vec();
        let storage = &given.storage.private;
        storage.put(&Path::from(key), body.into()).await.unwrap();
    }
    Ok(given)
}

#[tokio::test]
async fn the_product_file_gives_what_the_key_would() {
    let export = open(Some(PRODUCTS), Some(CONTENT), &[]).await.unwrap();
    let parts = [Part::Categories, Part::Products, Part::Pages, Part::Menus];
    assert_eq!(export.parts(), parts);
    let (records, skipped) = read_all(&export, Part::Products).await.unwrap();
    assert_eq!(
        notes(&skipped),
        [
            ("product_kind_unknown", "Sada nádobí"),
            ("product_kind_unknown", "Kniha jinde"),
            ("nothing_to_sell", "Prázdné tričko"),
            ("row_incomplete", "Ztracená - L"),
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
            ("variant_hidden", "Tričko Basic: TRICKO-M-M"),
            ("any_value", "Tričko Basic"),
            ("vat_assumed", "Tričko Basic"),
            ("product_address_unknown", "Tričko Basic"),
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
        [
            ("downloadable", "Střih v PDF"),
            ("vat_assumed", "Střih v PDF"),
            ("product_address_unknown", "Střih v PDF"),
        ]
    );
}

#[tokio::test]
async fn the_czech_and_slovak_file_say_the_same_as_the_english_one() {
    let (_, rows) = PRODUCTS.split_once('\n').unwrap();
    let of = async |file: &str| {
        let files = open(Some(file), None, &[]).await.unwrap();
        assert!(files.files["products"].missing.is_empty());
        read_all(&files, Part::Products).await.unwrap()
    };
    let english = of(PRODUCTS).await;
    for header in [CZECH, SLOVAK] {
        let other = of(&format!("{}\n{rows}", header.trim_end())).await;
        assert_eq!(other, english);
    }
}

#[tokio::test]
async fn columns_in_another_language_are_matched_by_hand() {
    let german = "ID,Typ,Artikelnummer,Name,Regulärer Preis\n42,simple,MUG-1,Mug,149\n";
    let files = open(Some(german), None, &[]).await.unwrap();
    assert_eq!(files.files["products"].missing, ["regular price"]);
    let chosen = [
        ("regular price", "Regulärer Preis"),
        ("sku", "Artikelnummer"),
    ];
    let files = open(Some(german), None, &chosen).await.unwrap();
    let (records, _) = read_all(&files, Part::Products).await.unwrap();
    let mug = &product(&records, "42").variants[0];
    assert_eq!(mug.sku.as_deref(), Some("MUG-1"));
    assert_eq!(mug.prices[0].amount, dec("149"));
}

#[tokio::test]
async fn the_product_file_knows_sales_and_classes_of_vat() {
    let file = "ID,Type,SKU,Name,Published,Visibility in catalog,Tax status,Tax class,Backorders allowed?,Stock,Sale price,Regular price,Date sale price starts,Date sale price ends,Brands,Images,Image alt text
1,simple,A,Běží,1,visible,taxable,snizena,notify,3,80,100,2027-01-10,2027-01-10,Nitka,\"https://x.example/a.jpg, https://x.example/b.jpg\", | Zezadu
2,simple,B,Skončila,1,hidden,none,,0,3,80,100,2027-01-01 0:00:00,2027-01-09 23:59:59,,,
3,simple,C,Začne,-1,visible,taxable,,0,,80,100,2027-01-10 13:00:01,,,,
";
    let mut export = open(Some(file), None, &[]).await.unwrap();
    export.prices_without_vat = true;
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
    let noted = [
        ("vat_rate_unknown", "Běží"),
        ("product_address_unknown", "Běží"),
    ];
    assert_eq!(notes(&first.notes), noted);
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
    let export = open(None, Some(CONTENT), &[]).await.unwrap();
    let (records, skipped) = read_all(&export, Part::Pages).await.unwrap();
    assert_eq!(notes(&skipped), [("page_of_the_shop", "Košík")]);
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
    assert_eq!(notes(&records[0].notes), [("shortcode", "Péče & rady")]);

    let (categories, _) = read_all(&export, Part::Categories).await.unwrap();
    let found: Vec<(&str, Option<&str>)> = categories
        .iter()
        .map(|r| (r.id.as_str(), data!(r, Category).parent.as_deref()))
        .collect();
    assert_eq!(
        found,
        [("20", None), ("21", Some("20"))],
        "the menu knows them by these ids"
    );

    let (records, _) = read_all(&export, Part::Menus).await.unwrap();
    assert_eq!(records.len(), 1, "the other menu has nothing in it");
    let main: &Menu = data!(records[0], Menu);
    assert_eq!(main.place, Place::Main);
    assert_eq!(
        notes(&records[0].notes),
        [("menu_place_guessed", "navigace")]
    );
    assert_eq!(main.items[0].target, Target::Category("20".into()));
    let child = &main.items[0].children[0];
    assert_eq!(child.target, Target::Page("721".into()));
    assert_eq!(
        child.labels["cs"], "Péče & rady",
        "the menu leaves the name to the page"
    );
}

#[tokio::test]
async fn a_file_that_is_not_the_right_one_is_refused_by_name() {
    let refused = open(Some("<rss></rss>"), None, &[]).await.err().unwrap();
    assert_eq!(refused.code, "file_must_be_csv");
    let (between_items, _) = CONTENT.rsplit_once("<item>").unwrap();
    let deep = format!("<rss>{}", "<a>".repeat(100));
    let bomb = r#"<!DOCTYPE r [<!ENTITY a "aaaa"><!ENTITY x SYSTEM "file:///etc/passwd">]><rss><channel><link>&a;&x;</link></channel></rss>"#;
    for (content, code) in [
        (&CONTENT[..CONTENT.len() / 2 + 1], "file_is_cut"),
        (between_items, "file_is_cut"),
        ("<rss><channel></channel></rss>", "file_not_wordpress"),
        (bomb, "file_not_wordpress"),
        ("<rss></channel>", "file_unreadable"),
        (&deep, "file_unreadable"),
    ] {
        let files = open(Some(PRODUCTS), Some(content), &[]).await.unwrap();
        let e = read_all(&files, Part::Pages).await.unwrap_err();
        assert_eq!(reason(&e), code);
        let (products, _) = read_all(&files, Part::Products).await.unwrap();
        assert_eq!(products.len(), 8, "the other file is still good");
    }
}

fn endless(old: &Old, route: &str, total: &str, id: Value) {
    let row = json!([{ "id": id, "description": "x".repeat(10 * 1024 * 1024) }]);
    old.fail(route, 200, &[("x-wp-total", total)], &row.to_string());
}

fn asked_for(old: &Old, route: &str) -> usize {
    old.asked().iter().filter(|a| a.contains(route)).count()
}

#[tokio::test]
async fn a_list_of_huge_answers_ends_its_part() {
    let old = Old::start().await;
    endless(&old, "/wc/v3/products/categories", "1000", Value::Null);
    let read = read_all(&old.connect(), Part::Categories).await;
    let Err(ReadError::Invalid(why)) = read else {
        panic!("{read:?}");
    };
    assert_eq!(why.code, "answer_unclear");
    assert!(asked_for(&old, "/products/categories") <= 6);
}

#[tokio::test]
async fn two_lists_of_one_part_share_what_may_be_read() {
    let old = Old::start().await;
    endless(&old, "/wc/v3/products/categories", "300", Value::Null);
    endless(&old, "/wp/v2/product_cat", "1000", Value::Null);
    read_all(&old.connect(), Part::Categories).await.unwrap();
    assert!(asked_for(&old, "/product_cat") <= 3);
}

#[tokio::test]
async fn looking_back_for_a_lost_entity_ends_too() {
    let old = Old::start().await;
    endless(&old, "/wc/v3/orders", "1000", json!(999_999));
    let lost = Cursor {
        part: Part::Orders,
        after: Some("1000:5".into()),
    };
    let read = old.connect().read(&lost).await;
    assert!(
        matches!(&read, Err(ReadError::Invalid(why)) if why.code == "answer_unclear"),
        "{read:?}"
    );
    assert!(asked_for(&old, "/orders") <= 6);
}
