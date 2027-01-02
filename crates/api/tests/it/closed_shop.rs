//! A shop nobody pays for (SHOP-312): nothing that leads to a new order, everything that serves
//! an order that exists.

use axum::http::StatusCode;
use commerce::plans;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::checkout::{Ctx, setup};
use crate::common::*;

const CART: &str = "/storefront/v1/cart";
const PLACE: &str = "/storefront/v1/checkout/place-order";

async fn billed(db: PgPool) -> Ctx {
    plans::set_billing_on(true);
    setup(db).await
}

impl Ctx {
    async fn shop_cart(&self) -> String {
        let (status, _, res) = self.call(Call::post(CART, json!({}))).await;
        assert_eq!(status, StatusCode::CREATED);
        let token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        let (status, body, _) = self
            .checkout(&token, Call::post(&format!("{CART}/lines"), self.line()))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        token
    }

    fn line(&self) -> Value {
        json!({ "variant_id": self.shop.variants[0], "quantity": 1 })
    }

    async fn staff(&self, call: Call<'_>) -> (StatusCode, Value) {
        let owner = sign(&claims("owner"));
        let call = call.token(&owner).tenant(self.shop.tenant);
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn place(&self, cart: &str, view: &Value, key: &str) -> (StatusCode, Value) {
        let call = Call::post(PLACE, Self::place_body(view)).key(key);
        let (status, body, _) = self.checkout(cart, call).await;
        (status, body)
    }

    async fn close(&self) {
        testkit::closed(&self.runtime, self.shop.tenant).await;
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn resolved(&self) -> Value {
        let (status, body, _) = Call::get("/internal/v1/resolve?host=shop.localhost")
            .token(SERVICE_TOKEN)
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

const CARTS_AND_ORDERS: &str =
    "SELECT (SELECT count(*) FROM carts) + (SELECT count(*) FROM orders)";

#[sqlx::test(migrations = "../../migrations")]
async fn no_way_leads_to_a_new_order(db: PgPool) {
    let c = billed(db).await;
    let old_cart = c.shop_cart().await;
    let (_, link, _) = c
        .checkout(&old_cart, Call::post(&format!("{CART}/link"), json!({})))
        .await;
    let assistant = link["url"]
        .as_str()
        .unwrap()
        .split_once("token=")
        .unwrap()
        .1;
    let handed_over = c.shop_cart().await;
    let (_, handoff, _) = c
        .checkout(
            &handed_over,
            Call::post(&format!("{CART}/handoff"), json!({})),
        )
        .await;
    let open_checkout = c.checkout_cart().await;
    let view = c.fill(&open_checkout).await;
    let manual = json!({
        "market_id": c.shop.cz,
        "lines": [c.line()],
        "contact": {"email": "jana@example.test"},
        "payment": {"method": "cod"},
    });

    c.close().await;
    let before = c.count(CARTS_AND_ORDERS).await;
    let line = json!({ "quantity": 2 });
    let any = Uuid::now_v7();
    let of_cart = |rest: &str| format!("{CART}{rest}");
    let of_checkout = |rest: &str| format!("/storefront/v1/checkout{rest}");
    let (one_line, coupon) = (of_cart(&format!("/lines/{any}")), of_cart("/coupons/ANY"));
    let (lines, coupons, link) = (of_cart("/lines"), of_cart("/coupons"), of_cart("/link"));
    let (handoffs, start) = (of_cart("/handoff"), of_cart("/checkout"));
    let (contact, addresses) = (of_checkout("/contact"), of_checkout("/addresses"));
    let (shipping, payment) = (of_checkout("/shipping"), of_checkout("/payment"));
    let (checkout, checkout_coupon) = (of_checkout(""), of_checkout("/coupon"));
    let address = json!({"name": "Jana", "street": "Dlouhá 12", "city": "Praha",
                         "postal_code": "110 00", "country": "CZ"});
    let calls = [
        ("a new cart", None, Call::post(CART, json!({}))),
        ("an old cart", Some(&old_cart), Call::get(CART)),
        ("goods", Some(&old_cart), Call::post(&lines, c.line())),
        (
            "more of them",
            Some(&old_cart),
            Call::patch(&one_line, line),
        ),
        ("fewer of them", Some(&old_cart), Call::delete(&one_line)),
        (
            "a coupon",
            Some(&old_cart),
            Call::post(&coupons, json!({"code": "ANY"})),
        ),
        ("no coupon", Some(&old_cart), Call::delete(&coupon)),
        (
            "an assistant's link",
            Some(&old_cart),
            Call::post(&link, json!({})),
        ),
        (
            "going to checkout",
            Some(&old_cart),
            Call::post(&handoffs, json!({})),
        ),
        (
            "arriving there",
            None,
            Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": handoff["token"]}),
            ),
        ),
        (
            "opening an assistant's link",
            None,
            Call::post(
                "/storefront/v1/flows/restore-cart",
                json!({"token": assistant}),
            ),
        ),
        (
            "an open checkout",
            Some(&open_checkout),
            Call::get(&checkout),
        ),
        (
            "contact",
            Some(&open_checkout),
            Call::put(&contact, json!({"email": "jana@example.test"})),
        ),
        (
            "address",
            Some(&open_checkout),
            Call::put(&addresses, json!({"billing": address})),
        ),
        (
            "delivery",
            Some(&open_checkout),
            Call::put(&shipping, json!({"method_id": c.pickup})),
        ),
        (
            "payment",
            Some(&open_checkout),
            Call::put(&payment, json!({"method": "fake"})),
        ),
        (
            "a coupon in checkout",
            Some(&open_checkout),
            Call::put(&checkout_coupon, json!({"code": "ANY"})),
        ),
        (
            "the order",
            Some(&open_checkout),
            Call::post(PLACE, Ctx::place_body(&view)).key("late"),
        ),
    ];
    for (what, cart, call) in calls {
        let (status, body, _) = match cart {
            Some(cart) => c.checkout(cart, call).await,
            None => c.call(call).await,
        };
        let expected = (StatusCode::CONFLICT, &json!("shop_closed"));
        assert_eq!((status, &body["code"]), expected, "{what}: {body}");
    }
    let started = Call::post(&start, json!({}));
    let (status, _, _) = c.checkout(&old_cart, started).await;
    assert_eq!(status, StatusCode::CONFLICT, "same-origin start");

    let created = json!({"order": manual, "total_minor": 1, "currency": "CZK"});
    for call in [
        Call::post("/admin/v1/orders/preview", manual.clone()),
        Call::post("/admin/v1/orders", created).key("by-phone"),
    ] {
        let (status, body) = c.staff(call).await;
        let expected = (StatusCode::CONFLICT, &json!("shop_closed"));
        assert_eq!((status, &body["code"]), expected, "by staff: {body}");
    }
    assert_eq!(c.count(CARTS_AND_ORDERS).await, before, "nothing was made");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_that_exists_is_served_to_its_end(db: PgPool) {
    let c = billed(db).await;
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    let (status, placed) = c.place(&cart, &view, "in-time").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let attempt = placed["payment"]["attempt_id"].as_str().unwrap();
    let page = placed["confirmation_url"].as_str().unwrap();
    let token = page.rsplit_once("/o/").unwrap().1;

    c.close().await;
    let (status, again) = c.place(&cart, &view, "in-time").await;
    assert_eq!(status, StatusCode::CREATED, "the same click twice: {again}");
    assert_eq!(again["order_id"], placed["order_id"]);
    assert_eq!(c.order(token).await["status"], "pending");
    let id = placed["order_id"].as_str().unwrap();
    let one_more = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 1}]});
    let edit = format!("/admin/v1/orders/{id}/edits/preview");
    let (status, body) = c.staff(Call::post(&edit, one_more)).await;
    assert_eq!(status, StatusCode::OK, "goods added by staff: {body}");
    let (status, page) = c.fake_pay(&cart, attempt, "succeeded").await;
    assert_eq!(status, StatusCode::OK, "a payment that comes late: {page}");
    let order = c.order(token).await;
    assert_eq!(order["payment"]["status"], "paid");
    assert_eq!(order["status"], "confirmed");

