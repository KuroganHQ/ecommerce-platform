use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::pickup_points::Timing;
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::manual_orders;

const CZ: &str = include_str!("../../../commerce/tests/it/pickup_points/cz.json");
pub(crate) const SHOP: &str = "CZ10000-PSHOP901";
const SLOVAK_SHOP: &str = "SK81101-PSHOP901";
pub(crate) const BOX: &str = "CZ14000-PLOCKER003";

#[derive(Clone, Default)]
pub(crate) struct Gate {
    asked: Arc<AtomicUsize>,
    shut: Arc<tokio::sync::Mutex<()>>,
}

impl Gate {
    pub(crate) async fn pass(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        drop(self.shut.lock().await);
    }

    pub(crate) async fn while_asked<A, B>(
        &self,
        asking: impl Future<Output = A>,
        meanwhile: impl Future<Output = B>,
    ) -> (A, B) {
        let shut = self.shut.lock().await;
        let before = self.asked.load(Ordering::SeqCst);
        let meanwhile = async {
            let mut tries = 0;
            while self.asked.load(Ordering::SeqCst) == before {
                assert!(tries < 500, "nobody asked for the points");
                tries += 1;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let done = meanwhile.await;
            drop(shut);
            done
        };
        tokio::join!(asking, meanwhile)
    }
}

pub(crate) struct Gls {
    pub(crate) url: String,
    pub(crate) gate: Gate,
    asked: Arc<AtomicUsize>,
    items: Arc<Mutex<Option<Vec<Value>>>>,
}

impl Gls {
    pub(crate) async fn start() -> Self {
        let mut items: Vec<Value> =
            serde_json::from_value(serde_json::from_str::<Value>(CZ).unwrap()["items"].clone())
                .unwrap();
        let mut slovak = items.iter().find(|p| p["id"] == SHOP).unwrap().clone();
        slovak["id"] = json!(SLOVAK_SHOP);
        slovak["contact"]["countryCode"] = json!("SK");
        items.push(slovak);
        let gls = Self {
            url: String::new(),
            gate: Gate::default(),
            asked: Arc::default(),
            items: Arc::new(Mutex::new(Some(items))),
        };
        let (gate, asked, items) = (gls.gate.clone(), gls.asked.clone(), gls.items.clone());
        let handler = || async move {
            asked.fetch_add(1, Ordering::SeqCst);
            gate.pass().await;
            match &*items.lock().unwrap() {
                Some(items) => Ok(axum::Json(json!({ "items": items }))),
                None => Err(StatusCode::BAD_GATEWAY),
            }
        };
        let router = axum::Router::new().route("/CZ.json", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, ..gls }
    }

    pub(crate) fn carriers(&self) -> Carriers {
        let nowhere = || "http://127.0.0.1:1".to_owned();
        self.listed_in(
            Carriers::new(
                nowhere(),
                nowhere(),
                nowhere(),
                nowhere(),
                nowhere(),
                nowhere(),
                None,
            )
            .unwrap(),
        )
    }

    pub(crate) fn listed_in(&self, carriers: Carriers) -> Carriers {
        let always_ask = Timing {
            renew_after: Duration::ZERO,
            refuse_within: Duration::ZERO,
            retry_after: Duration::ZERO,
            timeout: Duration::from_secs(5),
        };
        let url = format!("{}/CZ.json", self.url);
        carriers.with_gls_points(&url, always_ask)
    }

    pub(crate) fn closes(&self, id: &str) {
        let mut items = self.items.lock().unwrap();
        items.as_mut().unwrap().retain(|p| p["id"] != id);
    }

    fn takes_no_cash(&self, id: &str) {
        let mut items = self.items.lock().unwrap();
        let point = items.as_mut().unwrap().iter_mut().find(|p| p["id"] == id);
        point.unwrap()["features"] = json!(["delivery"]);
    }

