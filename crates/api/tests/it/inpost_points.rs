use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::inpost::{Ctx, Next, code};

const LOCKER: &str = "WAW901M";

fn point(name: &str, post_code: &str, more: Value) -> Value {
    let mut point = json!({
        "name": name, "status": "Operating", "location_description": "Przy sklepie Wzorcowym",
        "opening_hours": "24/7", "functions": ["parcel", "parcel_collect", "parcel_send"],
        "address": {"line1": "Wzorcowa 87A", "line2": format!("{post_code} Warszawa")},
        "address_details": {"city": "Warszawa", "post_code": post_code, "street": "Wzorcowa",
                            "building_number": "87A"},
        "partner_id": 0, "payment_available": true, "physical_type_mapped": "004"});
    let more = more.as_object().unwrap().clone();
    point.as_object_mut().unwrap().extend(more);
    point
}

fn shop() -> Value {
    json!({"partner_id": 33, "payment_available": false, "location_description": null,
           "opening_hours": "PN-PT 10-18 SB 10-14"})
}

struct Points {
    c: Ctx,
    method: Value,
}

impl Points {
    async fn ready(db: PgPool) -> Self {
        let (c, _, _) = Ctx::ready(db).await;
        c.inpost.lock().unwrap().points = vec![
            point(LOCKER, "00-718", json!({})),
            point(
                "WAW902APP",
                "00-728",
                json!({"physical_type_mapped": "006", "opening_hours": "po umówieniu"}),
            ),
            point("POP-WAW902", "00-732", shop()),
            point("WAW903M", "00-732", json!({"status": "NonOperating"})),
            point(
                "POP-WAW904",
                "00-732",
                json!({"functions": ["parcel_send"]}),
            ),
        ];
        let method = json!({"market_id": c.phone.shop.cz, "carrier": "inpost_point",
                            "name_i18n": {"cs": "Paczkomat"}, "price_minor": 7900,
                            "cod_allowed": true});
        let made = c.ok(Call::post("/admin/v1/shipping-methods", method).key("points"));
        let method = made.await["id"].clone();
        Self { c, method }
    }

    async fn cart(&self, phone: Value) -> String {
        let cart = self.c.checkout_cart().await;
        let contact = json!({"email": "jan@example.test", "phone": phone});
        self.c.step(&cart, "contact", contact).await;
        let addresses = self.c.order().await["addresses"].clone();
        self.c.step(&cart, "addresses", addresses).await;
        cart
    }

    async fn search(&self, cart: &str, q: &str) -> (StatusCode, Value) {
        let method = self.method.as_str().unwrap();
        let q: String = q.bytes().map(|b| format!("%{b:02X}")).collect();
        let path =
            format!("/storefront/v1/checkout/pickup-points?method_id={method}&country=PL&q={q}");
        let (status, body, _) = self.c.shopper(cart, Call::get(&path)).await;
        (status, body)
    }

    async fn found(&self, cart: &str, q: &str) -> Vec<Value> {
        let (status, body) = self.search(cart, q).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["points"].as_array().unwrap().clone()
    }

    async fn choose(&self, cart: &str, id: &str) -> (StatusCode, Value) {
        let point = json!({"id": id, "name": "typed by the browser", "street": "x", "city": "x",
                           "zip": "00-000", "country": "PL"});
        let body = json!({"method_id": self.method, "pickup_point": point});
        self.c.step(cart, "shipping", body).await
    }

    fn asked(&self) -> Vec<String> {
        let inpost = self.c.inpost.lock().unwrap();
        let points = inpost.calls.iter().filter(|(o, _)| *o == "points");
        points
            .map(|(_, q)| q.as_str().unwrap().to_owned())
            .collect()
    }

    fn change(&self, name: &str, key: &str, value: Value) {
        let mut inpost = self.c.inpost.lock().unwrap();
        let point = inpost.points.iter_mut().find(|p| p["name"] == name);
        point.unwrap()[key] = value;
    }

    fn sent(&self) -> Value {
        let inpost = self.c.inpost.lock().unwrap();
        let mut calls = inpost.calls.iter();
        calls.rfind(|(o, _)| *o == "create").unwrap().1.clone()
    }