    for (what, call) in [
        ("the orders", Call::get("/admin/v1/orders")),
        ("the order", Call::get(&format!("/admin/v1/orders/{id}"))),
        ("the products", Call::get("/admin/v1/products")),
        ("the plan", Call::get("/admin/v1/plan")),
        ("billing", Call::get("/admin/v1/billing")),
    ] {
        let (status, body) = c.staff(call).await;
        assert_ne!(body["code"], "shop_closed", "{what}");
        assert_eq!(status, StatusCode::OK, "{what}: {body}");
    }
    let (status, _, _) = c.call(Call::get("/storefront/v1/files/robots.txt")).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_shop_goes_on_where_the_customer_stopped(db: PgPool) {
    let c = billed(db).await;
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    c.close().await;
    let (status, _) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CONFLICT);

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_edge_learns_the_moment_and_then_what_to_say(db: PgPool) {
    let c = billed(db).await;
    let managed = c.resolved().await;
    assert_eq!(managed["closes_at"], Value::Null);
    assert_eq!(managed["closed"], Value::Null);

    testkit::on_trial(&c.runtime, c.shop.tenant).await;
    let trial = c.resolved().await;
    let closes_at: chrono::DateTime<chrono::Utc> =
        trial["closes_at"].as_str().unwrap().parse().unwrap();
    assert_eq!((closes_at - chrono::Utc::now()).num_days(), 43);
    assert_eq!(trial["closed"], Value::Null);

    let (status, body) = c
        .staff(Call::put(
            "/admin/v1/legal-entity",
            json!({"company_name": "Demo s.r.o.", "company_id": "12345678", "street": "Dlouhá 1",
                   "city": "Praha", "postal_code": "110 00", "country": "CZ",
                   "email": "obchod@example.test"}),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for (legal_type, page_status, slug) in [
        ("privacy", "published", "soukromi"),
        ("terms", "published", "podminky"),
        ("cookies", "draft", "cookies"),
    ] {
        let page = json!({"kind": "legal", "legal_type": legal_type, "status": page_status,
            "translations": [{"locale": "cs", "title": slug, "slug": slug}]});
        let (status, body) = c.staff(Call::post("/admin/v1/pages", page)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    c.close().await;
    let closed = c.resolved().await["closed"].clone();
    assert!(closed["name"].is_string(), "{closed}");
    assert_eq!(closed["seller"]["company_name"], "Demo s.r.o.");
    assert_eq!(
        closed["legal_pages"],
        json!([{"legal_type": "terms", "locale": "cs", "slug": "podminky", "title": "podminky"},
               {"legal_type": "privacy", "locale": "cs", "slug": "soukromi", "title": "soukromi"}])
    );

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let open = c.resolved().await;
    assert_eq!(
        (&open["closes_at"], &open["closed"]),
        (&Value::Null, &Value::Null)
    );
}
