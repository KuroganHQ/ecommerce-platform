use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::moving::decimal::Decimal;
use commerce::moving::reader::{Batch, Cursor, Part, Platform, ReadError, Reader};
use commerce::moving::record::{
    Benefit, CategoryRef, Data, Decision, Place, Product, Record, Target, Tracking, Vat, Visibility,
};
use commerce::moving::report::Report;
use commerce::moving::run::{self, Move, MoveStatus, NewMove, Worker};
use commerce::moving::shopify::{API_VERSION, Access, CUSTOMER_DATA, Connection, FILES, Files};
use commerce::moving::source::{Defaults, Way};
use commerce::moving::tabular::{self, Columns, MoveFile};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use platform::http::SafeClient;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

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

async fn stored(files: &[(&str, &[u8])]) -> Files {
    let (tenant, id) = (Uuid::now_v7(), Uuid::now_v7());
    let storage = testkit::memory_storage();
    let mut known = BTreeMap::new();
    for (kind, bytes) in files {
        let key = Path::from(format!("moves/{tenant}/{id}/files/{kind}"));
        storage
            .private
            .put(&key, bytes.to_vec().into())
            .await
            .unwrap();
        let file = MoveFile::expected(Some(format!("{kind}.csv")), bytes.len() as u64);
        let columns = FILES.iter().find(|k| k.name == *kind).unwrap().columns;
        let seen = tabular::inspect(bytes, &file, columns, false, &Columns::new()).unwrap();
        assert!(seen.missing.is_empty(), "{kind}: {:?}", seen.missing);
        known.insert((*kind).to_owned(), seen);
    }
    Files {
        storage,
        tenant,
        id,
        files: known,
        prices_without_vat: false,
        defaults: Defaults {
            locale: "en".into(),
            currency: "USD".into(),
            now: chrono::Utc::now(),
        },
    }
}