    async fn phone_order(&self, id: &str) -> Value {
        let mut order = self.c.order().await;
        let point = json!({"id": id, "name": "x", "street": "x", "city": "x", "zip": "00-000",
                           "country": "PL"});
        order["shipping"] = json!({"method_id": self.method, "pickup_point": point});
        order
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopper_finds_a_point_and_the_label_goes_to_it(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(Value::Null).await;
    let found = p.found(&cart, "00-718").await;
    let seen: Vec<_> = found
        .iter()
        .map(|p| (&p["id"], &p["kind"], &p["takes_cash"], &p["needs_app"]))
        .collect();
    assert_eq!(
        json!(seen),
        json!([
            [LOCKER, "box", true, false],
            ["WAW902APP", "box", true, true],
            ["POP-WAW902", "shop", false, false]
        ])
    );
    assert_eq!(
        found[0]["name"],
        "Paczkomat WAW901M, Przy sklepie Wzorcowym"
    );
    assert_eq!(
        found[0]["hours"],
        json!([{"first_day": 1, "last_day": 7, "times": [{"from": "00:00", "to": "24:00"}]}])
    );
    assert_eq!(found[1]["hours"], json!([]));
    assert_eq!(
        found[2]["hours"],
        json!([{"first_day": 1, "last_day": 5, "times": [{"from": "10:00", "to": "18:00"}]},
               {"first_day": 6, "last_day": 6, "times": [{"from": "10:00", "to": "14:00"}]}])
    );

    let (_, view) = p.choose(&cart, LOCKER).await;
    assert_eq!(view["missing"], json!(["phone", "payment_method"]));
    assert_eq!(view["pickup_point"]["name"], found[0]["name"]);
    let contact = json!({"email": "jan@example.test", "phone": "+48 888 000 000"});
    p.c.step(&cart, "contact", contact).await;
    let (_, view) = p.c.step(&cart, "payment", json!({"method": "cod"})).await;
    let placed = p.c.shopper_places(&cart, &view, "point").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);

    let orders = p.c.ok(Call::get("/admin/v1/orders")).await;
    let id = orders["items"][0]["id"].as_str().unwrap().to_owned();
    let path = format!("/admin/v1/orders/{id}/shipment");
    let label =
        p.c.admin(Call::post(&path, json!({"parcel_size": "C"})))
            .await;
    assert_eq!(label.0, StatusCode::CREATED, "{}", label.1);
    let sent = p.sent();
    assert_eq!(sent["service"], "inpost_locker_standard");
    assert_eq!(sent["custom_attributes"], json!({"target_point": LOCKER}));
    assert_eq!(sent["parcels"], json!([{"id": "1", "template": "large"}]));
    assert_eq!(sent["receiver"]["address"], Value::Null);
    assert_eq!(sent["receiver"]["email"], "jan@example.test");
    assert_eq!(sent["receiver"]["phone"], "888000000");
    let total = orders["items"][0]["total"]["amount_minor"]
        .as_f64()
        .unwrap();
    let cash = json!({"amount": total / 100.0, "currency": "PLN"});
    assert_eq!((&sent["cod"], &sent["insurance"]), (&cash, &cash));
    p.c.track(&id, "ready_to_pickup").await;
    let order = p.c.track(&id, "delivered").await;
    assert_eq!(order["order"]["fulfillment_status"], "delivered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_postcode_a_code_and_a_town_are_asked_for_once_each(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(Value::Null).await;
    for q in [
        "00718",
        "00-718",
        "pop-waw902",
        "zielona góra",
        "zielona góra",
        "Kostrzyn nad Odrą",
        "kostrzyn nad odrą",
        "bielsko-biała",
    ] {
        p.found(&cart, q).await;
    }
    let near = "type=parcel_locker&relative_post_code=00-718\
                &sort_by=distance_to_relative_point&max_distance=50000&limit=20&per_page=20";
    let towns = [
        "Zielona+G%C3%B3ra",
        "Kostrzyn+nad+Odr%C4%85",
        "Bielsko-Bia%C5%82a",
    ];
    let towns = towns.map(|town| format!("type=parcel_locker&city={town}&per_page=20"));
    let asked = p.asked();
    assert_eq!(asked[..2], [near, "name=POP-WAW902"]);
    assert_eq!(asked[2..], towns);
    let nearby = p.search(&cart, "00-719").await.1;
    assert_eq!(
        (&nearby["nearby"], &nearby["total"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(code(&p.search(&cart, "x").await), (422, "invalid_search"));
    assert_eq!(p.asked().len(), 6);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_is_taken_only_where_a_point_takes_payment(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(json!("+48 888 000 000")).await;
    p.choose(&cart, LOCKER).await;
    let cash = json!({"method": "cod"});
    assert_eq!(
        p.c.step(&cart, "payment", cash.clone()).await.0,
        StatusCode::OK
    );
    let (_, view) = p.choose(&cart, "POP-WAW902").await;
    assert_eq!(view["payment_method"], Value::Null);
    let refused = p.c.step(&cart, "payment", cash).await;
    assert_eq!(code(&refused), (422, "cod_not_at_this_point"));
    let order = p.phone_order("POP-WAW902").await;
    let refused = p.c.phone.preview(&order).await;
    assert_eq!(code(&refused), (422, "cod_not_at_this_point"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_point_that_stopped_taking_payment_gets_only_a_paid_parcel(db: PgPool) {
    let p = Points::ready(db).await;
    let (status, body) = p.c.place(&p.phone_order(LOCKER).await, "phone").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["order_id"].as_str().unwrap();
    let path = format!("/admin/v1/orders/{id}/shipment");
    p.change(LOCKER, "payment_available", json!(false));
    let refused = p.c.label(&path).await;
    assert_eq!(code(&refused), (422, "point_takes_no_payment"));
    assert!(refused.1["field"].as_str().unwrap().contains(LOCKER));
    assert_eq!(p.c.calls("create"), 0);

    p.c.run("UPDATE orders SET payment_status = 'paid'").await;
    p.c.next("create", Next::Refused("carrier_unavailable"));
    let refused = p.c.label(&path).await;
    assert_eq!(code(&refused), (422, "points_not_allowed"));
    let made = p.c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(p.sent()["cod"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_closed_point_is_refused_before_the_order_and_before_the_label(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(json!("+48 888 000 000")).await;
    for gone in ["WAW903M", "POP-WAW904", "NOWHERE1"] {
        let refused = p.choose(&cart, gone).await;
        assert_eq!(code(&refused), (422, "pickup_point_gone"), "{gone}");
    }
    p.choose(&cart, LOCKER).await;
    let (_, view) = p.c.step(&cart, "payment", json!({"method": "cod"})).await;
    p.change(LOCKER, "status", json!("NonOperating"));
    let refused = p.c.shopper_places(&cart, &view, "closed").await;
    assert_eq!(code(&refused), (409, "pickup_point_gone"));

    p.change(LOCKER, "status", json!("Operating"));
    let (status, body) = p.c.place(&p.phone_order(LOCKER).await, "phone").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["order_id"].as_str().unwrap();
    let path = format!("/admin/v1/orders/{id}/shipment");
    p.change(LOCKER, "status", json!("NonOperating"));
    let refused = p.c.label(&path).await;
    assert_eq!(code(&refused), (422, "pickup_point_closed"));
    assert!(refused.1["field"].as_str().unwrap().contains(LOCKER));
    assert_eq!(p.c.calls("create"), 0);
    p.change(LOCKER, "status", json!("Operating"));
    p.c.run("UPDATE variants SET weight_g = 26000").await;
    let refused = p.c.label(&path).await;
    assert_eq!(code(&refused), (422, "parcel_too_heavy"));
    assert_eq!(refused.1["field"], "25 kg");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_while_its_point_is_checked_never_reaches_inpost(db: PgPool) {
    let p = Points::ready(db).await;
    let (status, body) = p.c.place(&p.phone_order(LOCKER).await, "phone").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["order_id"].as_str().unwrap();
    let path = format!("/admin/v1/orders/{id}/shipment");
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let asked = p.c.calls("points");
    p.c.next("points", Next::Held(gate.clone()));
    let cancel = async {
        p.c.until_called("points", asked + 1).await;
        let cancelled = p.c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(p.c.label(&path), cancel);
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert_eq!(code(&made), (409, "label_cancelled"));
    assert_eq!(p.c.calls("create"), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_silent_inpost_sells_only_a_point_somebody_has_seen(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(json!("+48 888 000 000")).await;
    p.c.next("points", Next::RequestLost);
    let failed = p.search(&cart, "00-718").await;
    assert_eq!(failed.0, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!failed.1.to_string().contains("good-token"));
    p.c.next("points", Next::RequestLost);
    let unseen = p.choose(&cart, LOCKER).await;
    assert_eq!(unseen.0, StatusCode::SERVICE_UNAVAILABLE, "{}", unseen.1);

    p.found(&cart, "00-718").await;
    p.c.next("points", Next::RequestLost);
    let (status, view) = p.choose(&cart, LOCKER).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["pickup_point"]["takes_cash"], true);
    let (_, view) = p.c.step(&cart, "payment", json!({"method": "cod"})).await;
    p.c.next("points", Next::RequestLost);
    let placed = p.c.shopper_places(&cart, &view, "silent").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_silent_inpost_does_not_hold_up_the_label_to_a_point(db: PgPool) {
    let p = Points::ready(db).await;
    let (status, body) = p.c.place(&p.phone_order(LOCKER).await, "phone").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["order_id"].as_str().unwrap();
    let asked = p.asked().len();
    p.c.next("points", Next::RequestLost);
    let path = format!("/admin/v1/orders/{id}/shipment");
    let made = p.c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(p.asked().len(), asked + 1);
    assert_eq!(p.sent()["custom_attributes"]["target_point"], LOCKER);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_without_its_account_offers_no_search(db: PgPool) {
    let p = Points::ready(db).await;
    let cart = p.cart(Value::Null).await;
    p.found(&cart, "00-718").await;
    let account = "/admin/v1/modules/inpost/account";
    p.c.ok(Call::delete(account)).await;
    let refused = p.search(&cart, "00-718").await;
    assert_eq!(code(&refused), (422, "unknown_shipping_method"));
    assert_eq!(p.asked().len(), 1);
}