    pub(crate) fn fails(&self) {
        *self.items.lock().unwrap() = None;
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

pub(crate) fn method(market_id: Uuid, carrier: Carrier) -> ShippingMethodInput {
    ShippingMethodInput {
        market_id,
        carrier,
        name_i18n: [("cs".to_owned(), "GLS".to_owned())].into(),
        description_i18n: Default::default(),
        price_minor: 7900,
        free_over_minor: None,
        weight_tiers: vec![],
        cod_allowed: true,
        cod_fee_minor: 3900,
        active: true,
        position: 1,
        delivery_days: None,
        counter_recording_confirmed: false,
    }
}

pub(crate) fn chosen(id: &str) -> Value {
    json!({"id": id, "name": "From the browser", "street": "Nowhere 1", "city": "Praha",
           "zip": "110 00", "country": "CZ"})
}

pub(crate) struct Ctx {
    pub(crate) phone: manual_orders::Ctx,
    pub(crate) runtime: PgPool,
    pub(crate) point: Uuid,
    pub(crate) gls: Gls,
}

pub(crate) async fn setup(db: PgPool) -> Ctx {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let mut phone = manual_orders::setup(db).await;
    let gls = Gls::start().await;
    phone.s.carriers = Some(gls.carriers());
    let mut tx = platform::db::tenant_tx(&runtime, phone.shop.tenant)
        .await
        .unwrap();
    let input = method(phone.shop.cz, Carrier::GlsPoint);
    let point = commerce::shipping::create(&mut tx, "t", &input)
        .await
        .unwrap()
        .id;
    sqlx::query(
        "INSERT INTO bank_accounts (tenant_id, market_id, currency, iban, account_name)
         VALUES ($1, $2, 'CZK', 'CZ6508000000192000145399', 'Demo')",
    )
    .bind(phone.shop.tenant)
    .bind(phone.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Ctx {
        phone,
        runtime,
        point,
        gls,
    }
}

pub(crate) fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    let code = answer.1["code"].as_str().unwrap_or_default();
    (answer.0.as_u16(), code)
}

impl Ctx {
    async fn shopper(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        let shop = &self.phone.shop;
        call.header("x-storefront-token", shop.token.clone())
            .header("x-market", shop.cz.to_string())
            .header("x-shop-origin", shop.origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.phone.s)
            .await
    }

    async fn step(&self, cart: &str, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = self.shopper(call.header("x-cart-token", cart)).await;
        (status, body)
    }

    pub(crate) async fn put(&self, cart: &str, step: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/storefront/v1/checkout/{step}");
        self.step(cart, Call::put(&path, body)).await
    }

    pub(crate) async fn view(&self, cart: &str) -> Value {
        self.step(cart, Call::get("/storefront/v1/checkout"))
            .await
            .1
    }

    pub(crate) async fn cart(&self, phone: Option<&str>) -> String {
        let cart = self.cart_without_address(phone).await;
        self.lives_in_czechia(&cart).await;
        cart
    }

    pub(crate) async fn delivers_to_slovakia_too(&self) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE markets SET country_codes = '{CZ,SK}' WHERE id = $1")
            .bind(self.phone.shop.cz)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn lives_in_czechia(&self, cart: &str) -> Value {
        let home = json!({"billing": {"name": "Jana Nováková", "street": "Dlouhá 12",
                          "city": "Praha", "postal_code": "110 00", "country": "CZ"}});
        let (status, body) = self.put(cart, "addresses", home).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn cart_without_address(&self, phone: Option<&str>) -> String {
        let (_, _, res) = self
            .shopper(Call::post("/storefront/v1/cart", json!({})))
            .await;
        let shop_cart = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        let line = json!({"variant_id": self.phone.shop.variants[0], "quantity": 1});
        self.step(&shop_cart, Call::post("/storefront/v1/cart/lines", line))
            .await;
        let handoff = Call::post("/storefront/v1/cart/handoff", json!({}));
        let (_, handoff) = self.step(&shop_cart, handoff).await;
        let token = json!({"token": handoff["token"]});
        let (_, body, _) = self
            .shopper(Call::post("/storefront/v1/checkout/handoff", token))
            .await;
        let cart = body["cart_token"].as_str().unwrap().to_owned();
        let contact = json!({"email": "jana@example.test", "phone": phone});
        self.put(&cart, "contact", contact).await;
        cart
    }

    pub(crate) async fn choose(&self, cart: &str, id: &str) -> (StatusCode, Value) {
        let body = json!({"method_id": self.point, "pickup_point": chosen(id)});
        self.put(cart, "shipping", body).await
    }

    pub(crate) async fn pay(&self, cart: &str, method: &str) -> (StatusCode, Value) {
        self.put(cart, "payment", json!({ "method": method })).await
    }

    pub(crate) async fn ready(&self, id: &str, payment: &str) -> String {
        let cart = self.cart(Some("+420 777 123 456")).await;
        let chosen = self.choose(&cart, id).await;
        assert_eq!(chosen.0, StatusCode::OK, "{}", chosen.1);
        let paid = self.pay(&cart, payment).await;
        assert_eq!(paid.0, StatusCode::OK, "{}", paid.1);
        cart
    }

    pub(crate) async fn place(&self, cart: &str, key: &str) -> (StatusCode, Value) {
        let view = self.view(cart).await;
        self.place_view(cart, key, &view).await
    }

    async fn place_view(&self, cart: &str, key: &str, view: &Value) -> (StatusCode, Value) {
        let body = json!({
            "version": view["cart"]["version"],
            "total_minor": view["totals"]["total"]["amount_minor"],
            "accept_terms": true, "accept_withdrawal": true,
        });
        let call = Call::post("/storefront/v1/checkout/place-order", body).key(key);
        self.step(cart, call).await
    }

    pub(crate) async fn one<T>(&self, sql: &'static str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    pub(crate) async fn orders(&self) -> i64 {
        self.one("SELECT count(*) FROM orders").await
    }

    pub(crate) async fn stored(&self) -> Value {
        self.one("SELECT pickup_point FROM orders").await
    }

    pub(crate) async fn search(&self, cart: &str, query: &str) -> (StatusCode, Value) {
        let path = format!("/storefront/v1/checkout/pickup-points?{query}");
        self.step(cart, Call::get(&path)).await
    }

    pub(crate) fn phone_order(&self, id: &str, payment: &str) -> Value {
        let mut order = self.phone.order(payment);
        order["shipping"] = json!({"method_id": self.point, "pickup_point": chosen(id)});
        order
    }

    pub(crate) async fn take(&self, order: &Value, key: &str) -> (StatusCode, Value) {
        let (status, preview) = self.phone.preview(order).await;
        if status != StatusCode::OK {
            return (status, preview);
        }
        let total = preview["checkout"]["totals"]["total"]["amount_minor"].as_i64();
        let (status, body, _) = self.phone.create(order, total.unwrap(), key).await;
        (status, body)
    }
}

pub(crate) fn payment<'a>(view: &'a Value, kind: &str) -> &'a Value {
    let methods = view["payment_methods"].as_array().unwrap();
    methods.iter().find(|m| m["kind"] == kind).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopper_and_staff_find_the_same_points(db: PgPool) {
    let c = setup(db).await;
    let cart = c.cart(None).await;
    let asked = format!("method_id={}&country=CZ&q=praha", c.point);
    let (status, found) = c.search(&cart, &asked).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        (&found["total"], &found["nearby"]),
        (&json!(2), &json!(false))
    );
    assert_eq!(
        found["points"][0],
        json!({
            "id": SHOP, "name": "Vzorová trafika", "street": "Vzorová 45", "city": "Praha",
            "zip": "10000", "country": "CZ", "takes_cash": true, "kind": "shop", "needs_app": false,
            "hours": [
                {"first_day": 1, "last_day": 5, "times": [
                    {"from": "09:15", "to": "13:15"}, {"from": "14:15", "to": "17:15"}]},
                {"first_day": 6, "last_day": 6, "times": [{"from": "09:00", "to": "12:00"}]},
            ],
        })
    );
    assert_eq!(found["points"][1]["id"], BOX);
    assert_eq!(found["points"][1]["kind"], "box");
    assert_eq!(found["points"][1]["takes_cash"], false);

    let path = format!(
        "/admin/v1/orders/pickup-points?market_id={}&{asked}",
        c.phone.shop.cz
    );
    let (status, same, _) = c.phone.admin(Call::get(&path)).await;
    assert_eq!((status, same), (StatusCode::OK, found));
    let (status, _, _) = Call::get(&path)
        .tenant(c.phone.shop.tenant)
        .send(&c.phone.s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn points_are_searched_only_for_an_offered_method_with_a_list(db: PgPool) {
    let c = setup(db).await;
    let cart = c.cart(None).await;
    let packeta = c.phone.pickup;
    for (query, refused) in [
        (
            format!("method_id={packeta}&country=CZ&q=praha"),
            "no_point_list",
        ),
        (
            format!("method_id={}&country=CZ&q=praha", Uuid::now_v7()),
            "unknown_shipping_method",
        ),
        (
            format!("method_id={}&country=SK&q=kosice", c.point),
            "ship_to_not_allowed",
        ),
        (
            format!("method_id={}&country=CZ&q=p", c.point),
            "invalid_search",
        ),
        (
            format!("method_id={}&country=CZ&q={}", c.point, "p".repeat(61)),
            "invalid_search",
        ),
    ] {
        assert_eq!(
            code(&c.search(&cart, &query).await),
            (422, refused),
            "{query}"
        );
    }
    let good = format!("method_id={}&country=CZ&q=praha", c.point);
    let (status, _) = c.search("not-a-cart", &good).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let mut tx = platform::db::tenant_tx(&c.runtime, c.phone.shop.tenant)
        .await
        .unwrap();
    sqlx::query("DELETE FROM enabled_carriers WHERE carrier = 'gls'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let off = c.search(&cart, &good).await;
    assert_eq!(code(&off), (422, "unknown_shipping_method"));
    assert_eq!(c.gls.asked(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_order_keeps_the_point_as_gls_lists_it(db: PgPool) {
    let c = setup(db).await;
    let listed = json!({"id": BOX, "name": "GLS Parcel Box", "city": "Praha 4", "zip": "14000",
        "street": "Budějovická 1667/64 (Obchodní centrum)", "country": "CZ", "takes_cash": false});
    let cart = c.cart(Some("+420 777 123 456")).await;
    let mut lie = chosen(BOX);
    lie["takes_cash"] = json!(true);
    let body = json!({"method_id": c.point, "pickup_point": lie});
    let (status, view) = c.put(&cart, "shipping", body).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["pickup_point"], listed);
    c.pay(&cart, "bank_transfer").await;
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
    assert_eq!(c.stored().await, listed);

    let taken = c.take(&c.phone_order(BOX, "bank_transfer"), "p").await;
    assert_eq!(taken.0, StatusCode::CREATED, "{}", taken.1);
    let same: bool = c
        .one("SELECT count(DISTINCT pickup_point) = 1 AND count(*) = 2 FROM orders")
        .await;
    assert!(same, "phone order and checkout store the same");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_point_that_is_gone_is_refused_when_it_is_chosen(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(SHOP, "bank_transfer").await;
    let gone = c.choose(&cart, "CZ99999-PLOCKER999").await;
    assert_eq!(code(&gone), (422, "pickup_point_gone"));
    assert_eq!(c.view(&cart).await["pickup_point"]["id"], SHOP);

    let order = c.phone_order("CZ99999-PLOCKER999", "bank_transfer");
    assert_eq!(code(&c.take(&order, "p").await), (422, "pickup_point_gone"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_point_that_goes_before_placing_stops_the_order(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(BOX, "bank_transfer").await;
    let order = c.phone_order(BOX, "bank_transfer");
    let (_, preview) = c.phone.preview(&order).await;
    let total = preview["checkout"]["totals"]["total"]["amount_minor"].as_i64();
    c.gls.closes(BOX);
    assert_eq!(code(&c.place(&cart, "k").await), (409, "pickup_point_gone"));
    let (status, refused, _) = c.phone.create(&order, total.unwrap(), "p").await;
    assert_eq!(code(&(status, refused)), (422, "pickup_point_gone"));
    assert_eq!(c.orders().await, 0);
    let again = c.choose(&cart, SHOP).await;
    assert_eq!(again.0, StatusCode::OK);
    assert_eq!(c.place(&cart, "k").await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_placement_does_not_ask_again(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(BOX, "bank_transfer").await;
    let view = c.view(&cart).await;
    let before = c.gls.asked();
    let first = c.place_view(&cart, "k", &view).await;
    assert_eq!(first.0, StatusCode::CREATED, "{}", first.1);
    assert_eq!(c.gls.asked(), before + 1);
    c.gls.closes(BOX);
    let again = c.place_view(&cart, "k", &view).await;
    assert_eq!(again.0, StatusCode::CREATED, "{}", again.1);
    assert_eq!(again.1["order_id"], first.1["order_id"]);
    assert_eq!(c.gls.asked(), before + 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_the_list_a_point_is_accepted_but_no_cash(db: PgPool) {
    let c = setup(db).await;
    c.gls.fails();
    let cart = c.cart(Some("+420 777 123 456")).await;
    let asked = format!("method_id={}&country=CZ&q=praha", c.point);
    let (status, _) = c.search(&cart, &asked).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let (status, view) = c.choose(&cart, SHOP).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["pickup_point"]["takes_cash"], false);
    let cash = c.pay(&cart, "cod").await;
    assert_eq!(code(&cash), (422, "cod_not_at_this_point"));
    c.pay(&cart, "bank_transfer").await;
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_outage_at_placing_keeps_what_was_known(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(SHOP, "cod").await;
    c.gls.fails();
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
    assert_eq!(c.stored().await["takes_cash"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_is_offered_only_where_the_point_takes_it(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(SHOP, "cod").await;
    let view = c.view(&cart).await;
    assert_eq!(payment(&view, "cod")["selectable"], true);
    assert_eq!(view["totals"]["payment_fee"]["amount_minor"], 3900);

    let (_, view) = c.choose(&cart, BOX).await;
    assert_eq!(view["payment_method"], Value::Null, "cash is dropped");
    assert_eq!(payment(&view, "cod")["selectable"], false);
    let cash = c.pay(&cart, "cod").await;
    assert_eq!(code(&cash), (422, "cod_not_at_this_point"));

    let order = c.phone_order(BOX, "cod");
    let refused = c.take(&order, "p").await;
    assert_eq!(code(&refused), (422, "cod_not_at_this_point"));
    let taken = c.take(&c.phone_order(SHOP, "cod"), "q").await;
    assert_eq!(taken.0, StatusCode::CREATED, "{}", taken.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_goes_by_the_country_of_the_chosen_point(db: PgPool) {
    let c = setup(db).await;
    c.delivers_to_slovakia_too().await;
    let mut slovak = chosen(SLOVAK_SHOP);
    slovak["country"] = json!("SK");
    let slovak = json!({"method_id": c.point, "pickup_point": slovak});
    let phone = Some("+420 777 123 456");

    let no_address = c.cart_without_address(phone).await;
    let czech_address = c.cart(phone).await;
    let mut cash = Vec::new();
    for cart in [&no_address, &czech_address] {
        let (status, view) = c.put(cart, "shipping", slovak.clone()).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["pickup_point"]["takes_cash"], true);
        cash.push(payment(&view, "cod")["selectable"].clone());
        let (status, answer) = c.pay(cart, "cod").await;
        cash.push(json!([status.as_u16(), answer["code"]]));
    }
    let refused = json!([422, "cod_not_at_this_point"]);
    let no = json!(false);
    let both = [no.clone(), refused.clone(), no, refused];
    assert_eq!(cash, both, "CZK in Slovakia");

    let (_, view) = c.choose(&no_address, SHOP).await;
    assert_eq!(payment(&view, "cod")["selectable"], true);
    assert_eq!(c.pay(&no_address, "cod").await.0, StatusCode::OK);
    let (_, view) = c.put(&no_address, "shipping", slovak).await;
    assert_eq!(view["payment_method"], Value::Null, "cash is dropped");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_address_abroad_takes_no_cash_from_the_chosen_point(db: PgPool) {
    let c = setup(db).await;
    c.delivers_to_slovakia_too().await;
    let cart = c.cart_without_address(Some("+420 777 123 456")).await;
    let abroad = json!({"billing": {"name": "Jana Nováková", "street": "Dlhá 12",
                        "city": "Bratislava", "postal_code": "811 01", "country": "SK"}});
    let (status, view) = c.put(&cart, "addresses", abroad).await;
    assert_eq!(status, StatusCode::OK, "{view}");

    let (_, view) = c.choose(&cart, SHOP).await;
    assert_eq!(payment(&view, "cod")["selectable"], true);
    let (status, view) = c.pay(&cart, "cod").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["totals"]["payment_fee"]["amount_minor"], 3900);
    let elsewhere = c.place(&cart, "k").await;
    assert_eq!(code(&elsewhere), (422, "pickup_point_country"));

    let view = c.lives_in_czechia(&cart).await;
    assert_eq!(view["payment_method"], "cod");
    assert_eq!(c.place(&cart, "k").await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_is_refused_at_placing_when_the_point_stopped_taking_it(db: PgPool) {
    let c = setup(db).await;
    let cart = c.ready(SHOP, "cod").await;
    c.gls.takes_no_cash(SHOP);
    let refused = c.place(&cart, "k").await;
    assert_eq!(code(&refused), (409, "cod_not_at_this_point"));
    assert_eq!(c.orders().await, 0);
    let view = c.view(&cart).await;
    assert_eq!(payment(&view, "cod")["selectable"], false);
    c.pay(&cart, "bank_transfer").await;
    assert_eq!(c.place(&cart, "k").await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_gls_point_needs_a_phone(db: PgPool) {
    let c = setup(db).await;
    let cart = c.cart(None).await;
    let (_, view) = c.choose(&cart, BOX).await;
    assert_eq!(view["missing"], json!(["phone", "payment_method"]));
    c.pay(&cart, "bank_transfer").await;
    assert_eq!(code(&c.place(&cart, "k").await), (422, "phone_required"));

    let contact = |phone: Value| json!({"email": "jana@example.test", "phone": phone});
    let (_, view) = c
        .put(&cart, "contact", contact(json!("+420 777 123 456")))
        .await;
    assert_eq!(view["missing"], json!([]));
    c.put(&cart, "contact", contact(Value::Null)).await;
    assert_eq!(code(&c.place(&cart, "k").await), (422, "phone_required"));

    let mut order = c.phone_order(BOX, "bank_transfer");
    order["contact"]["phone"] = Value::Null;
    let (_, preview) = c.phone.preview(&order).await;
    assert_eq!(preview["checkout"]["missing"], json!(["phone"]));
    assert_eq!(code(&c.take(&order, "p").await), (422, "phone_required"));
    order["addresses"]["billing"]["phone"] = json!("+420 777 123 456");
    let taken = c.take(&order, "q").await;
    assert_eq!(taken.0, StatusCode::CREATED, "{}", taken.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn packeta_stays_as_it_was(db: PgPool) {
    let mut c = setup(db).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let validate = move || async move {
        count.fetch_add(1, Ordering::SeqCst);
        axum::Json(json!({"isValid": true, "point": {"address": {"country": "cz"}}}))
    };
    let router = axum::Router::new().route("/validate", axum::routing::post(validate));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/validate", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut carriers = c.gls.carriers();
    carriers.packeta_validate_url = url;
    c.phone.s.carriers = Some(carriers);
    c.phone.s.checkout = Arc::new(commerce::checkout::Settings {
        packeta: Some(commerce::checkout::PacketaWidget {
            script_url: "http://widget.test/library.js".into(),
            api_key: "0123456789abcdef".into(),
        }),
        ..(*c.phone.s.checkout).clone()
    });
    let cart = c.cart(None).await;
    let point = json!({"id": "4321", "name": "Z-BOX", "street": "Dlouhá 1", "city": "Praha",
                       "zip": "110 00", "country": "CZ"});
    let mut sent = point.clone();
    sent["takes_cash"] = json!(false);
    let body = json!({"method_id": c.phone.pickup, "pickup_point": sent});
    let (status, view) = c.put(&cart, "shipping", body).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["missing"], json!(["payment_method"]));
    assert_eq!(c.pay(&cart, "cod").await.0, StatusCode::OK);
    let before = asked.load(Ordering::SeqCst);
    assert!(before >= 1);
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
    assert_eq!(asked.load(Ordering::SeqCst), before, "not asked at placing");
    assert_eq!(c.stored().await, point);
    assert_eq!(c.gls.asked(), 0);
}
