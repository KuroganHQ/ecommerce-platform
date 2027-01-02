use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::moving::decimal::Decimal;
use commerce::moving::reader::{Batch, Cursor, Part, ReadError, Reader};
use commerce::moving::record::{
    Benefit, CategoryRef, Data, Decision, Place, Product, Record, Target, Tracking, Vat, Visibility,
};
use commerce::moving::shopify::{API_VERSION, Access, CUSTOMER_DATA, Connection, Files, Settings};
use platform::http::SafeClient;
use serde_json::{Value, json};

const PRODUCTS: &[u8] = include_bytes!("../../../../fixtures/shopify/products.csv");
const OLD_PRODUCTS: &[u8] =
    include_bytes!("../../../../fixtures/shopify/products-legacy-rebuilt.csv");
const CUSTOMERS: &[u8] = include_bytes!("../../../../fixtures/shopify/customers.csv");
const ORDERS: &[u8] = include_bytes!("../../../../fixtures/shopify/orders.csv");
const REDIRECTS: &[u8] = include_bytes!("../../../../fixtures/shopify/redirects-rebuilt.csv");
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/shopify/answers"
);
const QUERIES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/moving/shopify/queries");

fn dec(s: &str) -> Decimal {
    Decimal::parse(s).unwrap()
}

fn at(part: Part, after: Option<&str>) -> Cursor {
    Cursor {
        part,
        after: after.map(Into::into),
    }
}