#[tokio::test]
async fn a_product_file_gives_whole_products() {
    for (file, both) in [(PRODUCTS, true), (OLD_PRODUCTS, false)] {
        let files = stored(&[("products", file)]).await;
        assert_eq!(files.parts(), [Part::Products]);
        let batch = all(&files, Part::Products).await.unwrap();
        assert_eq!(batch.records.len(), 1);
        let record = &batch.records[0];
        assert_eq!(record.old_urls, ["/products/glazed-mug"]);
        assert_eq!(noted(record), ["currency_assumed", "vat_assumed"]);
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
            assert_eq!(p.variants.len(), 2, "a row with a picture is no variant");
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

#[tokio::test]
async fn prices_stock_and_visibility_of_a_file_say_no_more_than_the_file() {
    let file = format!(
        "{SHORT}\n\
         a,A,Title,Default Title,,,,deny,\"24,00\",24.00,true,123,false,active,true\n\
         b,B,Title,Default Title,B-1,shopify,-3,continue,10.00,9.00,false,,false,draft,true\n\
         c,C,Title,Default Title,C-1,shopify,1,deny,ask,,true,,false,active,false\n\
         d,Card,Title,Default Title,D-1,,,deny,50.00,,,,true,active,true\n\
         ,No handle,Title,Default Title,E-1,,,deny,50.00,,,,false,active,true\n"
    );
    let files = stored(&[("products", file.as_bytes())]).await;
    let batch = all(&files, Part::Products).await.unwrap();
    assert_eq!(
        codes(&batch),
        [("gift_card", "Card"), ("row_incomplete", "products.csv:6")]
    );
    let [a, b, c] = &batch.records[..] else {
        panic!("{batch:?}")
    };
    let of = |r: &Record| data!(r, Product).clone();
    let price = |p: &Product| p.variants[0].prices[0].clone();
    assert!(of(a).options.is_empty() && of(a).variants[0].values.is_empty());
    assert_eq!(of(a).variants[0].sku, None);
    assert_eq!(price(&of(a)).amount, dec("24.00"), "a decimal comma");
    assert_eq!(price(&of(a)).regular, None, "the same price is no sale");
    let stock = |p: &Product| p.variants[0].stock.clone().unwrap();
    assert_eq!(stock(&of(a)).tracking, Tracking::Untracked);
    assert_eq!(stock(&of(b)).tracking, Tracking::Tracked(dec("0")));
    assert!(stock(&of(b)).sell_when_out && !stock(&of(a)).sell_when_out);
    assert_eq!(price(&of(b)).regular, None, "a lower price is no sale");
    let seen = [a, b, c].map(|r| of(r).visibility);
    assert_eq!(
        seen,
        [Visibility::Public, Visibility::Hidden, Visibility::Hidden]
    );
    assert!(of(c).variants[0].prices.is_empty());
    assert!(noted(c).contains(&"price_unreadable"));
    assert_eq!(price(&of(a)).vat, Vat::Included);

    assert_eq!(price(&of(b)).vat, Vat::IncludedAt(dec("0")), "untaxed");

    let net = Files {
        prices_without_vat: true,
        ..files
    };
    let batch = all(&net, Part::Products).await.unwrap();
    let [a, b, _] = &batch.records[..] else {
        panic!("{batch:?}")
    };
    assert_eq!(price(&of(a)).vat, Vat::Excluded(None));
    assert_eq!(price(&of(b)).vat, Vat::Excluded(Some(dec("0"))), "untaxed");
    assert_eq!(noted(a), ["currency_assumed"]);
}

#[tokio::test]
async fn people_and_orders_come_from_their_files() {
    let files = stored(&[
        ("orders", ORDERS),
        ("customers", CUSTOMERS),
        ("redirects", REDIRECTS),
    ])
    .await;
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
    assert!(noted(&orders.records[0]).is_empty());
    assert_eq!(order.number, "#1042");
    assert_eq!(order.placed_at.to_rfc3339(), "2026-12-10T14:13:52+00:00");
    assert_eq!(
        order.status.as_deref(),
        Some("partially refunded, fulfilled")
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
async fn an_order_somebody_waits_for_is_open() {
    let file = b"Name,Created at,Total,Financial Status,Fulfillment Status,Cancelled at\n\
        #1,2026-12-10 09:13:52 -0500,1.00,paid,fulfilled,\n\
        #2,2026-12-10 09:13:52 -0500,1.00,paid,,\n\
        #3,2026-12-10 09:13:52 -0500,1.00,pending,fulfilled,\n\
        #4,2026-12-10 09:13:52 -0500,1.00,refunded,,\n\
        #5,2026-12-10 09:13:52 -0500,1.00,pending,,2026-12-11 09:13:52 -0500\n\
        #6,some day,1.00,paid,fulfilled,\n";
    let batch = all(&stored(&[("orders", file)]).await, Part::Orders).await;
    let batch = batch.unwrap();
    let open = batch.records.iter().filter(|r| !r.notes.is_empty());
    let open: Vec<_> = open.map(|r| data!(r, Order).number.as_str()).collect();
    assert_eq!(open, ["#2", "#3"]);
    assert_eq!(codes(&batch), [("order_date_unreadable", "orders.csv:7")]);
}

type Canned = (u16, Vec<(&'static str, String)>, Value);

#[derive(Default)]
struct Said {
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
        [
            "/products/tricko-basic",
            "/en/products/basic-tee",
            "/collections/all/products/tricko-basic",
            "/collections/obleceni/products/tricko-basic",
            "/collections/novinky/products/tricko-basic",
        ]
    );
    assert_eq!(noted(tee), ["video_left_out"]);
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
    let untaxed = bag.variants[0].prices[0].vat;
    assert_eq!(untaxed, Vat::IncludedAt(dec("0")), "its rate is known");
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
async fn a_chosen_place_that_is_gone_is_asked_for_again() {
    let server = Server::start().await;
    let token = Access::Token("shpat_old".into());
    for chosen in [&["409"][..], &["401", "409"]] {
        let shop = server.connect(token.clone(), chosen);
        let found = shop.check().await.unwrap();
        assert_eq!(found.places.len(), 2);
        assert!(found.places.iter().all(|p| !p.chosen), "{chosen:?}");
        let got = shop.read(&at(Part::Products, None)).await;
        assert!(matches!(&got, Err(ReadError::Stop(n)) if n.code == "places_gone"));
    }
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
    assert_eq!(codes(&batch), [("customer_without_email", "505")]);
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
    assert_eq!(totals, [Some(dec("755")), Some(dec("195"))]);
    assert_eq!(order.lines[0].product.as_deref(), Some("101"));
    assert_eq!(order.refunds.len(), 1, "nothing was paid back in the other");
    assert_eq!(order.refunds[0].amount, dec("377.50"));
    assert_eq!(
        order.delivery.as_ref().unwrap().company.as_deref(),
        Some("Keramika s.r.o.")
    );
    let open = data!(batch.records[3], Order);
    assert_eq!(open.lines.len(), 10, "two are on the next page");
    assert_eq!(noted(&batch.records[3]), ["order_open"]);
    let cancelled = data!(batch.records[4], Order);
    assert_eq!(
        cancelled.status.as_deref(),
        Some("cancelled, voided, unfulfilled")
    );
    assert!(noted(&batch.records[4]).is_empty());
}

#[tokio::test]
async fn orders_a_key_may_not_see_are_said_and_not_counted() {
    let server = Server::start().await;
    let mut access = recorded("Access", &json!({}));
    let scopes = access["currentAppInstallation"]["accessScopes"].as_array_mut();
    scopes.unwrap().retain(|s| s["handle"] != "read_all_orders");
    server.first("Access", (200, vec![], json!({ "data": access })));
    let shop = server.open();
    let batch = shop.read(&at(Part::Orders, None)).await.unwrap();
    assert_eq!(batch.records.len(), 5);
    assert_eq!(codes(&batch), [("test_order", "#1006")]);
    let rest = shop.read(&at(Part::Orders, batch.next.as_deref())).await;
    assert!(matches!(&rest, Err(ReadError::Scope(s)) if s == "read_all_orders"));
}

#[tokio::test]
async fn each_kind_of_personal_data_is_looked_for_on_the_page() {
    for (operation, part, field) in [
        ("Customers", Part::Customers, "defaultEmailAddress"),
        ("Marketing", Part::Marketing, "defaultEmailAddress"),
    ] {
        let server = Server::start().await;
        let mut data = recorded(operation, &json!({ "range": null, "first": true }));
        for node in data["page"]["nodes"].as_array_mut().unwrap() {
            node[field] = Value::Null;
        }
        server.first(operation, (200, vec![], json!({ "data": data })));
        let got = server.open().read(&at(part, None)).await;
        assert!(
            matches!(&got, Err(ReadError::Scope(s)) if s == CUSTOMER_DATA),
            "{operation} {got:?}"
        );
    }
    let server = Server::start().await;
    let mut data = recorded("Customers", &json!({ "range": null, "first": true }));
    for node in data["page"]["nodes"].as_array_mut().unwrap() {
        for address in node["addressesV2"]["nodes"].as_array_mut().unwrap() {
            address["address1"] = Value::Null;
        }
    }
    server.first("Customers", (200, vec![], json!({ "data": data })));
    let got = server.open().read(&at(Part::Customers, None)).await;
    assert!(matches!(&got, Err(ReadError::Scope(s)) if s == CUSTOMER_DATA));
}

#[tokio::test]
async fn orders_taken_by_phone_are_read() {
    let server = Server::start().await;
    let mut data = recorded("Orders", &json!({ "range": null, "first": true }));
    for node in data["page"]["nodes"].as_array_mut().unwrap() {
        node["email"] = Value::Null;
        node["phone"] = "+420601000001".into();
    }
    server.first("Orders", (200, vec![], json!({ "data": data })));
    let batch = server.open().read(&at(Part::Orders, None)).await.unwrap();
    assert_eq!(batch.records.len(), 5);
}

#[tokio::test]
async fn a_limit_holds_for_each_code_of_a_discount() {
    let server = Server::start().await;
    let mut data = recorded("Discounts", &json!({ "range": null, "first": true }));
    data["page"]["nodes"][1]["discount"]["usageLimit"] = 5.into();
    server.first("Discounts", (200, vec![], json!({ "data": data })));
    let batch = server.open().read(&at(Part::Coupons, None)).await.unwrap();
    let left = batch.records.iter().map(|r| data!(r, Coupon));
    let left: Vec<_> = left.map(|c| (c.code.as_str(), c.uses_left)).collect();
    assert_eq!(left[1..3], [("STOVKA", Some(5)), ("STOVKA-JANA", Some(4))]);
}

#[tokio::test]
async fn many_redirects_come_in_batches_the_oldest_first() {
    let server = Server::start().await;
    let page = |from: u32, more: bool| {
        let node = |n: u32| json!({ "id": format!("gid://shopify/UrlRedirect/{n}"), "path": format!("/a{n}"), "target": format!("/a{}", n - 1) });
        let nodes: Vec<Value> = (from..from + 250).map(node).collect();
        let data = json!({ "page": { "nodes": nodes, "pageInfo": { "hasNextPage": more } } });
        (200, vec![], json!({ "data": data }))
    };
    server.first("Redirects", page(251, true));
    server.first("Redirects", page(501, true));
    server.first("Redirects", page(751, false));
    let shop = server.open();
    let (mut after, mut from, mut sizes) = (None, Vec::new(), Vec::new());
    loop {
        let batch = shop.read(&at(Part::Redirects, after.as_deref())).await;
        let batch = batch.unwrap();
        sizes.push(batch.records.len());
        let paths = batch
            .records
            .iter()
            .map(|r| data!(r, Redirect).from.clone());
        from.extend(paths.filter(|f| !f.starts_with("/blogs/")));
        after = batch.next;
        if after.is_none() {
            break;
        }
    }
    assert!(
        sizes.len() > 1 && sizes.iter().all(|n| *n <= 500),
        "{sizes:?}"
    );
    assert_eq!(from.len(), 750);
    assert_eq!((from[0].as_str(), from[749].as_str()), ("/a251", "/a1000"));
    let asked = server.said.lock().unwrap().asked.clone();
    let asked = asked.iter().filter(|(o, _)| o == "Redirects");
    let asked: Vec<_> = asked.map(|(_, v)| v["range"].clone()).collect();
    assert_eq!(asked, [json!(null), json!("id:>=501"), json!("id:>=751")]);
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
            Target::Url("/blog".into()),
            Target::Page("CATALOG".into()),
            Target::Page("article/710".into()),
        ]
    );
    let below = &main.items[1].children[0];
    assert_eq!(below.target, Target::Product("101".into()));
    assert_eq!(below.labels["cs"], "Tričko Basic");

    let batch = all(&shop, Part::Redirects).await.unwrap();
    let led: Vec<_> = batch
        .records
        .iter()
        .map(|r| data!(r, Redirect))
        .map(|r| (r.from.as_str(), r.to.as_str()))
        .collect();
    let blog = led.iter().position(|r| *r == ("/blogs/novinky", "/blog"));
    let diary = led.iter().position(|r| *r == ("/denik", "/blogs/novinky"));
    assert!(blog.is_some() && blog < diary, "{led:?}");
    assert_eq!(led.len(), 4);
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
            ("coupon_condition", "JEDNOU"),
            ("coupon_condition", "JENTRICKA"),
            ("coupon_condition", "KAZDYKUS"),
            ("coupon_condition", "VIP"),
            ("coupon_condition", "TRIKUSY"),
            ("coupon_condition", "SPOLU"),
            ("coupon_over", "LONI"),
            ("coupon_over", "VYCERPANO"),
            ("automatic_discount", "Víkendová sleva"),
            ("coupon_condition", "2PLUS1"),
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
            ReadError::Stop(why) => assert_eq!((why.code.as_str(), credentials), (error, false)),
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
async fn a_wait_asked_for_on_a_later_page_is_kept() {
    let server = Server::start().await;
    let mut first = recorded("Customers", &json!({ "range": null, "first": true }));
    first["page"]["pageInfo"]["hasNextPage"] = true.into();
    server.first("Customers", (200, vec![], json!({ "data": first })));
    let busy = vec![("retry-after", "120".to_owned())];
    server.first("Customers", (429, busy, json!({})));
    let shop = server.open();
    let batch = shop.read(&at(Part::Customers, None)).await.unwrap();
    assert_eq!(
        (batch.records.len(), batch.next.as_deref()),
        (5, Some("507"))
    );
    let wait = batch.wait_until.unwrap() - chrono::Utc::now();
    assert!((100..=120).contains(&wait.num_seconds()), "{wait}");
}

#[tokio::test]
async fn other_answers_never_look_like_an_empty_shop() {
    let wait = vec![("retry-after", "120".to_owned())];
    let moved = vec![("location", "https://evil.example/".to_owned())];
    let old = vec![("x-shopify-api-version", "2026-01".to_owned())];
    for (canned, expected) in [
        ((402, vec![], json!({})), "stop shop_frozen"),
        ((404, vec![], json!({})), "stop no_such_shop"),
        ((301, moved, json!({})), "stop shop_renamed"),
        ((200, vec![], json!("<html>")), "stop not_shopify"),
        ((429, wait, json!({})), "retry"),
        ((503, vec![], json!({})), "retry"),
        ((200, old, json!({ "data": {} })), "invalid answer_unclear"),
        (
            (200, vec![], json!({ "data": {} })),
            "invalid answer_unclear",
        ),
    ] {
        let server = Server::start().await;
        server.first("Redirects", canned);
        let got = server.open().read(&at(Part::Redirects, None)).await;
        let got = match got.unwrap_err() {
            ReadError::Stop(why) => format!("stop {}", why.code),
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
        (found.name.as_str(), found.address.as_str()),
        ("Juniper Kiln", "juniper.example")
    );
    assert!(found.missing_rights.is_empty());
    let places: Vec<_> = found
        .places
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str(), p.chosen))
        .collect();
    assert_eq!(places, [("401", "Sklad", true), ("402", "Prodejna", true)]);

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
    let lacks = |right: &str| found.missing_rights.iter().any(|r| r == right);
    assert!(!lacks("read_products") && lacks("read_all_orders"));
    assert!(lacks(CUSTOMER_DATA) && found.places.is_empty());
}

struct Run {
    db: PgPool,
    shop: Shop,
    worker: Worker,
}

impl Run {
    async fn new(owner: PgPool, server: &Server) -> Self {
        let db = testkit::runtime_pool(&owner, 4).await;
        Self {
            shop: testkit::storefront::shop(&db, "novy").await,
            db,
            worker: Worker {
                storage: testkit::memory_storage(),
                fetch: SafeClient::new(["localhost".to_owned()]).unwrap(),
                secrets: Some(SecretBox::new(&[7; 32])),
                shopify_url: server.base.clone(),
            },
        }
    }

    async fn tx(&self) -> TenantTx {
        tenant_tx(&self.db, self.shop.tenant).await.unwrap()
    }

    async fn open(&self) -> Uuid {
        self.open_by(Way::Connection).await
    }

    async fn open_by(&self, way: Way) -> Uuid {
        let mut tx = self.tx().await;
        let input = NewMove {
            platform: Platform::Shopify,
            way,
            address: "juniper.example".into(),
            market_id: self.shop.cz,
        };
        let id = run::create(&mut tx, "owner", &input).await.unwrap().id;
        tx.commit().await.unwrap();
        id
    }

    async fn give(&self, id: Uuid, keys: &[(&str, &str)]) -> Result<Move, Error> {
        let mut tx = self.tx().await;
        let values = keys.iter().map(|(k, v)| ((*k).into(), (*v).into()));
        let keys = run::Access {
            values: values.collect(),
        };
        let secrets = self.worker.secrets.as_ref().unwrap();
        let fetch = &self.worker.fetch;
        let given = run::set_access(&mut tx, secrets, fetch, "owner", id, &keys).await?;
        tx.commit().await?;
        Ok(given)
    }

    async fn settle(&self, id: Uuid) -> Move {
        for _ in 0..60 {
            let m = run::get(&mut self.tx().await, id).await.unwrap();
            if !matches!(m.status, MoveStatus::Reading | MoveStatus::Writing) {
                return m;
            }
            let turn = self.one::<i32>("SELECT turn FROM shop_moves WHERE id = $1", id);
            let (turn, tenant) = (turn.await, self.shop.tenant);
            run::step(&self.db, &self.worker, tenant, id, turn)
                .await
                .unwrap();
        }
        panic!("the move never settles");
    }

    async fn read(&self, id: Uuid) -> Move {
        let mut tx = self.tx().await;
        let all = run::Parts::default();
        run::read(&mut tx, "owner", id, &all).await.unwrap();
        tx.commit().await.unwrap();
        self.settle(id).await
    }

    async fn write(&self, id: Uuid) -> Move {
        let mut tx = self.tx().await;
        run::write(&mut tx, "owner", id).await.unwrap();
        tx.commit().await.unwrap();
        self.settle(id).await
    }

    async fn one<T>(&self, query: &'static str, id: Uuid) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres>
            + sqlx::Type<sqlx::Postgres>
            + Send
            + Unpin
            + 'static,
    {
        sqlx::query_scalar(query)
            .bind(id)
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }
}

const KEYS: [(&str, &str); 3] = [
    ("shop", "https://admin.shopify.com/store/juniper"),
    ("client_id", "id"),
    ("secret", "s&cret"),
];

fn counts(report: &Report) -> Vec<(Part, u32, u32, u32)> {
    let parts = report.parts.iter();
    parts
        .map(|p| (p.part, p.created, p.known, p.left_out))
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_connected_shop_moves_once_and_its_secret_goes(db: PgPool) {
    let server = Server::start().await;
    let run = Run::new(db, &server).await;
    let id = run.open().await;
    let refused = run.give(id, &[("shop", "juniper.example")]).await;
    assert_eq!(refused.unwrap_err().code(), "invalid_shop_name");
    let given = run.give(id, &KEYS).await.unwrap();
    assert_eq!(given.access, ["client_id", "secret", "shop"]);
    assert!(!serde_json::to_string(&given).unwrap().contains("s&cret"));

    let m = run.read(id).await;
    assert_eq!((m.status, m.error), (MoveStatus::Ready, None));
    assert!(m.report.parts.iter().all(|p| p.complete), "{:?}", m.report);
    let orders = m.report.get(Part::Orders).unwrap();
    assert_eq!(orders.sums["CZK"], 521_900, "without the one that stays");
    let done = run.write(id).await;
    assert_eq!(done.status, MoveStatus::Done);
    assert_eq!(
        counts(&done.result),
        [
            (Part::Categories, 2, 0, 1),
            (Part::Products, 6, 0, 0),
            (Part::Customers, 5, 0, 0),
            (Part::Marketing, 1, 0, 3),
            (Part::Orders, 4, 0, 1),
            (Part::Pages, 4, 0, 0),
            (Part::Menus, 2, 0, 0),
            (Part::Coupons, 4, 0, 0),
            (Part::Redirects, 3, 0, 1),
        ]
    );
    let menus = done.result.get(Part::Menus).unwrap();
    assert_eq!(menus.notes[0].examples, ["Všechny produkty"]);
    let to = "SELECT to_path FROM redirects WHERE from_path = '/denik' AND tenant_id = $1";
    assert_eq!(run.one::<String>(to, run.shop.tenant).await, "/blog");
    let sealed = "SELECT access IS NOT NULL OR access_names <> '{}' FROM shop_moves WHERE id = $1";
    assert!(!run.one::<bool>(sealed, id).await);

    let again = run.open().await;
    run.give(again, &KEYS).await.unwrap();
    run.read(again).await;
    let done = run.write(again).await;
    assert!(done.result.parts.iter().all(|p| p.created == 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeat_remembers_the_shop_and_the_choices_but_no_secret(db: PgPool) {
    let server = Server::start().await;
    let run = Run::new(db, &server).await;
    let id = run.open().await;
    run.give(id, &KEYS).await.unwrap();
    run.give(id, &[("places", "401")]).await.unwrap();
    run.read(id).await;
    assert_eq!(run.write(id).await.status, MoveStatus::Done);

    let again = run.open().await;
    let kept = run::get(&mut run.tx().await, again).await.unwrap().access;
    assert_eq!(kept, ["client_id", "places", "shop"]);
    let other = run.give(again, &[("shop", "other.myshopify.com")]).await;
    assert_eq!(other.unwrap_err().code(), "other_shop");
    let emptied = run.give(again, &[("shop", "")]).await.unwrap();
    assert!(emptied.access.contains(&"shop".to_owned()));
    let other = run.give(again, &[("shop", "other.myshopify.com")]).await;
    assert_eq!(other.unwrap_err().code(), "other_shop", "after emptying it");
    run.give(again, &[("secret", "s&cret")]).await.unwrap();
    let m = run.read(again).await;
    let products = m.report.get(Part::Products).unwrap();
    assert_eq!(products.note_count("stock_changes"), 0, "still one place");
    run.write(again).await;
    let kept = "SELECT choices::text FROM move_sources WHERE tenant_id = $1";
    let kept = run.one::<String>(kept, run.shop.tenant).await;
    assert!(!kept.contains("s&cret") && kept.contains("juniper.myshopify.com"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeat_by_files_remembers_what_was_said_of_vat(db: PgPool) {
    let server = Server::start().await;
    let run = Run::new(db, &server).await;
    for expected in [&[][..], &["prices_without_vat"]] {
        let id = run.open_by(Way::Files).await;
        let m = run::get(&mut run.tx().await, id).await.unwrap();
        assert_eq!(m.access, expected);
        run.give(id, &[("prices_without_vat", "yes")])
            .await
            .unwrap();
        let mut tx = run.tx().await;
        run::cancel(&mut tx, "owner", id).await.unwrap();
        tx.commit().await.unwrap();
    }
    let id = run.open_by(Way::Files).await;
    let taken_back = run.give(id, &[("prices_without_vat", "")]).await.unwrap();
    assert!(taken_back.access.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shop_forgets_the_chosen_places(db: PgPool) {
    let server = Server::start().await;
    let run = Run::new(db, &server).await;
    let id = run.open().await;
    run.give(id, &KEYS).await.unwrap();
    let refused = run.give(id, &[("places", "401,x")]).await.unwrap_err();
    assert_eq!(refused.code(), "invalid_access");
    let given = run.give(id, &[("places", "401")]).await.unwrap();
    assert!(given.access.contains(&"places".to_owned()));
    let same = run.give(id, &[("shop", "juniper.myshopify.com")]).await;
    assert!(same.unwrap().access.contains(&"places".to_owned()));
    let other = run.give(id, &[("shop", "other.myshopify.com")]).await;
    assert!(!other.unwrap().access.contains(&"places".to_owned()));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_right_that_is_missing_stops_its_part_only(db: PgPool) {
    let server = Server::start().await;
    let denied = "Access denied for orders field. Required access: `read_orders` access scope.";
    server.refuse("Orders", denied, Some("ACCESS_DENIED"));
    let run = Run::new(db, &server).await;
    let id = run.open().await;
    run.give(id, &KEYS).await.unwrap();
    let m = run.read(id).await;
    assert_eq!(m.status, MoveStatus::Ready);
    let orders = m.report.get(Part::Orders).unwrap();
    let error = orders.error.as_ref().unwrap();
    assert_eq!(
        (error.code.as_str(), error.at.as_str(), orders.complete),
        ("right_missing", "read_orders", false)
    );
    assert!(m.report.get(Part::Redirects).unwrap().complete);

    let not_installed = json!({ "error": "app_not_installed" });
    server.first("token", (400, vec![], not_installed));
    let m = run.read(id).await;
    assert_eq!(m.status, MoveStatus::Failed);
    assert_eq!(m.error.as_deref(), Some("app_not_installed"));
}