async fn all(reader: &impl Reader, part: Part) -> Result<Batch, ReadError> {
    let mut whole = Batch::default();
    let mut after = None;
    loop {
        let batch = reader.read(&Cursor { part, after }).await?;
        whole.records.extend(batch.records);
        whole.skipped.extend(batch.skipped);
        whole.total = whole.total.or(batch.total);
        after = batch.next;
        if after.is_none() {
            return Ok(whole);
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

fn codes(batch: &Batch) -> Vec<(&str, &str)> {
    let notes = batch.skipped.iter();
    notes.map(|n| (n.code.as_str(), n.at.as_str())).collect()
}

fn noted(record: &Record) -> Vec<&str> {
    record.notes.iter().map(|n| n.code.as_str()).collect()
}

// --- Files ----------------------------------------------------------------------------------

fn usd() -> Settings {
    Settings {
        locale: "en".into(),
        currency: "USD".into(),
        vat: Vat::Included,
    }
}

fn open(files: &[(&str, &[u8])]) -> Files {
    Files::open(files, &usd()).unwrap()
}

#[tokio::test]
async fn a_product_file_gives_whole_products() {
    for (file, both) in [(PRODUCTS, true), (OLD_PRODUCTS, false)] {
        let files = open(&[("products.csv", file)]);
        assert_eq!(files.parts(), [Part::Products]);
        let batch = all(&files, Part::Products).await.unwrap();
        assert_eq!((batch.records.len(), batch.total), (1, Some(1)));
        let record = &batch.records[0];
        assert_eq!(record.old_urls, ["/products/glazed-mug"]);
        let p = data!(record, Product);
        assert_eq!(p.texts[0].title.as_deref(), Some("Glazed Mug"));
        assert_eq!(p.brand.as_deref(), Some("Juniper Kiln"));
        assert_eq!(p.visibility, Visibility::Public);
        assert_eq!(p.categories, [CategoryRef::Path(vec!["Drinkware".into()])]);
        assert_eq!(p.options, ["Color"]);
        let blue = &p.variants[0];
        assert_eq!(blue.sku.as_deref(), Some("0006-B"));
        assert_eq!(blue.values, ["Blue"]);
        assert_eq!(blue.grams, Some(dec("320")));
        assert_eq!(blue.prices[0].amount, dec("24.00"));
        assert_eq!(blue.prices[0].regular, Some(dec("28.00")));
        assert_eq!(blue.picture, Some(0));
        let stock = blue.stock.as_ref().unwrap().tracking;
        if both {
            assert_eq!(stock, Tracking::Unknown, "the file left the quantity out");
            assert_eq!(p.texts[0].seo_title.as_deref(), Some("Blue stoneware mug"));
            let white = &p.variants[1];
            assert_eq!(white.sku.as_deref(), Some("0006-W"));
            assert_eq!(white.prices[0].regular, None);
            assert_eq!(white.picture, Some(1));
            let alts: Vec<_> = p.pictures.iter().map(|p| p.alt.as_deref()).collect();
            assert_eq!(alts, [Some("Blue glazed mug"), Some("White glazed mug")]);
        } else {
            assert_eq!(stock, Tracking::Tracked(dec("6")));
        }
    }
}

const SHORT: &str = "Handle,Title,Option1 Name,Option1 Value,Variant SKU,Variant Inventory Tracker,\
Variant Inventory Qty,Variant Inventory Policy,Variant Price,Variant Compare At Price,\
Variant Taxable,Variant Barcode,Gift Card,Status,Published";

async fn products(rows: &str, settings: &Settings) -> Batch {
    let file = format!("{SHORT}\n{rows}\n");
    let files = Files::open(&[("p.csv", file.as_bytes())], settings).unwrap();
    all(&files, Part::Products).await.unwrap()
}

#[tokio::test]
async fn prices_stock_and_visibility_of_a_file_say_no_more_than_the_file() {
    let net = Settings {
        vat: Vat::Excluded(None),
        ..usd()
    };
    let batch = products(
        "a,A,Title,Default Title,,,,deny,\"24,00\",24.00,true,123,false,active,true\n\
         b,B,Title,Default Title,B-1,shopify,-3,continue,10.00,9.00,false,,false,draft,true\n\
         c,C,Title,Default Title,C-1,shopify,1,deny,ask,,true,,false,active,false\n\
         d,Card,Title,Default Title,D-1,,,deny,50.00,,false,,true,active,true",
        &net,
    )
    .await;
    assert_eq!(codes(&batch), [("gift_card", "Card")]);
    let [a, b, c] = &batch.records[..] else {
        panic!("{batch:?}")
    };
    let of = |r: &Record| data!(r, Product).clone();
    let price = |p: &Product| p.variants[0].prices[0].clone();
    assert!(of(a).options.is_empty() && of(a).variants[0].values.is_empty());
    assert_eq!(of(a).variants[0].sku, None);
    assert_eq!(price(&of(a)).amount, dec("24.00"), "a decimal comma");
    assert_eq!(price(&of(a)).regular, None, "the same price is no sale");
    assert_eq!(price(&of(a)).vat, Vat::Excluded(None));
    assert_eq!(noted(a), ["invalid_ean"]);
    let stock = |p: &Product| p.variants[0].stock.clone().unwrap();
    assert_eq!(stock(&of(a)).tracking, Tracking::Untracked);
    assert_eq!(stock(&of(b)).tracking, Tracking::Tracked(dec("0")));
    assert!(stock(&of(b)).sell_when_out && !stock(&of(a)).sell_when_out);
    assert_eq!(price(&of(b)).vat, Vat::Excluded(Some(dec("0"))));
    assert_eq!(price(&of(b)).regular, None, "a lower price is no sale");
    assert_eq!(of(a).visibility, Visibility::Public);
    assert_eq!(of(b).visibility, Visibility::Hidden);
    assert_eq!(of(c).visibility, Visibility::Hidden);
    assert!(of(c).variants[0].prices.is_empty());
    assert_eq!(noted(c), ["invalid_price"]);
}

#[tokio::test]
async fn people_and_orders_come_from_their_files() {
    let files = open(&[
        ("orders.csv", ORDERS),
        ("customers.csv", CUSTOMERS),
        ("redirects.csv", REDIRECTS),
    ]);
    let parts = [
        Part::Customers,
        Part::Marketing,
        Part::Orders,
        Part::Redirects,
    ];
    assert_eq!(files.parts(), parts);

    let customers = all(&files, Part::Customers).await.unwrap();
    let mira = data!(customers.records[0], Customer);
    assert_eq!(mira.name.as_deref(), Some("Mira Alder"));
    let home = &mira.addresses[0];
    assert_eq!(home.name.as_deref(), Some("Mira Alder"));
    assert_eq!(home.street.as_deref(), Some("12 Example Lane"));
    assert_eq!(
        (home.postal_code.as_deref(), home.country.as_deref()),
        (Some("97201"), Some("US"))
    );
    let marketing = all(&files, Part::Marketing).await.unwrap();
    let agreed = &data!(marketing.records[0], Marketing).decision;
    assert_eq!(*agreed, Decision::Unproven, "the file has no date");

    let orders = all(&files, Part::Orders).await.unwrap();
    assert_eq!(orders.records.len(), 1, "both rows are one order");
    let order = data!(orders.records[0], Order);
    assert_eq!(orders.records[0].id, "1042");
    assert_eq!(order.number, "#1042");
    assert_eq!(order.placed_at.to_rfc3339(), "2026-12-10T14:13:52+00:00");
    assert_eq!(
        order.status.as_deref(),
        Some("partially_refunded, fulfilled")
    );
    assert_eq!(
        (order.total, order.discount),
        (dec("49.00"), Some(dec("4.00")))
    );
    assert_eq!(order.shipping.as_ref().unwrap().amount, Some(dec("5.00")));
    assert_eq!(order.refunds[0].amount, dec("22.00"));
    let names: Vec<_> = order.lines.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Glazed Mug - Blue", "Glazed Mug - White"]);
    assert_eq!(order.lines[0].unit_price, Some(dec("24.00")));
    assert_eq!(
        order.lines[0].total, None,
        "how the 4.00 falls is not in the file"
    );

    let redirects = all(&files, Part::Redirects).await.unwrap();
    let first = data!(redirects.records[0], Redirect);
    assert_eq!(
        (first.from.as_str(), first.to.as_str()),
        ("/products/blue-mug", "/products/glazed-mug")
    );
}

#[tokio::test]
async fn files_are_known_by_their_header_and_joined() {
    let unknown = Files::open(&[("notes.csv", b"a,b\n1,2\n")], &usd()).unwrap_err();
    assert!(
        matches!(&unknown, ReadError::Invalid(n) if n.code == "unknown_file" && n.at == "notes.csv")
    );
    let broken = Files::open(&[("x.csv", b"\xff\xfe")], &usd()).unwrap_err();
    assert!(matches!(&broken, ReadError::Invalid(n) if n.code == "broken_file"));

    let mut many = String::from("Redirect from,Redirect to\n");
    for n in 0..1201 {
        many.push_str(&format!("/old-{n},/products/p-{n}\n"));
    }
    let files = open(&[
        ("1.csv", many.as_bytes()),
        (
            "2.csv",
            b"Redirect from,Redirect to\n/old-7,/x\n/new,/y\n/half,\n",
        ),
    ]);
    let first = files.read(&at(Part::Redirects, None)).await.unwrap();
    assert_eq!((first.records.len(), first.total), (500, Some(1202)));
    let whole = all(&files, Part::Redirects).await.unwrap();
    assert_eq!(whole.records.len(), 1202);
    assert_eq!(
        codes(&whole),
        [
            ("unfinished_redirect", "2.csv:4"),
            ("twice_in_the_files", "/old-7")
        ]
    );
}

// --- Connection -----------------------------------------------------------------------------

type Canned = (u16, Vec<(&'static str, String)>, Value);

#[derive(Default)]
struct Said {
    /// Answers given before the recorded ones, by operation.
    first: HashMap<String, VecDeque<Canned>>,
    asked: Vec<(String, Value)>,
    tokens: usize,
    accepted: Option<String>,
}

type Shopify = Arc<Mutex<Said>>;

fn respond((status, headers, body): Canned) -> Response {
    let mut map = HeaderMap::new();
    map.insert("x-shopify-api-version", API_VERSION.parse().unwrap());
    for (name, value) in headers {
        map.insert(name, value.parse().unwrap());
    }
    (StatusCode::from_u16(status).unwrap(), map, body.to_string()).into_response()
}

fn recorded(operation: &str, variables: &Value) -> Value {
    let file = std::fs::read_to_string(format!("{FIXTURES}/{operation}.json")).unwrap();
    let answers: Vec<Value> = serde_json::from_str(&file).unwrap();
    let asked = answers.iter().find(|a| a["variables"] == *variables);
    asked.unwrap_or_else(|| panic!("{operation} has no answer for {variables}"))["data"].clone()
}

async fn answer(
    State(said): State<Shopify>,
    uri: OriginalUri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let mut said = said.lock().unwrap();
    if uri.path() == "/admin/oauth/access_token" {
        said.tokens += 1;
        if let Some(canned) = said.first.get_mut("token").and_then(VecDeque::pop_front) {
            return respond(canned);
        }
        assert_eq!(
            body,
            "grant_type=client_credentials&client_id=id&client_secret=s%26cret"
        );
        let token = format!("shpat_{}", said.tokens);
        said.accepted = Some(token.clone());
        return respond((
            200,
            vec![],
            json!({ "access_token": token, "scope": "", "expires_in": 86399 }),
        ));
    }
    assert_eq!(uri.path(), format!("/admin/api/{API_VERSION}/graphql.json"));
    let body: Value = serde_json::from_str(&body).unwrap();
    let query = body["query"].as_str().unwrap();
    let operation = query["query ".len()..].split([' ', '(']).next().unwrap();
    let file = std::fs::read_to_string(format!("{QUERIES}/{operation}.graphql")).unwrap();
    assert_eq!(query, file);
    said.asked
        .push((operation.into(), body["variables"].clone()));
    let first = said.first.get_mut(operation);
    if let Some(canned) = first.and_then(VecDeque::pop_front) {
        return respond(canned);
    }
    let token = headers.get("x-shopify-access-token").unwrap();
    if said.accepted.as_deref() != Some(token.to_str().unwrap()) {
        return respond((401, vec![], json!({ "errors": "[API] Invalid API key" })));
    }
    let data = recorded(operation, &body["variables"]);
    respond((200, vec![], json!({ "data": data })))
}

struct Server {
    said: Shopify,
    base: String,
}

impl Server {
    async fn start() -> Self {
        let said = Shopify::default();
        said.lock().unwrap().accepted = Some("shpat_old".into());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let app = Router::new().fallback(answer).with_state(said.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { said, base }
    }

    fn first(&self, operation: &str, canned: Canned) {
        let mut said = self.said.lock().unwrap();
        let queue = said.first.entry(operation.into()).or_default();
        queue.push_back(canned);
    }

    fn refuse(&self, operation: &str, message: &str, code: Option<&str>) {
        let error = json!({ "message": message, "extensions": { "code": code } });
        let body = json!({ "data": null, "errors": [error] });
        self.first(operation, (200, vec![], body));
    }

    fn connect(&self, access: Access, places: &[&str]) -> Connection {
        let http = SafeClient::new(["localhost".to_owned()]).unwrap();
        let places = places.iter().map(|p| (*p).to_owned()).collect();
        Connection::new(http, self.base.clone(), access, places)
    }

    fn open(&self) -> Connection {
        self.connect(Access::Token("shpat_old".into()), &[])
    }

    fn asked(&self, operation: &str) -> usize {
        let said = self.said.lock().unwrap();
        said.asked.iter().filter(|(o, _)| o == operation).count()
    }
}

fn app() -> Access {
    Access::App {
        client_id: "id".into(),
        client_secret: "s&cret".into(),
    }
}

#[tokio::test]
async fn collections_become_flat_categories() {
    let server = Server::start().await;
    let batch = all(&server.open(), Part::Categories).await.unwrap();
    assert_eq!((batch.records.len(), batch.total), (3, Some(3)));
    let clothes = data!(batch.records[0], Category);
    assert_eq!(batch.records[0].id, "601");
    assert_eq!(
        batch.records[0].old_urls,
        ["/collections/obleceni", "/en/collections/clothing"]
    );
    let titles: Vec<_> = clothes
        .texts
        .iter()
        .map(|t| (t.locale.as_str(), t.title.as_deref().unwrap()))
        .collect();
    assert_eq!(titles, [("cs", "Oblečení"), ("en", "Clothing")]);
    assert!(clothes.parent.is_none() && clothes.image.is_some());
    assert_eq!(noted(&batch.records[1]), ["category_rules_lost"]);
    let hidden = data!(batch.records[2], Category);
    assert_eq!(hidden.visibility, Visibility::Hidden);
}

#[tokio::test]
async fn products_arrive_whole() {
    let server = Server::start().await;
    let batch = all(&server.open(), Part::Products).await.unwrap();
    assert_eq!(codes(&batch), [("gift_card", "Dárková karta")]);
    assert_eq!(batch.total, Some(7));
    let tee = &batch.records[0];
    assert_eq!(
        tee.old_urls,
        ["/products/tricko-basic", "/en/products/basic-tee"]
    );
    assert_eq!(noted(tee), ["video_or_model"]);
    let p = data!(tee, Product);
    assert_eq!(p.options, ["Barva", "Velikost"]);
    assert_eq!(
        p.categories,
        [CategoryRef::Id("601".into()), CategoryRef::Id("602".into())]
    );
    assert_eq!(p.pictures.len(), 2);
    assert_eq!(p.texts[1].html.as_deref(), Some("<p>Soft cotton.</p>"));
    assert_eq!(p.variants.len(), 6, "the sixth is on the next page");
    let skus: Vec<_> = p.variants.iter().map(|v| v.sku.as_deref()).collect();
    assert_eq!(skus[5], Some("TEE-SAND-L"));
    let stock = |n: usize| p.variants[n].stock.clone().unwrap().tracking;
    assert_eq!(stock(0), Tracking::Tracked(dec("8")));
    assert_eq!(stock(3), Tracking::Tracked(dec("0")), "never below zero");
    let sale = &p.variants[3].prices[0];
    assert_eq!(
        (sale.amount, sale.regular),
        (dec("390.00"), Some(dec("490.00")))
    );
    assert_eq!(p.variants[4].prices[0].regular, None);
    assert_eq!(sale.currency, "CZK");
    assert_eq!(sale.vat, Vat::Included);
    assert_eq!(p.variants[3].picture, Some(1));
    assert_eq!(p.variants[0].ean.as_deref(), Some("4006381333931"));
    assert_eq!(
        p.variants[0].grams.unwrap().whole(),
        Some(180),
        "kilograms are converted"
    );

    let cap = data!(batch.records[1], Product);
    assert!(cap.variants[0].stock.as_ref().unwrap().sell_when_out);
    let bag = data!(batch.records[2], Product);
    assert!(bag.options.is_empty() && bag.variants[0].values.is_empty());
    assert_eq!(
        bag.variants[0].stock.as_ref().unwrap().tracking,
        Tracking::Untracked
    );
    let visible: Vec<_> = batch
        .records
        .iter()
        .map(|r| data!(r, Product).visibility == Visibility::Public)
        .collect();
    assert_eq!(visible, [true, true, true, false, false, false]);
}

#[tokio::test]
async fn stock_counts_only_the_chosen_places() {
    let server = Server::start().await;
    let token = || Access::Token("shpat_old".into());
    let first = |batch: &Batch| {
        let tee = data!(batch.records[0], Product);
        tee.variants[0].stock.clone().unwrap().tracking
    };
    let one = server.connect(token(), &["401"]);
    let batch = all(&one, Part::Products).await.unwrap();
    assert_eq!(first(&batch), Tracking::Tracked(dec("6")));
    let bag = data!(batch.records[2], Product);
    let bag = bag.variants[0].stock.as_ref().unwrap();
    assert_eq!(bag.tracking, Tracking::Untracked);
    let both = server.connect(token(), &["401", "402"]);
    let batch = all(&both, Part::Products).await.unwrap();
    assert_eq!(first(&batch), Tracking::Tracked(dec("8")));
}

#[tokio::test]
async fn prices_without_vat_say_so() {
    let server = Server::start().await;
    let mut setup = recorded("Setup", &json!({}));
    setup["shop"]["taxesIncluded"] = false.into();
    server.first("Setup", (200, vec![], json!({ "data": setup })));
    let batch = all(&server.open(), Part::Products).await.unwrap();
    let vat = |n: usize| data!(batch.records[n], Product).variants[0].prices[0].vat;
    assert_eq!(vat(0), Vat::Excluded(None));
    assert_eq!(vat(2), Vat::Excluded(Some(dec("0"))), "not taxed there");
}

#[tokio::test]
async fn customers_keep_addresses_and_only_dated_consent_is_a_grant() {
    let server = Server::start().await;
    let shop = server.open();
    let batch = all(&shop, Part::Customers).await.unwrap();
    assert_eq!(codes(&batch), [("no_email", "Karel Bezmailu")]);
    let jana = data!(batch.records[0], Customer);
    assert_eq!(jana.name.as_deref(), Some("Jana Nováková"));
    assert_eq!(jana.phone.as_deref(), Some("+420601000001"));
    let cities: Vec<_> = jana.addresses.iter().map(|a| a.city.as_deref()).collect();
    assert_eq!(cities, [Some("Praha"), Some("Brno")], "the default first");
    assert_eq!(
        jana.addresses[0].street.as_deref(),
        Some("Dlouhá 12, 3. patro")
    );

    let batch = all(&shop, Part::Marketing).await.unwrap();
    let decisions: Vec<_> = batch
        .records
        .iter()
        .map(|r| {
            let m = data!(r, Marketing);
            let decision = match &m.decision {
                Decision::Granted { at, source } => format!("yes {} {source}", at.date_naive()),
                Decision::Refused { at } => format!("no {}", at.unwrap().date_naive()),
                Decision::Unproven => "unproven".into(),
            };
            (m.email.split('@').next().unwrap(), decision)
        })
        .collect();
    let expected = [
        ("jana", "yes 2026-03-01 Shopify, confirmed by e-mail"),
        ("petr", "no 2026-08-11"),
        ("tom", "unproven"),
        ("ida", "unproven"),
    ];
    assert_eq!(
        decisions,
        expected.map(|(who, what)| (who, what.to_owned())),
        "eva never decided"
    );
}

#[tokio::test]
async fn orders_keep_what_was_paid_and_returned() {
    let server = Server::start().await;
    let batch = all(&server.open(), Part::Orders).await.unwrap();
    assert_eq!(codes(&batch), [("test_order", "#1006")]);
    let numbers: Vec<_> = batch
        .records
        .iter()
        .map(|r| data!(r, Order).number.as_str())
        .collect();
    assert_eq!(numbers, ["#1001", "#1002", "#1003", "#1004", "#1005"]);
    let order = data!(batch.records[2], Order);
    assert_eq!(order.total, dec("1039.00"));
    assert_eq!(order.discount, Some(dec("30.00")));
    assert_eq!(order.shipping.as_ref().unwrap().amount, Some(dec("89.00")));
    let totals: Vec<_> = order.lines.iter().map(|l| l.total).collect();
    assert_eq!(totals, [Some(dec("755.00")), Some(dec("195.00"))]);
    assert_eq!(order.lines[0].product.as_deref(), Some("101"));
    assert_eq!(order.refunds.len(), 1, "nothing was paid back in the other");
    assert_eq!(order.refunds[0].amount, dec("377.50"));
    assert_eq!(
        order.delivery.as_ref().unwrap().company.as_deref(),
        Some("Keramika s.r.o.")
    );
    let open = data!(batch.records[3], Order);
    assert_eq!(open.lines.len(), 10, "two are on the next page");
    assert_eq!(noted(&batch.records[3]), ["open_order"]);
    let cancelled = data!(batch.records[4], Order);
    assert_eq!(
        cancelled.status.as_deref(),
        Some("cancelled, voided, unfulfilled")
    );
    assert!(noted(&batch.records[4]).is_empty());
}

#[tokio::test]
async fn orders_hidden_after_60_days_are_named() {
    let server = Server::start().await;
    let mut access = recorded("Access", &json!({}));
    let scopes = access["currentAppInstallation"]["accessScopes"].as_array_mut();
    scopes.unwrap().retain(|s| s["handle"] != "read_all_orders");
    server.first("Access", (200, vec![], json!({ "data": access })));
    let mut orders = recorded("Orders", &json!({ "range": null, "first": true }));
    let nodes = orders["page"]["nodes"].as_array_mut().unwrap();
    nodes.drain(..2);
    server.first("Orders", (200, vec![], json!({ "data": orders })));
    let batch = all(&server.open(), Part::Orders).await.unwrap();
    assert_eq!(
        codes(&batch)[0],
        ("orders_older_than_60_days", "#1001 – #1002")
    );
}

#[tokio::test]
async fn pages_posts_menus_and_redirects_are_read() {
    let server = Server::start().await;
    let shop = server.open();
    let batch = all(&shop, Part::Pages).await.unwrap();
    let ids: Vec<_> = batch.records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["page/710", "page/711", "page/712", "article/710"]);
    let care = data!(batch.records[0], Page);
    assert_eq!(care.texts[0].seo_title.as_deref(), Some("Jak prát bavlnu"));
    assert_eq!(care.texts[1].title.as_deref(), Some("Laundry care"));
    assert_eq!(data!(batch.records[1], Page).published_at, None);
    assert!(data!(batch.records[2], Page).published_at.unwrap() > chrono::Utc::now());
    let post = &batch.records[3];
    assert_eq!(post.old_urls[0], "/blogs/novinky/zimni-glazury");
    let post = data!(post, Page);
    assert_eq!(post.texts[0].brief.as_deref(), Some("<p>Co je nového.</p>"));

    let batch = all(&shop, Part::Menus).await.unwrap();
    assert_eq!(codes(&batch), [("menu_without_place", "Vánoční menu")]);
    let main = data!(batch.records[0], Menu);
    assert_eq!(main.place, Place::Main);
    let targets: Vec<_> = main.items.iter().map(|i| i.target.clone()).collect();
    assert_eq!(
        targets,
        [
            Target::Home,
            Target::Category("601".into()),
            Target::Url("/blogs/novinky".into()),
            Target::Page("article/710".into()),
        ]
    );
    let below = &main.items[1].children[0];
    assert_eq!(below.target, Target::Product("101".into()));
    assert_eq!(below.labels["cs"], "Tričko Basic");

    let batch = all(&shop, Part::Redirects).await.unwrap();
    assert_eq!(batch.records.len(), 3);
}

#[tokio::test]
async fn only_codes_we_can_state_whole_become_coupons() {
    let server = Server::start().await;
    let batch = all(&server.open(), Part::Coupons).await.unwrap();
    let kept: Vec<_> = batch
        .records
        .iter()
        .map(|r| data!(r, Coupon))
        .map(|c| (c.code.as_str(), c.benefit, c.minimum, c.uses_left))
        .collect();
    let hundred = Benefit::Fixed(dec("100.0"));
    let minimum = Some(dec("1000.0"));
    assert_eq!(
        kept,
        [
            ("VITEJ15", Benefit::Percent(dec("15.00")), None, Some(88)),
            ("STOVKA", hundred, minimum, None),
            ("STOVKA-JANA", hundred, minimum, None),
            ("DOPRAVA", Benefit::FreeShipping, None, None),
        ]
    );
    assert_eq!(
        codes(&batch),
        [
            ("coupon_once_per_customer", "JEDNOU"),
            ("coupon_for_some_products", "JENTRICKA"),
            ("coupon_per_item", "KAZDYKUS"),
            ("coupon_for_some_customers", "VIP"),
            ("coupon_minimum_quantity", "TRIKUSY"),
            ("coupon_combines", "SPOLU"),
            ("coupon_expired", "LONI"),
            ("coupon_used_up", "VYCERPANO"),
            ("automatic_discount", "Víkendová sleva"),
            ("coupon_buy_x_get_y", "2PLUS1"),
        ]
    );
}

#[tokio::test]
async fn an_app_asks_for_its_token_again_when_it_ends() {
    let server = Server::start().await;
    let shop = server.connect(app(), &[]);
    shop.read(&at(Part::Menus, None)).await.unwrap();
    shop.read(&at(Part::Redirects, None)).await.unwrap();
    assert_eq!(server.said.lock().unwrap().tokens, 1);
    server.said.lock().unwrap().accepted = None;
    shop.read(&at(Part::Redirects, None)).await.unwrap();
    assert_eq!(server.said.lock().unwrap().tokens, 2);

    server.said.lock().unwrap().accepted = None;
    let old = server.open().read(&at(Part::Redirects, None)).await;
    assert!(matches!(old, Err(ReadError::Credentials)), "{old:?}");
}

#[tokio::test]
async fn a_refused_token_says_why() {
    for (error, credentials) in [
        ("application_cannot_be_found", true),
        ("invalid_client", true),
        ("app_not_installed", false),
        ("shop_not_permitted", false),
    ] {
        let server = Server::start().await;
        server.first("token", (400, vec![], json!({ "error": error })));
        let shop = server.connect(app(), &[]);
        let got = shop.read(&at(Part::Menus, None)).await.unwrap_err();
        match got {
            ReadError::Credentials => assert!(credentials, "{error}"),
            ReadError::Blocked(why) => assert_eq!((why.as_str(), credentials), (error, false)),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_missing_right_and_held_back_people_are_errors() {
    let denied = "Access denied for orders field. Required access: `read_orders` access scope.";
    let refused = "This app is not approved to access the Customer object.";
    let field = "This app is not approved to use the email field.";
    for (operation, part, message, code, scope) in [
        (
            "Orders",
            Part::Orders,
            denied,
            Some("ACCESS_DENIED"),
            "read_orders",
        ),
        (
            "Customers",
            Part::Customers,
            refused,
            Some("ACCESS_DENIED"),
            CUSTOMER_DATA,
        ),
        ("Customers", Part::Customers, field, None, CUSTOMER_DATA),
    ] {
        let server = Server::start().await;
        server.refuse(operation, message, code);
        let got = server.open().read(&at(part, None)).await.unwrap_err();
        assert!(matches!(&got, ReadError::Scope(s) if s == scope), "{got:?}");
    }
    for (operation, part) in [
        ("Customers", Part::Customers),
        ("Marketing", Part::Marketing),
        ("Orders", Part::Orders),
    ] {
        let server = Server::start().await;
        let start = json!({ "range": null, "first": true });
        let mut data = recorded(operation, &start);
        for node in data["page"]["nodes"].as_array_mut().unwrap() {
            for blank in [
                "firstName",
                "lastName",
                "defaultEmailAddress",
                "defaultPhoneNumber",
                "email",
                "phone",
                "billingAddress",
                "shippingAddress",
            ] {
                if node.get(blank).is_some() {
                    node[blank] = Value::Null;
                }
            }
        }
        server.first(operation, (200, vec![], json!({ "data": data })));
        let got = server.open().read(&at(part, None)).await.unwrap_err();
        assert!(
            matches!(&got, ReadError::Scope(s) if s == CUSTOMER_DATA),
            "{operation} {got:?}"
        );
    }
}

fn throttled(available: f64) -> Canned {
    let status = json!({
        "maximumAvailable": 2000.0, "currentlyAvailable": available, "restoreRate": 100.0
    });
    let cost = json!({
        "requestedQueryCost": 253, "actualQueryCost": null, "throttleStatus": status
    });
    let error = json!({ "message": "Throttled", "extensions": { "code": "THROTTLED" } });
    let body = json!({ "errors": [error], "extensions": { "cost": cost } });
    (200, vec![], body)
}

#[tokio::test]
async fn an_empty_bucket_is_waited_for_and_a_dry_one_handed_back() {
    let server = Server::start().await;
    server.first("Redirects", throttled(200.0));
    let started = std::time::Instant::now();
    let shop = server.open();
    shop.read(&at(Part::Redirects, None)).await.unwrap();
    let waited = started.elapsed().as_secs_f64();
    assert!((0.5..10.0).contains(&waited), "{waited}");
    assert_eq!(server.asked("Redirects"), 2);

    server.first("Redirects", throttled(-9_000.0));
    let got = shop.read(&at(Part::Redirects, None)).await.unwrap_err();
    let ReadError::RetryAt(at) = got else {
        panic!("{got:?}")
    };
    let wait = (at - chrono::Utc::now()).num_seconds();
    assert!((60..=100).contains(&wait), "{wait}");
}

#[tokio::test]
async fn other_answers_never_look_like_an_empty_shop() {
    let wait = vec![("retry-after", "120".to_owned())];
    let moved = vec![("location", "https://evil.example/".to_owned())];
    let old = vec![("x-shopify-api-version", "2026-01".to_owned())];
    for (canned, expected) in [
        ((402, vec![], json!({})), "blocked shop_frozen"),
        ((404, vec![], json!({})), "blocked no_such_shop"),
        ((301, moved, json!({})), "blocked status_301"),
        ((200, vec![], json!("<html>")), "blocked not_shopify"),
        ((429, wait, json!({})), "retry"),
        ((503, vec![], json!({})), "retry"),
        ((200, old, json!({ "data": {} })), "invalid api_version"),
        (
            (200, vec![], json!({ "data": {} })),
            "invalid unexpected_answer",
        ),
    ] {
        let server = Server::start().await;
        server.first("Redirects", canned);
        let got = server.open().read(&at(Part::Redirects, None)).await;
        let got = match got.unwrap_err() {
            ReadError::Blocked(why) => format!("blocked {why}"),
            ReadError::RetryAt(_) => "retry".into(),
            ReadError::Invalid(n) => format!("invalid {}", n.code),
            other => format!("{other:?}"),
        };
        assert_eq!(got, expected);
    }
}

#[tokio::test]
async fn a_check_names_what_the_key_lacks() {
    let server = Server::start().await;
    let found = server.open().check().await.unwrap();
    assert_eq!(
        (found.name.as_str(), found.host.as_str()),
        ("Juniper Kiln", "juniper.example")
    );
    assert!(found.missing_scopes.is_empty() && found.customer_data);
    let places: Vec<_> = found
        .places
        .iter()
        .map(|(id, n)| (id.as_str(), n.as_str()))
        .collect();
    assert_eq!(places, [("401", "Sklad"), ("402", "Prodejna")]);

    let mut access = recorded("Access", &json!({}));
    access["currentAppInstallation"]["accessScopes"] =
        json!([{ "handle": "write_products" }, { "handle": "read_customers" }]);
    server.first("Access", (200, vec![], json!({ "data": access })));
    server.refuse(
        "Marketing",
        "This app is not approved to access the Customer object.",
        None,
    );
    let found = server.open().check().await.unwrap();
    assert!(!found.missing_scopes.contains(&"read_products"));
    assert!(found.missing_scopes.contains(&"read_all_orders"));
    assert!(!found.customer_data && found.places.is_empty());
}
