//! Checkout, orders, the fake gateway and the checkout admin through the HTTP API (as the
//! edge calls it): place-order idempotency, the order capability, payment failure → retry →
//! success, signed fake events, customer orders, admin roles and fresh-auth rules.

use std::time::Duration;

use axum::http::StatusCode;
use chrono::Utc;
use commerce::money::Currency;
use commerce::payments::{FakeEvent, FakeGateway, MethodKind, Outcome, PaymentMethodInput};
use commerce::pricing::cart::CouponDiscount;
use commerce::promotions::coupons::{self, CouponInput};
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

pub struct Ctx {
    pub s: api::AppState,
    pub shop: Shop,
    other: Shop,
    pub runtime: PgPool,
    pub pickup: Uuid,
    _jwks: Jwks,
}

pub async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    let s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let pickup = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PacketaPickup,
            name_i18n: [("cs".to_owned(), "Zásilkovna".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 7900,
            free_over_minor: Some(150_000),
            weight_tiers: vec![],
            cod_allowed: true,
            cod_fee_minor: 3900,
            active: true,
            position: 0,
            delivery_days: None,
            counter_recording_confirmed: false,
        },
    )
    .await
    .unwrap()
    .id;
    commerce::payments::configure(
        &mut tx,
        "t",
        &s.checkout.payments,
        shop.cz,
        MethodKind::Fake,
        &PaymentMethodInput {
            enabled: Some(true),
            position: Some(0),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
    testkit::staff(&runtime, shop.tenant, "employee", "staff").await;
    Ctx {
        s,
        shop,
        other,
        runtime,
        pickup,
        _jwks: jwks,
    }
}

fn sf<'a>(call: Call<'a>, shop: &Shop) -> Call<'a> {
    call.header("x-storefront-token", shop.token.clone())
        .header("x-market", shop.cz.to_string())
        .header("x-shop-origin", shop.origin.as_str())
        .header("x-client-ip", "203.0.113.7")
}

impl Ctx {
    pub async fn call(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        sf(call, &self.shop).send(&self.s).await
    }

    /// A cart with one unit, handed off to the checkout origin; returns the checkout capability.
    pub async fn checkout_cart(&self) -> String {
        let (status, _, res) = self
            .call(Call::post("/storefront/v1/cart", json!({})))
            .await;
        assert_eq!(status, StatusCode::CREATED);
        let shop_token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        let (status, body, _) = self
            .call(
                Call::post(
                    "/storefront/v1/cart/lines",
                    json!({"variant_id": self.shop.variants[0], "quantity": 1}),
                )
                .header("x-cart-token", shop_token.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body, _) = self
            .call(
                Call::post("/storefront/v1/cart/handoff", json!({}))
                    .header("x-cart-token", shop_token),
            )
            .await;
        let (_, body, _) = self
            .call(Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": body["token"]}),
            ))
            .await;
        body["cart_token"].as_str().unwrap().to_owned()
    }

    pub async fn checkout(
        &self,
        cart: &str,
        call: Call<'_>,
    ) -> (StatusCode, Value, axum::response::Response) {
        self.call(call.header("x-cart-token", cart.to_owned()))
            .await
    }

    /// Fills every checkout step; returns the view.
    pub async fn fill(&self, cart: &str) -> Value {
        let steps = [
            Call::put(
                "/storefront/v1/checkout/contact",
                json!({"email": "jana@example.test", "phone": "+420 777 123 456"}),
            ),
            Call::put(
                "/storefront/v1/checkout/addresses",
                json!({"billing": {"name": "Jana Nováková", "street": "Dlouhá 12", "city": "Praha",
                                   "postal_code": "110 00", "country": "CZ"}}),
            ),
            Call::put(
                "/storefront/v1/checkout/shipping",
                json!({"method_id": self.pickup, "pickup_point": {"id": "4321", "name": "Z-BOX",
                       "street": "Dlouhá 1", "city": "Praha", "zip": "110 00", "country": "cz"}}),
            ),
            Call::put("/storefront/v1/checkout/payment", json!({"method": "fake"})),
        ];
        let mut view = Value::Null;
        for step in steps {
            let (status, body, _) = self.checkout(cart, step).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            view = body;
        }
        view
    }

    pub fn place_body(view: &Value) -> Value {
        json!({
            "version": view["cart"]["version"],
            "total_minor": view["totals"]["total"]["amount_minor"],
            "accept_terms": true,
            "accept_withdrawal": true,
        })
    }

    pub async fn order(&self, token: &str) -> Value {
        let (status, body, _) = self
            .call(Call::get(&format!("/storefront/v1/orders/{token}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// The fake provider page's button, from the browser that placed the order.
    pub async fn fake_pay(&self, cart: &str, attempt: &str, outcome: &str) -> (StatusCode, Value) {
        let (s, b, _) = self
            .checkout(
                cart,
                Call::post(
                    &format!("/storefront/v1/checkout/fake-pay/{attempt}"),
                    json!({"outcome": outcome}),
                ),
            )
            .await;
        (s, b)
    }
}

fn token_of(url: &Value) -> String {
    url.as_str().unwrap().trim_start_matches("/o/").to_owned()
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_calls_need_the_shop_origin(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let call = || {
        Call::get("/storefront/v1/checkout")
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", c.shop.cz.to_string())
            .header("x-cart-token", cart.clone())
    };
    let (status, body, _) = call().send(&c.s).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("shop_origin_required"))
    );
    let (status, body, _) = call()
        .header("x-shop-origin", "https://checkout.example/start")
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_shop_origin"))
    );
    let (status, body, _) = c
        .checkout(&cart, Call::get("/storefront/v1/checkout"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn guest_checkout_pays_after_a_failed_attempt(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;

    let (status, view, res) = c
        .checkout(&cart, Call::get("/storefront/v1/checkout"))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(
        view["missing"],
        json!([
            "email",
            "billing_address",
            "shipping_method",
            "payment_method"
        ])
    );
    assert_eq!(view["ship_to_countries"], json!(["CZ"]));
    assert_eq!(view["shipping_methods"][0]["price"]["amount_minor"], 7900);
    assert_eq!(
        view["payment_methods"],
        json!([{"kind": "fake", "name": "Testovací platba", "ways": null,
                "fee": view["payment_methods"][0]["fee"], "selectable": true}])
    );
    // The shop capability is not a checkout capability.
    let (status, _, _) = c.call(Call::get("/storefront/v1/checkout")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let view = c.fill(&cart).await;
    assert_eq!(view["missing"], json!([]));
    assert_eq!(view["pickup_point"]["country"], "CZ");
    assert_eq!(view["totals"]["total"]["amount_minor"], 12_900 + 7900);
    let mut body = Ctx::place_body(&view);
    body["notes"] = json!("Zvonit dvakrát");

    let (status, problem, _) = c
        .checkout(
            &cart,
            Call::post("/storefront/v1/checkout/place-order", body.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(problem["code"], "idempotency_key_required");

    let (status, placed, res) = c
        .checkout(
            &cart,
            Call::post("/storefront/v1/checkout/place-order", body.clone()).key("k-1"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    assert!(res.headers().get("idempotent-replayed").is_none());
    assert!(
        res.headers().get("x-cart-token").is_none(),
        "an isolated placement with a note keeps its capability"
    );
    let attempt = placed["payment"]["attempt_id"].as_str().unwrap().to_owned();
    let token = token_of(&placed["confirmation_url"]);
    assert_eq!(
        placed["payment"]["action"],
        json!({"type": "redirect", "url": format!("/_p/fake-pay/{attempt}?return=/o/{token}")})
    );

    // A lost response: the retry answers the same order with a fresh token.
    let (status, again, res) = c
        .checkout(
            &cart,
            Call::post("/storefront/v1/checkout/place-order", body.clone()).key("k-1"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(res.headers()["idempotent-replayed"], "true");
    assert_eq!(again["order_id"], placed["order_id"]);
    assert_ne!(again["confirmation_url"], placed["confirmation_url"]);
    // Another tab: one order per cart.
    let (status, problem, _) = c
        .checkout(
            &cart,
            Call::post("/storefront/v1/checkout/place-order", body).key("k-2"),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(problem["code"], "order_already_placed");

    let order = c.order(&token).await;
    assert_eq!(order["status"], "pending");
    assert_eq!(order["payment"]["status"], "unpaid");
    assert_eq!(order["shipping"]["pickup_point"]["id"], "4321");

    // The fake provider page: fail, then retry with a new attempt and succeed.
    // Another browser holding only the order token cannot pay (A4: read-only).
    let (status, problem, _) = c
        .call(Call::post(
            &format!("/storefront/v1/checkout/fake-pay/{attempt}"),
            json!({"outcome": "succeeded"}),
        ))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(problem["code"], "payment_not_allowed");
    let (status, page) = c.fake_pay(&cart, &attempt, "failed").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["status"], "failed");
    // The order token alone is read-only (A4): paying needs the placing browser's cart
    // capability (or the customer's session).
    let (status, payment, _) = c
        .call(Call::get(&format!("/storefront/v1/orders/{token}/payment")))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(payment["status"], "failed");
    assert_eq!(
        (payment["can_retry"].clone(), payment["can_pay"].clone()),
        (json!(false), json!(false))
    );
    let retry_path = format!("/storefront/v1/orders/{token}/payment-attempts");
    let (status, problem, _) = c.call(Call::post(&retry_path, json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(problem["code"], "payment_not_allowed");
    let (_, payment, _) = c
        .checkout(
            &cart,
            Call::get(&format!("/storefront/v1/orders/{token}/payment")),
        )
        .await;
    assert_eq!(payment["can_retry"], true);
    let (status, retry, _) = c.checkout(&cart, Call::post(&retry_path, json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{retry}");
    let second = retry["attempt_id"].as_str().unwrap().to_owned();
    assert_ne!(second, attempt);
    // Init is idempotent and bound to the order.
    let (status, init, _) = c
        .checkout(
            &cart,
            Call::post(
                &format!("/storefront/v1/orders/{token}/payment-attempts/{second}/init"),
                json!({}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(init["action"], retry["action"]);
    let (status, _, _) = c
        .checkout(
            &cart,
            Call::post(
                &format!("/storefront/v1/orders/{token}/payment-attempts/{attempt}/init"),
                json!({}),
            ),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "the first attempt is finished"
    );

    let (status, page) = c.fake_pay(&cart, &second, "succeeded").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["status"], "succeeded");
    let order = c.order(&token).await;
    assert_eq!(order["status"], "confirmed");
    assert_eq!(order["payment"]["status"], "paid");
    assert_eq!(order["payment"]["can_retry"], false);

    // The order capability works only in its own shop.
    let (status, _, _) = sf(
        Call::get(&format!("/storefront/v1/orders/{token}")),
        &c.other,
    )
    .header("x-market", c.other.cz.to_string())
    .send(&c.s)
    .await;
    assert!(status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN);
    let (status, _, _) = c
        .call(Call::get(&format!(
            "/storefront/v1/orders/{}",
            "0".repeat(64)
        )))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn fake_events_must_be_signed_and_match_the_attempt(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    let (_, placed, _) = c
        .checkout(
            &cart,
            Call::post(
                "/storefront/v1/checkout/place-order",
                Ctx::place_body(&view),
            )
            .key("k"),
        )
        .await;
    let attempt: Uuid = placed["payment"]["attempt_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let event = |amount: i64| FakeEvent {
        id: Uuid::now_v7(),
        tenant_id: c.shop.tenant,
        attempt_id: attempt,
        outcome: Outcome::Succeeded,
        amount_minor: amount,
        currency: "CZK".into(),
    };
    let gateway = FakeGateway::new(FAKE_SECRET.as_bytes().to_vec());
    let post = async |e: &FakeEvent, signature: String| {
        Call::post("/webhooks/fake", serde_json::to_value(e).unwrap())
            .header("x-fake-signature", signature)
            .send(&c.s)
            .await
    };
    let good = event(12_900 + 7900);
    // `Call` sends the JSON value re-serialized; sign exactly those bytes.
    let bytes = |e: &FakeEvent| serde_json::to_value(e).unwrap().to_string().into_bytes();
    let raw = bytes(&good);
    let wrong_key = FakeGateway::new(b"not-the-secret".to_vec())
        .sign(&raw, Utc::now())
        .unwrap();
    let (status, body, _) = post(&good, wrong_key).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "invalid_signature");
    let stale = gateway
        .sign(&raw, Utc::now() - chrono::Duration::minutes(10))
        .unwrap();
    assert_eq!(post(&good, stale).await.0, StatusCode::UNAUTHORIZED);
    let cheap = event(1);
    let raw_cheap = bytes(&cheap);
    let (status, body, _) = post(&cheap, gateway.sign(&raw_cheap, Utc::now()).unwrap()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "event_mismatch");
    let signature = gateway.sign(&raw, Utc::now()).unwrap();
    assert_eq!(
        post(&good, signature.clone()).await.0,
        StatusCode::NO_CONTENT
    );
    // A repeated delivery is a no-op.
    assert_eq!(post(&good, signature).await.0, StatusCode::NO_CONTENT);
    let order = c.order(&token_of(&placed["confirmation_url"])).await;
    assert_eq!(order["payment"]["status"], "paid");

    // Without PAYMENTS_FAKE the gateway does not exist.
    let off = api::AppState {
        checkout: Default::default(),
        ..c.s.clone()
    };
    let (status, _, _) = sf(
        Call::get(&format!("/storefront/v1/checkout/fake-pay/{attempt}")),
        &c.shop,
    )
    .send(&off)
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

const SHOPPER_LINE: [&str; 11] = [
    "discount",
    "id",
    "name",
    "options_label",
    "quantity",
    "sku",
    "tax",
    "tax_rate",
    "total",
    "unit_price",
    "variant_id",
];

fn keys(object: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = object
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

async fn session(c: &Ctx, email: &str) -> String {
    let (status, _, _) = c
        .call(Call::post(
            "/storefront/v1/customer/magic-link",
            json!({"email": email}),
        ))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let text: String = sqlx::query_scalar(
        "SELECT body_text FROM email_messages WHERE template = 'magic_link' AND to_email = $1
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(email)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let start = text.find("token=").unwrap() + "token=".len();
    let (_, _, res) = c
        .call(Call::post(
            "/storefront/v1/customer/magic-link/consume",
            json!({"token": &text[start..start + 64]}),
        ))
        .await;
    res.headers()["x-session-token"]
        .to_str()
        .unwrap()
        .to_owned()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shoppers_order_list_reads_only_their_orders(db: PgPool) {
    let mut c = setup(db.clone()).await;
    let jana = session(&c, "jana@example.test").await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO customers (tenant_id, email, locale)
         SELECT '{tenant}', 'zakaznik' || n || '@example.test', 'cs' FROM generate_series(1, 1000) n;
         CREATE TEMP TABLE bought ON COMMIT DROP AS
         SELECT platform.uuid_v7() AS id, row_number() OVER () AS number, id AS customer_id, email
         FROM customers, generate_series(1, 3);
         INSERT INTO carts (id, tenant_id, market_id, locale, currency, status)
         SELECT id, '{tenant}', '{cz}', 'cs', 'CZK', 'converted' FROM bought;
         INSERT INTO orders (id, tenant_id, number, market_id, cart_id, customer_id, email, locale,
             currency, status, payment_status, fulfillment_status, ship_to_country, vat_payer,
             subtotal_minor, discount_minor, shipping_minor, payment_fee_minor, tax_minor,
             rounding_minor, total_minor, vat_recap, shipping_method_snapshot, payment_method)
         SELECT id, '{tenant}', number, '{cz}', id, customer_id, email, 'cs', 'CZK', 'delivered',
             'paid', 'delivered', 'CZ', true, 100, 0, 0, 0, 0, 0, 100, '[]', '{{\"carrier\": \"personal_pickup\"}}', 'fake'
         FROM bought",
        tenant = c.shop.tenant,
        cz = c.shop.cz,
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("ANALYZE orders").execute(&db).await.unwrap();
    let one = testkit::runtime_pool(&db, 1).await;
    sqlx::query("SET plan_cache_mode = force_generic_plan")
        .execute(&one)
        .await
        .unwrap();
    c.s.db = one.clone();
    let orders_read = async || {
        sqlx::query("SELECT pg_stat_force_next_flush()")
            .execute(&one)
            .await
            .unwrap();
        sqlx::query_scalar::<_, i64>(
            "SELECT seq_tup_read + coalesce(idx_tup_fetch, 0) FROM pg_stat_user_tables
             WHERE relname = 'orders'",
        )
        .fetch_one(&db)
        .await
        .unwrap()
    };
    let before = orders_read().await;
    let (status, list, _) = c
        .call(Call::get("/storefront/v1/customer/orders").header("x-customer-session", jana))
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let items = list["items"].as_array().unwrap();
    assert!(items.iter().all(|o| o["email"] == "jana@example.test"));
    assert!(items.iter().all(|o| o["carrier"] == "personal_pickup"));
    assert_eq!(items.len(), 3);
    assert!(items[0]["id"].as_str() > items[1]["id"].as_str());
    assert!(items[1]["id"].as_str() > items[2]["id"].as_str());
    assert_eq!(orders_read().await - before, 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn signed_in_customers_see_their_orders_only(db: PgPool) {
    let c = setup(db).await;
    let jana = session(&c, "jana@example.test").await;
    let petr = session(&c, "petr@example.test").await;
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    let (status, placed, _) = c
        .checkout(
            &cart,
            Call::post(
                "/storefront/v1/checkout/place-order",
                Ctx::place_body(&view),
            )
            .key("k")
            .header("x-customer-session", jana.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let id = placed["order_id"].as_str().unwrap();

    let (status, list, _) = c
        .call(
            Call::get("/storefront/v1/customer/orders").header("x-customer-session", jana.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"][0]["id"], id);
    assert_eq!(keys(&list), ["items", "next_cursor"]);
    assert_eq!(
        keys(&list["items"][0]),
        [
            "carrier",
            "email",
            "exception",
            "fulfillment_status",
            "id",
            "number",
            "payment_method",
            "payment_status",
            "placed_at",
            "status",
            "total"
        ]
    );
    let (status, own, _) = c
        .call(
            Call::get(&format!("/storefront/v1/customer/orders/{id}"))
                .header("x-customer-session", jana),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(keys(&own["lines"][0]), SHOPPER_LINE);
    let guest = c.order(&token_of(&placed["confirmation_url"])).await;
    assert_eq!(keys(&guest["lines"][0]), SHOPPER_LINE);
    let (status, list, _) = c
        .call(
            Call::get("/storefront/v1/customer/orders").header("x-customer-session", petr.clone()),
        )
        .await;
    assert_eq!(
        (status, list["items"].as_array().unwrap().len()),
        (StatusCode::OK, 0)
    );
    let (status, _, _) = c
        .call(
            Call::get(&format!("/storefront/v1/customer/orders/{id}"))
                .header("x-customer-session", petr),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = c.call(Call::get("/storefront/v1/customer/orders")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn admin_manages_methods_and_reads_orders(db: PgPool) {
    let c = setup(db).await;
    let owner = sign(&claims("owner"));
    let employee = sign(&claims("employee"));
    let tenant = c.shop.tenant;
    let input = json!({
        "market_id": c.shop.cz, "carrier": "ppl", "name_i18n": {"cs": "PPL"},
        "price_minor": 9900, "weight_tiers": [{"up_to_g": 5000, "price_minor": 9900},
                                              {"up_to_g": 30000, "price_minor": 14900}]
    });
    let (status, _, _) = Call::post("/admin/v1/shipping-methods", input.clone())
        .tenant(tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, created, _) = Call::post("/admin/v1/shipping-methods", input.clone())
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap().to_owned();
    let (status, list, _) = Call::get(&format!(
        "/admin/v1/shipping-methods?market_id={}",
        c.shop.cz
    ))
    .tenant(tenant)
    .token(&employee)
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    let mut update = input.clone();
    update["cod_allowed"] = json!(true);
    update["cod_fee_minor"] = json!(4900);
    let (status, updated, _) = Call::put(&format!("/admin/v1/shipping-methods/{id}"), update)
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["cod_fee_minor"], 4900);
    let mut bad = input.clone();
    bad["weight_tiers"] = json!([{"up_to_g": 0, "price_minor": 1}]);
    let (status, _, _) = Call::post("/admin/v1/shipping-methods", bad)
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _, _) = Call::delete(&format!("/admin/v1/shipping-methods/{id}"))
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Payment settings: admin role and a fresh login (A9).
    let path = format!("/admin/v1/markets/{}/payment-methods", c.shop.cz);
    let (status, methods, _) = Call::get(&path)
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<(&str, bool, bool)> = methods["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["kind"].as_str().unwrap(),
                m["enabled"].as_bool().unwrap(),
                m["available"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(kinds.contains(&("fake", true, true)));
    assert!(kinds.contains(&("stripe", false, false)));
    let cod = json!({"enabled": true});
    let mut stale = claims("owner");
    stale["auth_time"] = json!(now() - 3600);
    let (status, body, _) = Call::put(&format!("{path}/cod"), cod.clone())
        .tenant(tenant)
        .token(&sign(&stale))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "reauth_required");
    let (status, _, _) = Call::put(&format!("{path}/cod"), cod.clone())
        .tenant(tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body, _) = Call::put(&format!("{path}/cod"), cod)
        .tenant(tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true);

    // Orders: list and detail with the timeline.
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    let (_, placed, _) = c
        .checkout(
            &cart,
            Call::post(
                "/storefront/v1/checkout/place-order",
                Ctx::place_body(&view),
            )
            .key("k"),
        )
        .await;
    let (status, list, _) = Call::get("/admin/v1/orders?status=pending")
        .tenant(tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"][0]["id"], placed["order_id"]);
    let (status, detail, _) = Call::get(&format!(
        "/admin/v1/orders/{}",
        placed["order_id"].as_str().unwrap()
    ))
    .tenant(tenant)
    .token(&employee)
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["order"]["number"], placed["number"]);
    assert_eq!(detail["attempts"].as_array().unwrap().len(), 1);
    let kinds: Vec<&str> = detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["placed", "legal_accepted"]);
    let (status, list, _) = Call::get("/admin/v1/orders")
        .tenant(c.other.tenant)
        .token(&owner)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{list}");
}

/// WP20: a placed order becomes an ad-platform purchase only when the request's consent
/// subject grants `ads` (resolved from the records, in the placement transaction).
#[sqlx::test(migrations = "../../migrations")]
async fn purchases_reach_ad_platforms_only_with_ads_consent(db: PgPool) {
    use commerce::consent::{self, ConsentChoice, Purposes, Source, Subject, new_anon_id};
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ad_platforms (tenant_id, platform, enabled, market_ids)
         VALUES ($1, 'sklik', true, ARRAY[$2]::uuid[])",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    let (yes, no) = (new_anon_id(), new_anon_id());
    for (who, ads) in [(&yes, true), (&no, false)] {
        let choice = ConsentChoice {
            purposes: Purposes {
                ads: Some(ads),
                ..Purposes::default()
            },
            text_version: "v1".into(),
            source: Source::Banner,
        };
        consent::record(&mut tx, &Subject::Anon(who.clone()), &choice, None)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    for (who, key) in [(&no, "k-no"), (&yes, "k-yes")] {
        let cart = c.checkout_cart().await;
        let view = c.fill(&cart).await;
        let (status, placed, _) = c
            .checkout(
                &cart,
                Call::post(
                    "/storefront/v1/checkout/place-order",
                    Ctx::place_body(&view),
                )
                .key(key)
                .header("x-consent-subject", who.clone())
                .header("x-client-user-agent", "Mozilla/5.0 (e2e)"),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{placed}");
    }
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT subject, event_name, user_agent FROM ad_deliveries")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        rows,
        [(
            yes.clone(),
            "purchase".to_owned(),
            Some("Mozilla/5.0 (e2e)".to_owned())
        )]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_list_and_search_their_own_customers(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let insert = async |tenant: Uuid, email: &str, name: &str| -> Uuid {
        let mut tx = platform::db::tenant_tx(&c.runtime, tenant).await.unwrap();
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customers (tenant_id, email, name, locale) VALUES ($1, $2, $3, 'cs')
             RETURNING id",
        )
        .bind(tenant)
        .bind(email)
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        id
    };
    let anna = insert(c.shop.tenant, "anna@example.test", "Anna Nováková").await;
    insert(c.shop.tenant, "bob@example.test", "Bob").await;
    insert(c.shop.tenant, "cyril@example.test", "Cyril").await;
    insert(c.other.tenant, "anna@other.test", "Anna Jiná").await;
    let order =
        testkit::storefront::raw_order(&c.runtime, &c.shop, c.shop.cz, "CZK", 100, 1, "confirmed")
            .await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET customer_id = $1 WHERE id = $2")
        .bind(anna)
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let get = async |uri: &str| {
        let (status, body, _) = Call::get(uri)
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };

    // Newest first, own tenant only, paginated by cursor.
    let page = get("/admin/v1/customers?limit=2").await;
    assert_eq!(page["total"], 3);
    let emails: Vec<_> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["email"].clone())
        .collect();
    assert_eq!(emails, ["cyril@example.test", "bob@example.test"]);
    let next = page["next_cursor"].as_str().unwrap();
    let rest = get(&format!("/admin/v1/customers?limit=2&cursor={next}")).await;
    assert_eq!(rest["items"][0]["email"], "anna@example.test");
    assert_eq!(rest["items"][0]["orders"], 1);
    assert_eq!(rest["items"][0]["has_password"], false);
    assert_eq!(rest["next_cursor"], Value::Null);

    // Case-insensitive search by name or email; LIKE wildcards are literal.
    let found = get("/admin/v1/customers?q=NOVÁK").await;
    assert_eq!(found["total"], 1);
    assert_eq!(found["items"][0]["id"], anna.to_string());
    assert_eq!(get("/admin/v1/customers?q=%25").await["total"], 0);

    let (status, _, _) = Call::get("/admin/v1/customers?limit=0")
        .tenant(c.shop.tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // Membership of the requested tenant is required.
    let (status, _, _) = Call::get("/admin/v1/customers")
        .tenant(c.other.tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_open_a_customer_and_see_what_they_really_spent(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let customer = async |tenant: Uuid, email: &str| -> Uuid {
        let mut tx = platform::db::tenant_tx(&c.runtime, tenant).await.unwrap();
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO customers (tenant_id, email, locale) VALUES ($1, $2, 'cs') RETURNING id",
        )
        .bind(tenant)
        .bind(email)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    };
    let jana = customer(c.shop.tenant, "jana@example.test").await;
    let foreign = customer(c.other.tenant, "jana@example.test").await;

    let order = async |market: Uuid,
                       currency: &str,
                       total: i64,
                       attempts: &[(&str, &[(i64, &str)])]| {
        let id = testkit::storefront::raw_order(
            &c.runtime,
            &c.shop,
            market,
            currency,
            total,
            1,
            "confirmed",
        )
        .await;
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE orders SET customer_id = $1, phone = '+420777123456' WHERE id = $2")
            .bind(jana)
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO order_addresses (tenant_id, order_id, kind, name, street, city, postal_code, country)
             VALUES ($1, $2, 'billing', 'Jana Nováková', 'Dlouhá 12', 'Praha', '110 00', 'CZ')",
        )
        .bind(c.shop.tenant)
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
        for (status, refunds) in attempts {
            let attempt: Uuid = sqlx::query_scalar(
                "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
                 VALUES ($1, $2, 'fake', $3, $4, $5) RETURNING id",
            )
            .bind(c.shop.tenant)
            .bind(id)
            .bind(status)
            .bind(total)
            .bind(currency)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            for (amount, refund_status) in *refunds {
                sqlx::query(
                    "INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, created_by)
                     VALUES ($1, $2, $3, $4, $5, $6, 't')",
                )
                .bind(c.shop.tenant)
                .bind(id)
                .bind(attempt)
                .bind(amount)
                .bind(currency)
                .bind(refund_status)
                .execute(&mut *tx)
                .await
                .unwrap();
            }
        }
        tx.commit().await.unwrap();
    };
    order(
        c.shop.cz,
        "CZK",
        100_000,
        &[
            ("failed", &[]),
            (
                "succeeded",
                &[
                    (20_000, "succeeded"),
                    (5_000, "succeeded"),
                    (9_000, "failed"),
                ],
            ),
        ],
    )
    .await;
    order(c.shop.cz, "CZK", 70_000, &[("expired", &[])]).await;
    order(c.shop.sk, "EUR", 3_000, &[("succeeded", &[])]).await;

    let get = async |uri: &str| {
        Call::get(uri)
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await
    };
    let uri = format!("/admin/v1/customers/{jana}");
    let (status, body, _) = get(&uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["email"], "jana@example.test");
    assert_eq!(body["name"], "Jana Nováková", "from the last order");
    assert_eq!(body["phone"], "+420777123456");
    assert_eq!(body["orders"], 3);
    assert!(body["last_order_at"].is_string(), "{body}");
    let spent = |body: &Value| -> Vec<(String, i64)> {
        body["spent"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["currency"].as_str().unwrap().to_owned(),
                    m["amount_minor"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let paid = [("CZK".to_owned(), 75_000), ("EUR".to_owned(), 3_000)];
    assert_eq!(spent(&body), paid, "paid minus what was really returned");
    assert_eq!(body["addresses"], json!([]));
    assert_eq!(body["last_order_address"]["street"], "Dlouhá 12");
    assert_eq!(body["newsletter"], Value::Null);
    assert_eq!(body["review_invites"], Value::Null);

    let (_, list, _) = get("/admin/v1/customers?q=nováková").await;
    assert_eq!(list["total"], 1, "{list}");
    assert_eq!(list["items"][0]["name"], "Jana Nováková");
    assert_eq!(spent(&list["items"][0]), paid);

    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source)
         VALUES ($1, 'jana@example.test', 'subscribed', 'cs', $2, 'v1', 'form')",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    commerce::consent::record_server(
        &mut tx,
        &commerce::consent::Subject::Email("jana@example.test".into()),
        commerce::consent::ConsentPurpose::ReviewInvites,
        true,
        commerce::consent::TEXT_VERSION,
        "checkout",
        None,
    )
    .await
    .unwrap();
    commerce::customers::add_address(
        &mut tx,
        jana,
        &serde_json::from_value(json!({
            "name": "Jana Nováková", "street": "Krátká 3", "city": "Brno",
            "postal_code": "602 00", "country": "CZ"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (_, body, _) = get(&uri).await;
    assert_eq!(body["newsletter"], "subscribed");
    assert_eq!(body["review_invites"], true);
    assert_eq!(body["addresses"][0]["street"], "Krátká 3");

    let (status, _, _) = get(&format!("/admin/v1/customers/{foreign}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another shop's customer");
    let (status, _, _) = Call::get(&uri)
        .tenant(c.other.tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = Call::get(&uri).tenant(c.shop.tenant).send(&c.s).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn total_spent_counts_the_money_that_came_in(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let customer: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (tenant_id, email, locale) VALUES ($1, 'jana@example.test', 'cs')
         RETURNING id",
    )
    .bind(c.shop.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let account: Uuid = sqlx::query_scalar(
        "INSERT INTO bank_accounts (tenant_id, market_id, currency, iban, account_name)
         VALUES ($1, $2, 'CZK', 'CZ6508000000192000145399', 'Shop') RETURNING id",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    for (n, came) in [(1, 90_000_i64), (2, 130_000)] {
        let order = testkit::storefront::raw_order(
            &c.runtime,
            &c.shop,
            c.shop.cz,
            "CZK",
            100_000,
            1,
            "confirmed",
        )
        .await;
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE orders SET customer_id = $1 WHERE id = $2")
            .bind(customer)
            .bind(order)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "WITH a AS (
                 INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor,
                                               currency, bank_account_id, variable_symbol)
                 VALUES ($1, $2, 'bank_transfer', 'succeeded', 100000, 'CZK', $3, $4) RETURNING id)
             INSERT INTO bank_transactions (tenant_id, bank_account_id, bank_tx_id, booked_on,
                                            amount_minor, currency, source, raw, status, attempt_id)
             SELECT $1, $3, 'tx' || $4, current_date, $5, 'CZK', 'fio_api', '{}', 'matched', id FROM a",
        )
        .bind(c.shop.tenant)
        .bind(order)
        .bind(account)
        .bind(n.to_string())
        .bind(came)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let (_, body, _) = Call::get(&format!("/admin/v1/customers/{customer}"))
        .tenant(c.shop.tenant)
        .token(&employee)
        .send(&c.s)
        .await;
    assert_eq!(body["spent"][0]["amount_minor"], 220_000, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn customers_are_found_by_the_name_that_is_shown(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    for (email, account_name, order_names) in [
        ("eva@example.test", None, ["Eva Stará", "Eva Nová"]),
        (
            "karel@example.test",
            Some("Karel Malý"),
            ["Sklad Brno", "Sklad Praha"],
        ),
    ] {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        let customer: Uuid = sqlx::query_scalar(
            "INSERT INTO customers (tenant_id, email, name, locale) VALUES ($1, $2, $3, 'cs')
             RETURNING id",
        )
        .bind(c.shop.tenant)
        .bind(email)
        .bind(account_name)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        for name in order_names {
            let order = testkit::storefront::raw_order(
                &c.runtime,
                &c.shop,
                c.shop.cz,
                "CZK",
                100,
                1,
                "confirmed",
            )
            .await;
            let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
                .await
                .unwrap();
            sqlx::query("UPDATE orders SET customer_id = $1 WHERE id = $2")
                .bind(customer)
                .bind(order)
                .execute(&mut *tx)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO order_addresses (tenant_id, order_id, kind, name, street, city, postal_code, country)
                 VALUES ($1, $2, 'billing', $3, 'Dlouhá 1', 'Praha', '110 00', 'CZ')",
            )
            .bind(c.shop.tenant)
            .bind(order)
            .bind(name)
            .execute(&mut *tx)
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
    }
    for (q, shown) in [
        ("nov%C3%A1", Some("Eva Nová")),
        ("star%C3%A1", None),
        ("mal%C3%BD", Some("Karel Malý")),
        ("sklad", None),
    ] {
        let uri = format!("/admin/v1/customers?q={q}");
        let (_, page, _) = Call::get(&uri)
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await;
        let names: Vec<&str> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, Vec::from_iter(shown), "{q}");
        assert_eq!(
            page["total"],
            names.len(),
            "{q}: the count agrees with the list"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_find_their_own_orders_by_number_or_email(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let insert = async |shop: &Shop, number: i64, email: &str, status: &str| {
        let id =
            testkit::storefront::raw_order(&c.runtime, shop, shop.cz, "CZK", 100, 1, status).await;
        let mut tx = platform::db::tenant_tx(&c.runtime, shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE orders SET number = $1, email = $2 WHERE id = $3")
            .bind(number)
            .bind(email)
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    insert(&c.shop, 1204, "anna_nova@example.test", "confirmed").await;
    insert(&c.shop, 1205, "annaxnova@example.test", "shipped").await;
    insert(&c.shop, 3120, "bob@shop.test", "confirmed").await;
    insert(&c.other, 1206, "anna_nova@example.test", "confirmed").await;
    let get = async |query: &str| {
        Call::get(&format!("/admin/v1/orders?{query}"))
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await
    };
    let numbers = async |query: &str| -> Vec<String> {
        let (status, body, _) = get(query).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["number"].as_str().unwrap().to_owned())
            .collect()
    };

    assert_eq!(numbers("q=1204").await, ["1204"], "the whole number");
    assert_eq!(numbers("q=12").await, ["1205", "1204"], "its start only");
    assert_eq!(numbers("q=%20BOB@Shop%20").await, ["3120"], "part of email");
    assert_eq!(numbers("q=anna_").await, ["1204"], "a literal underscore");
    assert_eq!(numbers("q=1%255").await, [""; 0], "a literal percent sign");
    assert_eq!(numbers("q=%25").await, [""; 0]);
    assert_eq!(numbers("q=nobody").await, [""; 0]);
    assert_eq!(numbers("q=1206").await, [""; 0], "another shop's order");
    assert_eq!(numbers("q=%20").await.len(), 3, "a blank q filters nothing");
    assert_eq!(numbers("q=example&status=shipped").await, ["1205"]);

    let (_, first, _) = get("q=example&limit=1").await;
    assert_eq!(first["items"][0]["number"], "1205");
    let next = first["next_cursor"].as_str().unwrap();
    assert_eq!(
        numbers(&format!("q=example&limit=1&cursor={next}")).await,
        ["1204"]
    );

    let (status, body, _) = get(&format!("q={}", "a".repeat(101))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_query");
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_see_who_ordered_what_and_which_orders_are_unpaid(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let run = async |statement: String| {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let order_by = async |method: &str, status: &str, payment: &str, quantity: i32| {
        let id = testkit::storefront::raw_order(
            &c.runtime, &c.shop, c.shop.cz, "CZK", 100, quantity, status,
        )
        .await;
        run(format!(
            "UPDATE orders SET payment_status = '{payment}', payment_method = '{method}',
                 shipping_method_snapshot =
                 '{{\"id\": \"{id}\", \"carrier\": \"ppl\", \"name\": \"PPL\", \"price_minor\": 0}}'
             WHERE id = '{id}'"
        ))
        .await;
        id
    };
    let order = async |status: &str, payment: &str, quantity: i32| {
        order_by("bank_transfer", status, payment, quantity).await
    };
    let get = async |path: &str| {
        let (status, body, _) = Call::get(path)
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    };
    let ids = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .map(|o| o["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let mut waiting = Vec::new();
    for (status, payment) in [
        ("pending", "unpaid"),
        ("pending", "failed"),
        ("confirmed", "unpaid"),
        ("delivered", "unpaid"),
    ] {
        waiting.push(order(status, payment, 1).await.to_string());
    }
    waiting.push(order_by("cod", "delivered", "unpaid", 1).await.to_string());
    for status in ["confirmed", "processing", "shipped"] {
        order_by("cod", status, "unpaid", 1).await;
    }
    for (status, payment) in [
        ("cancelled", "unpaid"),
        ("cancelled", "expired"),
        ("returned", "unpaid"),
        ("confirmed", "paid"),
    ] {
        order(status, payment, 1).await;
    }
    let unpaid = get("/admin/v1/orders?unpaid=true").await;
    assert_eq!(ids(&unpaid), waiting);
    assert_eq!(unpaid["total"], 5);

    let gift = order("confirmed", "paid", 3).await;
    run(format!(
        "INSERT INTO order_addresses (tenant_id, order_id, kind, name, street, city, postal_code,
                                      country)
         SELECT tenant_id, id, k.kind, k.name, 'Dlouhá 12', 'Praha', '110 00', 'CZ'
         FROM orders, (VALUES ('shipping', 'Petr Malý'), ('billing', 'Jana Nováková')) k(kind, name)
         WHERE id = '{gift}'"
    ))
    .await;
    let first = get("/admin/v1/orders?limit=1").await;
    let row = &first["items"][0];
    assert_eq!(
        row["customer_name"], "Jana Nováková",
        "who pays, not who gets"
    );
    assert_eq!(row["item_count"], 3);
    assert_eq!(first["total"], 13, "all matching orders, not the page");
    let next = first["next_cursor"].as_str().unwrap();
    let second = get(&format!("/admin/v1/orders?limit=1&cursor={next}")).await;
    assert_eq!(second["total"], Value::Null, "counted once");
    assert_eq!(second["items"][0]["customer_name"], Value::Null);
    let found = get("/admin/v1/orders?q=nov%C3%A1kov").await;
    assert_eq!(ids(&found), [gift.to_string()], "part of the name");

    let line = async || get(&format!("/admin/v1/orders/{gift}")).await["line_products"][0].clone();
    let plain = line().await;
    assert!(plain["order_line_id"].is_string());
    assert_eq!(plain["product_id"], c.shop.product.to_string());
    assert_eq!(plain["image"], Value::Null, "the product has no picture");
    for (position, variant, key) in [
        (0, "NULL".to_owned(), "product"),
        (1, format!("'{}'", c.shop.variants[1]), "other-variant"),
        (2, format!("'{}'", c.shop.variants[0]), "ordered-variant"),
    ] {
        run(format!(
            "WITH a AS (INSERT INTO assets (tenant_id, status, key, variants)
                 VALUES ('{tenant}', 'ready', '{key}', '[
                     {{\"width\": 640, \"height\": 640, \"format\": \"webp\", \"key\": \"media/{key}-640.webp\", \"bytes\": 1}},
                     {{\"width\": 320, \"height\": 320, \"format\": \"avif\", \"key\": \"media/{key}-320.avif\", \"bytes\": 1}},
                     {{\"width\": 320, \"height\": 320, \"format\": \"webp\", \"key\": \"media/{key}-320.webp\", \"bytes\": 1}}
                 ]') RETURNING id)
             INSERT INTO product_media (tenant_id, product_id, variant_id, asset_id, position)
             SELECT '{tenant}', '{product}', {variant}, id, {position} FROM a",
            tenant = c.shop.tenant,
            product = c.shop.product,
        ))
        .await;
        let expected = if key == "ordered-variant" {
            key
        } else {
            "product"
        };
        assert_eq!(line().await["image"], format!("media/{expected}-320.webp"));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_open_payment_problem_names_the_money_still_to_return(db: PgPool) {
    let c = setup(db).await;
    let employee = sign(&claims("employee"));
    let run = async |statement: String| {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let order = async |status: &str, exception: &str| {
        let id =
            testkit::storefront::raw_order(&c.runtime, &c.shop, c.shop.cz, "CZK", 100, 1, status)
                .await;
        run(format!(
            "UPDATE orders SET payment_status = 'paid', exception = '{exception}',
                 payment_method = 'fake', shipping_method_snapshot =
                 '{{\"id\": \"{id}\", \"carrier\": \"ppl\", \"name\": \"PPL\", \"price_minor\": 0}}'
             WHERE id = '{id}'"
        ))
        .await;
        id
    };
    let attempt = async |order: Uuid, amount: i64| {
        let id = Uuid::now_v7();
        run(format!(
            "INSERT INTO payment_attempts (id, tenant_id, order_id, method, status, amount_minor,
                                           currency, completed_at)
             VALUES ('{id}', '{}', '{order}', 'fake', 'succeeded', {amount}, 'CZK', now())",
            c.shop.tenant
        ))
        .await;
        id
    };
    let refund = async |order: Uuid, attempt: Uuid, amount: i64, status: &str| {
        run(format!(
            "INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status,
                                  created_by)
             VALUES ('{}', '{order}', '{attempt}', {amount}, 'CZK', '{status}', 'test')",
            c.shop.tenant
        ))
        .await;
    };
    let get = async |path: String| {
        let (status, body, _) = Call::get(&path)
            .tenant(c.shop.tenant)
            .token(&employee)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    };
    let money = async |order: Uuid| {
        let detail = get(format!("/admin/v1/orders/{order}")).await["exception_money"].clone();
        let queue = get("/admin/v1/payment-exceptions".into()).await["orders"].clone();
        let row = queue
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == order.to_string())
            .map(|o| o["exception_money"].clone());
        assert_eq!(
            row.unwrap_or_default(),
            detail,
            "the queue and the order agree"
        );
        let minor = |key: &str| detail[key]["amount_minor"].as_i64();
        (minor("amount"), minor("to_return"), minor("on_its_way"))
    };

    let late = order("cancelled", "late_payment").await;
    let paid = attempt(late, 100).await;
    assert_eq!(money(late).await, (Some(100), Some(100), Some(0)));
    refund(late, paid, 60, "failed").await;
    refund(late, paid, 40, "succeeded").await;
    assert_eq!(money(late).await, (Some(100), Some(60), Some(0)));
    refund(late, paid, 60, "pending").await;
    assert_eq!(
        money(late).await,
        (Some(100), Some(0), Some(60)),
        "the card processor did not confirm it yet"
    );
    run(format!(
        "UPDATE refunds SET status = 'succeeded' WHERE order_id = '{late}' AND status = 'pending'"
    ))
    .await;
    assert_eq!(money(late).await, (Some(100), Some(0), Some(0)), "returned");

    let twice = order("confirmed", "duplicate_payment").await;
    let kept = attempt(twice, 100).await;
    run(format!(
        "UPDATE orders SET paid_attempt_id = '{kept}' WHERE id = '{twice}'"
    ))
    .await;
    attempt(twice, 70).await;
    assert_eq!(
        money(twice).await,
        (Some(70), Some(70), Some(0)),
        "not the kept one"
    );
    run(format!(
        "UPDATE orders SET exception_resolved_at = now() WHERE id = '{twice}'"
    ))
    .await;
    assert_eq!(money(twice).await, (None, None, None), "settled");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_shop_model_names_only_the_methods_checkout_offers(db: PgPool) {
    let c = setup(db).await;
    let trust = async |shop: &Shop| {
        let (status, body, _) = sf(Call::get("/storefront/v1/shop"), shop)
            .header("x-market", shop.cz.to_string())
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["trust"].clone()
    };
    let t = trust(&c.shop).await;
    let fake = t["payment_methods"][0]["label"].clone();
    assert_eq!(
        t["payment_methods"],
        json!([{"kind": "fake", "label": fake}])
    );
    assert_eq!(t["payments"], json!([fake]));
    assert_eq!(
        t["carriers"],
        json!([{"carrier": "packeta_pickup", "label": "Zásilkovna"}])
    );
    // Cash on delivery is offered once enabled; the other shop configured nothing.
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    commerce::payments::configure(
        &mut tx,
        "t",
        &c.s.checkout.payments,
        c.shop.cz,
        MethodKind::Cod,
        &PaymentMethodInput {
            enabled: Some(true),
            name_i18n: Some([("cs".to_owned(), "Dobírka Zásilkovnou".to_owned())].into()),
            position: Some(1),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let t = trust(&c.shop).await;
    assert_eq!(
        t["payment_methods"][1],
        json!({"kind": "cod", "label": "Dobírka Zásilkovnou"})
    );
    let t = trust(&c.other).await;
    assert_eq!(t["payment_methods"], json!([]));
    assert_eq!(t["carriers"], json!([]));
}

impl Ctx {
    async fn owner(&self, call: Call<'_>) -> (StatusCode, Value) {
        let owner = sign(&claims("owner"));
        let (status, body, _) = call
            .tenant(self.shop.tenant)
            .token(&owner)
            .send(&self.s)
            .await;
        (status, body)
    }

    fn counter(&self, over: Value) -> Value {
        let mut body = json!({
            "market_id": self.shop.cz, "carrier": "personal_pickup",
            "name_i18n": {"cs": "Na prodejně"}, "price_minor": 0, "cod_allowed": true
        });
        body.as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        body
    }

    async fn confirmations(&self) -> Vec<Value> {
        let (status, log) = self.owner(Call::get("/admin/v1/audit-log")).await;
        assert_eq!(status, StatusCode::OK, "{log}");
        log["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "shipping_method.counter_recording_confirmed")
            .cloned()
            .collect()
    }

    async fn settle_in(&self, country: &str) {
        let (status, body) = self
            .owner(Call::put(
                "/admin/v1/tax-profile",
                json!({"establishment_country": country, "vat_payer": false,
                       "distance_sales_mode": "destination"}),
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{country}: {body}");
    }
}

const METHODS: &str = "/admin/v1/shipping-methods";

#[sqlx::test(migrations = "../../migrations")]
async fn turning_on_counter_payment_needs_a_confirmation(db: PgPool) {
    let c = setup(db).await;
    let refused = |(status, body): (StatusCode, Value)| {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], "counter_recording_unconfirmed");
    };
    let confirmed = json!({"counter_recording_confirmed": true});

    refused(c.owner(Call::post(METHODS, c.counter(json!({})))).await);
    let (status, method) = c
        .owner(Call::post(METHODS, c.counter(confirmed.clone())))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{method}");
    let at = method["counter_recording_confirmed_at"].clone();
    assert!(at.is_string(), "{method}");
    let log = c.confirmations().await;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["actor"], "owner");
    assert_eq!(log[0]["entity_id"], method["id"]);

    let path = format!("{METHODS}/{}", method["id"].as_str().unwrap());
    let put = async |over: Value| c.owner(Call::put(&path, c.counter(over))).await;
    let (status, edited) = put(json!({"price_minor": 500})).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["counter_recording_confirmed_at"], at);

    for off in [
        json!({"cod_allowed": false}),
        json!({"active": false}),
        json!({"carrier": "ppl"}),
    ] {
        let (status, body) = put(off.clone()).await;
        assert_eq!(status, StatusCode::OK, "{off}: {body}");
        assert_eq!(body["counter_recording_confirmed_at"], Value::Null, "{off}");
        refused(put(json!({})).await);
        let (status, body) = put(confirmed.clone()).await;
        assert_eq!(status, StatusCode::OK, "{off}: {body}");
        assert!(body["counter_recording_confirmed_at"].is_string(), "{off}");
    }
    assert_eq!(c.confirmations().await.len(), 4);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_counter_payment_from_before_stays_until_confirmed(db: PgPool) {
    let c = setup(db).await;
    let (status, method) = c
        .owner(Call::post(
            METHODS,
            c.counter(json!({"cod_allowed": false})),
        ))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{method}");
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE shipping_methods SET cod_allowed = true WHERE carrier = 'personal_pickup'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let path = format!("{METHODS}/{}", method["id"].as_str().unwrap());
    let put = async |over: Value| c.owner(Call::put(&path, c.counter(over))).await;
    let (status, edited) = put(json!({"price_minor": 500})).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let (_, list) = c.owner(Call::get(METHODS)).await;
    assert_eq!(list["counter_recording"], "eet", "{list}");
    assert_eq!(edited["counter_recording_confirmed_at"], Value::Null);
    assert!(c.confirmations().await.is_empty());

    let (status, body) = put(json!({"counter_recording_confirmed": true})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["counter_recording_confirmed_at"].is_string());
    assert_eq!(c.confirmations().await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_czech_and_slovak_counter_payments_ask(db: PgPool) {
    let c = setup(db).await;
    for (country, register) in [("SK", json!("ekasa")), ("CZ", json!("eet"))] {
        c.settle_in(country).await;
        let (_, list) = c.owner(Call::get(METHODS)).await;
        assert_eq!(list["counter_recording"], register, "{country}");
        let (status, body) = c.owner(Call::post(METHODS, c.counter(json!({})))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{country}");
        assert_eq!(body["code"], "counter_recording_unconfirmed", "{country}");
        for other in [
            json!({"carrier": "packeta_pickup"}),
            json!({"carrier": "ppl"}),
            json!({"cod_allowed": false}),
            json!({"active": false}),
        ] {
            let (status, body) = c.owner(Call::post(METHODS, c.counter(other.clone()))).await;
            assert_eq!(status, StatusCode::CREATED, "{country} {other}: {body}");
            assert_eq!(body["counter_recording_confirmed_at"], Value::Null);
        }
    }
    c.settle_in("DE").await;
    let (_, list) = c.owner(Call::get(METHODS)).await;
    assert_eq!(list["counter_recording"], Value::Null);
    let (status, body) = c.owner(Call::post(METHODS, c.counter(json!({})))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(c.confirmations().await.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn overlapping_saves_of_a_counter_payment_take_turns(db: PgPool) {
    let c = setup(db).await;
    let confirmed = json!({"counter_recording_confirmed": true});
    let (status, method) = c
        .owner(Call::post(METHODS, c.counter(confirmed.clone())))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{method}");
    let id: Uuid = method["id"].as_str().unwrap().parse().unwrap();
    let path = format!("{METHODS}/{id}");
    let overlap = async |first: Value, second: Value| {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        let first: ShippingMethodInput = serde_json::from_value(c.counter(first)).unwrap();
        commerce::shipping::update(&mut tx, "owner", id, &first)
            .await
            .unwrap();
        let commit = async move {
            for _ in 0..500 {
                let waits: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT FROM pg_locks
                     WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
                )
                .fetch_one(&mut *tx)
                .await
                .unwrap();
                if waits {
                    return tx.commit().await.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the second save never waited for the first");
        };
        tokio::join!(c.owner(Call::put(&path, c.counter(second))), commit).0
    };

    let (status, body) = overlap(json!({"active": false}), json!({"price_minor": 500})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "counter_recording_unconfirmed");

    let (status, body) = overlap(confirmed.clone(), confirmed.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.confirmations().await.len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_links_the_legal_pages_the_shop_published(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let links = async || {
        let (_, view, _) = c
            .checkout(&cart, Call::get("/storefront/v1/checkout"))
            .await;
        let path = |key: &str| {
            let url = view["legal"][key].as_str().unwrap();
            url.split_once(":8080").unwrap().1.to_owned()
        };
        [
            path("terms_url"),
            path("withdrawal_url"),
            path("privacy_url"),
        ]
    };
    let platform = [
        "/pages/obchodni-podminky",
        "/pages/odstoupeni-od-smlouvy",
        "/pages/ochrana-osobnich-udaju",
    ];
    assert_eq!(links().await, platform, "nothing is published yet");
    for (kind, locale, slug) in [
        ("terms", "cs", "nase-podminky"),
        ("withdrawal", "sk", "odstupenie-od-zmluvy"),
    ] {
        publish_legal_page(&c.runtime, c.shop.tenant, kind, locale, slug).await;
    }
    assert_eq!(
        links().await,
        [
            "/pages/nase-podminky",
            "/pages/odstupenie-od-zmluvy",
            platform[2]
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_switched_off_carrier_leaves_open_carts_new_carts_and_the_shop_pages(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    assert_eq!(view["shipping_method_id"], json!(c.pickup));
    assert!(view["cart"]["free_shipping_remaining"].is_object());

    let owner = sign(&claims("owner"));
    let (status, body, _) = Call::put(
        "/admin/v1/modules/packeta/enabled",
        json!({"enabled": false}),
    )
    .token(&owner)
    .tenant(c.shop.tenant)
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let place = Call::post(
        "/storefront/v1/checkout/place-order",
        Ctx::place_body(&view),
    );
    let (status, body, _) = c.checkout(&cart, place.key("stale")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "checkout_incomplete");
    let new = c.checkout_cart().await;
    for cart in [&cart, &new] {
        let (_, view, _) = c.checkout(cart, Call::get("/storefront/v1/checkout")).await;
        assert_eq!(view["shipping_methods"], json!([]));
        assert_eq!(view["shipping_method_id"], Value::Null);
        assert_eq!(view["cart"]["free_shipping_remaining"], Value::Null);
        let choose = Call::put(
            "/storefront/v1/checkout/shipping",
            json!({"method_id": c.pickup, "pickup_point": {"id": "4321", "name": "Z-BOX",
                   "street": "Dlouhá 1", "city": "Praha", "zip": "110 00", "country": "cz"}}),
        );
        let (status, body, _) = c.checkout(cart, choose).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], "unknown_shipping_method");
    }
    let (_, shop, _) = c.call(Call::get("/storefront/v1/shop")).await;
    assert_eq!(shop["trust"]["carriers"], json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_in_the_moment_of_switching_off_is_placed_whole_or_refused(db: PgPool) {
    let c = setup(db).await;
    let owner = sign(&claims("owner"));
    for round in ["1", "2", "3", "4"] {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO enabled_carriers (tenant_id, carrier) VALUES ($1, 'packeta')
             ON CONFLICT DO NOTHING",
        )
        .bind(c.shop.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let cart = c.checkout_cart().await;
        let view = c.fill(&cart).await;
        let place = Call::post(
            "/storefront/v1/checkout/place-order",
            Ctx::place_body(&view),
        );
        let off = Call::put(
            "/admin/v1/modules/packeta/enabled",
            json!({"enabled": false}),
        );
        let off = off.token(&owner).tenant(c.shop.tenant).send(&c.s);
        let ((status, placed, _), (switched, _, _)) =
            tokio::join!(c.checkout(&cart, place.key(round)), off);
        assert_eq!(switched, StatusCode::OK);
        if status == StatusCode::CREATED {
            let order = c.order(&token_of(&placed["confirmation_url"])).await;
            assert_eq!(order["shipping"]["pickup_point"]["id"], "4321");
            assert_eq!(
                order["total"]["amount_minor"],
                view["totals"]["total"]["amount_minor"]
            );
        } else {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{placed}");
            assert_eq!(placed["code"], "checkout_incomplete");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_carrier_of_a_later_version_takes_neither_checkout_nor_settings_from_a_shop(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO enabled_carriers (tenant_id, carrier) VALUES ($1, 'owl')",
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, sender_label, updated_by)
         VALUES ($1, 'owl', decode(repeat('ab', 40), 'hex'), 'Shop', 'staff')",
        "INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor)
         SELECT $1, id, 'owl_nest', '{\"cs\": \"Sova\"}', 100 FROM markets",
    ] {
        sqlx::query(sql)
            .bind(c.shop.tenant)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    assert_eq!(view["shipping_methods"].as_array().unwrap().len(), 1);
    assert_eq!(view["shipping_method_id"], json!(c.pickup));
    let owner = sign(&claims("owner"));
    for path in ["/admin/v1/modules", "/admin/v1/shipping-methods"] {
        let call = Call::get(path).token(&owner).tenant(c.shop.tenant);
        let (status, body, _) = call.send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.to_string().contains("owl"));
    }
    let phone = json!({"market_id": c.shop.cz,
                       "lines": [{"variant_id": c.shop.variants[0], "quantity": 1}]});
    let preview = Call::post("/admin/v1/orders/preview", phone);
    let (status, body, _) = preview.token(&owner).tenant(c.shop.tenant).send(&c.s).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let offered = &body["checkout"]["shipping_methods"];
    assert_eq!(offered[0]["carrier"], "packeta_pickup");
    assert_eq!(offered[1], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_shop_takes_no_cash_where_gls_collects_other_money(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    for sql in [
        "UPDATE markets SET country_codes = '{CZ,SK}' WHERE tenant_id = $1 AND code = 'cz'",
        "INSERT INTO payment_methods (tenant_id, market_id, kind, enabled)
         SELECT tenant_id, id, 'cod', true FROM markets WHERE tenant_id = $1 AND code = 'cz'",
    ] {
        let change = sqlx::query(sql).bind(c.shop.tenant);
        change.execute(&mut *tx).await.unwrap();
    }
    let gls: Uuid = sqlx::query_scalar(
        "INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor, cod_allowed)
         VALUES ($1, $2, 'gls_address', '{\"cs\": \"GLS\"}', 100, true) RETURNING id",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let cart = c.checkout_cart().await;
    c.fill(&cart).await;
    let to = async |country: &str| {
        let address = json!({"billing": {"name": "Jana Nováková", "street": "Dlouhá 12",
                             "city": "Praha", "postal_code": "110 00", "country": country}});
        let call = Call::put("/storefront/v1/checkout/addresses", address);
        c.checkout(&cart, call).await.1
    };
    let cash = async || {
        let call = Call::put("/storefront/v1/checkout/payment", json!({"method": "cod"}));
        let (status, body, _) = c.checkout(&cart, call).await;
        (
            status.as_u16(),
            body["code"].as_str().unwrap_or_default().to_owned(),
        )
    };
    let method = json!({"method_id": gls});
    let call = Call::put("/storefront/v1/checkout/shipping", method);
    assert_eq!(c.checkout(&cart, call).await.0, StatusCode::OK);

    to("SK").await;
    assert_eq!(cash().await, (422, "cod_not_allowed".to_owned()));
    to("CZ").await;
    assert_eq!(cash().await, (200, String::new()));
    let view = to("SK").await;
    let ways = view["payment_methods"].as_array().unwrap();
    let cod = ways.iter().find(|p| p["kind"] == "cod").unwrap();
    assert_eq!(cod["selectable"], false, "{view}");
    let call = Call::post(
        "/storefront/v1/checkout/place-order",
        Ctx::place_body(&view),
    )
    .key("k");
    let (status, refused, _) = c.checkout(&cart, call).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "cod_not_allowed");
}

const COUPON: &str = "/storefront/v1/checkout/coupon";

impl Ctx {
    async fn coupon(&self, code: &str, published: bool, change: impl FnOnce(&mut CouponInput)) {
        let mut input = CouponInput {
            code: code.into(),
            discount: CouponDiscount::Percent { basis_points: 1000 },
            currency: None,
            min_subtotal_minor: None,
            starts_at: None,
            ends_at: None,
            usage_limit: None,
            per_customer_limit: None,
            published,
        };
        change(&mut input);
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        coupons::create(&mut tx, "t", &input).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn enter_code(&self, cart: &str, code: Option<&str>) -> (u16, Value) {
        let call = Call::put(COUPON, json!({ "code": code }));
        let (status, body, _) = self.checkout(cart, call).await;
        (status.as_u16(), body)
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_discount_code_is_entered_and_removed_in_checkout(db: PgPool) {
    let c = setup(db).await;
    c.coupon("VITEJTE10", true, |_| {}).await;
    let cart = c.checkout_cart().await;
    let before = c.fill(&cart).await;

    let (status, with) = c.enter_code(&cart, Some(" vitejte10 ")).await;
    assert_eq!(status, 200, "{with}");
    assert_eq!(with["cart"]["coupon"]["code"], "VITEJTE10");
    assert_eq!(with["totals"]["discount"]["amount_minor"], 1290);
    assert_eq!(
        with["totals"]["total"]["amount_minor"],
        12_900 - 1290 + 7900
    );
    for kept in ["email", "billing_address", "pickup_point", "payment_method"] {
        assert_eq!(with[kept], before[kept], "{kept}");
    }

    let (status, without) = c.enter_code(&cart, None).await;
    assert_eq!(status, 200, "{without}");
    assert_eq!(without["cart"]["coupon"], Value::Null);
    assert_eq!(without["totals"], before["totals"]);
    assert_eq!(c.enter_code(&cart, None).await.0, 200, "nothing to remove");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_code_says_why_only_when_the_shop_advertises_it(db: PgPool) {
    let mut c = setup(db).await;
    c.s.coupon_codes = std::sync::Arc::new(api::rate_limit::StorefrontLimiter::new(1000, 1000));
    let now = Utc::now();
    let day = chrono::Duration::days(1);
    for (prefix, published) in [("PUBLIC", true), ("SECRET", false)] {
        let code = |kind: &str| format!("{prefix}-{kind}");
        c.coupon(&code("OLD"), published, |i| i.ends_at = Some(now - day))
            .await;
        c.coupon(&code("SOON"), published, |i| i.starts_at = Some(now + day))
            .await;
        c.coupon(&code("USED"), published, |i| i.usage_limit = Some(1))
            .await;
        c.coupon(&code("MIN"), published, |i| {
            i.currency = Some(Currency::Czk);
            i.min_subtotal_minor = Some(12_901);
        })
        .await;
        c.coupon(&code("EUR"), published, |i| {
            i.currency = Some(Currency::Eur);
        })
        .await;
    }
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE coupons SET used_count = 1 WHERE usage_limit = 1")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let cart = c.checkout_cart().await;
    let refused = async |code: &str| {
        let (status, body) = c.enter_code(&cart, Some(code)).await;
        assert_eq!(status, 422, "{code}: {body}");
        (body["code"].clone(), body["detail"].clone())
    };
    for (kind, reason) in [
        ("OLD", "coupon_expired"),
        ("SOON", "coupon_not_started"),
        ("USED", "coupon_exhausted"),
        ("MIN", "coupon_min_subtotal"),
        ("EUR", "coupon_currency_mismatch"),
    ] {
        assert_eq!(refused(&format!("PUBLIC-{kind}")).await.0, reason);
        assert_eq!(
            refused(&format!("SECRET-{kind}")).await,
            refused("NO-SUCH-CODE").await,
            "{kind}"
        );
    }
    let (_, view, _) = c
        .checkout(&cart, Call::get("/storefront/v1/checkout"))
        .await;
    assert_eq!(view["cart"]["coupon"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn discount_codes_cannot_be_guessed_in_bulk(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let mut statuses = Vec::new();
    for n in 0..30 {
        statuses.push(c.enter_code(&cart, Some(&format!("GUESS{n}"))).await.0);
    }
    assert_eq!(statuses[..5], [422; 5], "a person may mistype");
    assert_eq!(statuses[29], 429, "{statuses:?}");
    let (_, limited) = c.enter_code(&cart, Some("GUESS")).await;
    assert_eq!(limited["code"], "rate_limited");
    assert_eq!(c.enter_code(&cart, None).await.0, 200, "removing is free");

    let (_, _, res) = c.call(Call::post("/storefront/v1/cart", json!({}))).await;
    let shop_cart = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
    let guess = Call::post("/storefront/v1/cart/coupons", json!({"code": "GUESS"}));
    let (status, _, _) = c.checkout(&shop_cart, guess).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "one count for both");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_delivery_date_is_shown_only_when_the_shop_entered_days(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart().await;
    let delivery = async || {
        let call = Call::get("/storefront/v1/checkout");
        let (_, view, _) = c.checkout(&cart, call).await;
        view["shipping_methods"][0]["delivery"].clone()
    };
    assert_eq!(delivery().await, Value::Null, "nothing entered");

    let path = format!("{METHODS}/{}", c.pickup);
    let save = async |days: Value| {
        let body = json!({"market_id": c.shop.cz, "carrier": "packeta_pickup",
            "name_i18n": {"cs": "Zásilkovna"}, "price_minor": 7900, "delivery_days": days});
        c.owner(Call::put(&path, body)).await
    };
    let (status, saved) = save(json!({"from": 2, "to": 4})).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["delivery_days"], json!({"from": 2, "to": 4}));
    let promised = delivery().await;
    let date =
        |key: &str| -> chrono::NaiveDate { promised[key].as_str().unwrap().parse().unwrap() };
    let today = commerce::invoicing::prague::date(Utc::now());
    assert!(date("from") >= today + chrono::Duration::days(2));
    assert!(date("to") >= date("from") + chrono::Duration::days(2));

    let stock = async |sql: &'static str| {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        let change = sqlx::query(sql).bind(c.shop.variants[0]);
        change.execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    stock("UPDATE inventory_levels SET on_hand = 0, allow_backorder = true WHERE variant_id = $1")
        .await;
    assert_eq!(delivery().await, Value::Null, "waits for the supplier");
    stock("UPDATE inventory_levels SET track = false WHERE variant_id = $1").await;
    assert_eq!(delivery().await, promised);

    stock("UPDATE variants SET weight_g = 5000 WHERE id = $1").await;
    let light = json!({"market_id": c.shop.cz, "carrier": "packeta_pickup",
        "name_i18n": {"cs": "Zásilkovna"}, "price_minor": 7900,
        "weight_tiers": [{"up_to_g": 1000, "price_minor": 7900}],
        "delivery_days": {"from": 2, "to": 4}});
    let (status, _) = c.owner(Call::put(&path, light)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(delivery().await, Value::Null, "too heavy for this method");

    let (status, refused) = save(json!({"from": 4, "to": 2})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (_, cleared) = save(Value::Null).await;
    assert_eq!(cleared["delivery_days"], Value::Null);
    assert_eq!(delivery().await, Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_page_promises_the_delivery_time_the_merchant_set(db: PgPool) {
    let c = setup(db.clone()).await;
    let cart = c.checkout_cart().await;
    let get = async |path: &str, market: Uuid, locale: &str| {
        let (status, body, _) = Call::get(path)
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", market.to_string())
            .header("x-shop-origin", c.shop.origin_of(market).as_str())
            .header("x-locale", locale)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let product = format!("/storefront/v1/pages/product/{}", c.shop.slug);
    let estimate =
        async |market: Uuid| get(&product, market, "cs").await["delivery_estimate"].clone();
    let promise = async |market: Uuid, locale: &str| {
        get("/storefront/v1/shop", market, locale).await["trust"]["delivery"].clone()
    };
    let in_checkout = async |method: usize| {
        let (_, view, _) = c
            .checkout(&cart, Call::get("/storefront/v1/checkout"))
            .await;
        view["shipping_methods"][method]["delivery"].clone()
    };
    let method = |market: Uuid, carrier: &str, days: Value| {
        json!({"market_id": market, "carrier": carrier, "name_i18n": {"cs": "Doprava"},
            "price_minor": 100, "position": 1, "delivery_days": days})
    };
    let add = async |body: Value| {
        let (status, saved) = c.owner(Call::post(METHODS, body)).await;
        assert_eq!(status, StatusCode::CREATED, "{saved}");
        format!("{METHODS}/{}", saved["id"].as_str().unwrap())
    };
    let save = async |path: &str, body: Value| {
        let (status, saved) = c.owner(Call::put(path, body)).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    };
    let sql = async |sql: &'static str| {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    let (cz, sk) = (c.shop.cz, c.shop.sk);

    assert_eq!(estimate(cz).await, Value::Null, "nothing entered");
    assert_eq!(promise(cz, "cs").await, "", "nothing entered");

    let pickup = format!("{METHODS}/{}", c.pickup);
    let slow = json!({"from": 5, "to": 7});
    save(&pickup, method(cz, "packeta_pickup", slow.clone())).await;
    let five_to_seven = estimate(cz).await;
    assert_ne!(five_to_seven, Value::Null);
    assert_eq!(five_to_seven, in_checkout(0).await, "one usable method");
    let seven = "Zboží skladem doručíme do 7 pracovních dnů";
    assert_eq!(promise(cz, "cs").await, seven);
    assert_eq!(estimate(sk).await, Value::Null, "the time of the CZ market");
    assert_eq!(promise(sk, "sk").await, "", "the time of the CZ market");

    add(method(sk, "packeta_pickup", json!({"from": 0, "to": 1}))).await;
    let text = promise(sk, "sk").await;
    assert_eq!(text, "Tovar na sklade doručíme do 1 pracovného dňa");
    assert_eq!(
        estimate(cz).await,
        five_to_seven,
        "the time of the SK market"
    );

    let fast = add(method(cz, "ppl", json!({"from": 1, "to": 2}))).await;
    let range = estimate(cz).await;
    assert_eq!(range["from"], in_checkout(1).await["from"], "the fastest");
    assert_eq!(range["to"], five_to_seven["to"], "the slowest");
    assert_eq!(promise(cz, "cs").await, seven, "the slowest");

    let mut light = method(cz, "ppl", json!({"from": 1, "to": 2}));
    light["weight_tiers"] = json!([{"up_to_g": 1, "price_minor": 100}]);
    save(&fast, light).await;
    sql("UPDATE variants SET weight_g = 5000").await;
    assert_eq!(estimate(cz).await, five_to_seven, "too heavy for PPL");

    save(&fast, method(cz, "ppl", Value::Null)).await;
    assert_eq!(estimate(cz).await, Value::Null, "PPL has no time");
    assert_eq!(promise(cz, "cs").await, "", "PPL has no time");
    let mut off = method(cz, "ppl", Value::Null);
    off["active"] = json!(false);
    save(&fast, off).await;
    assert_eq!(estimate(cz).await, five_to_seven, "PPL is off");
    save(&fast, method(cz, "ppl", json!({"from": 1, "to": 2}))).await;
    let purges = async || -> i64 {
        let sent = "SELECT count(*) FROM queue.outbox WHERE type = 'shipping_method.changed'";
        sqlx::query_scalar(sent).fetch_one(&db).await.unwrap()
    };
    assert_eq!(purges().await, 8, "one for each save, the setup's included");
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let ppl = commerce::carriers::CarrierKind::Ppl;
    commerce::modules::accounts::set_enabled(&mut tx, "t", ppl, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(purges().await, 9, "one for the account");
    assert_eq!(estimate(cz).await, five_to_seven, "the PPL account is off");

    let mut up_to_5_kg = method(cz, "packeta_pickup", slow);
    up_to_5_kg["weight_tiers"] = json!([{"up_to_g": 5000, "price_minor": 100}]);
    save(&pickup, up_to_5_kg).await;
    sql("UPDATE variants SET weight_g = 8000 WHERE is_default").await;
    assert_eq!(estimate(cz).await, Value::Null, "one in stock is too heavy");
    sql("UPDATE inventory_levels SET on_hand = 0
         WHERE variant_id IN (SELECT id FROM variants WHERE is_default)")
    .await;
    assert_eq!(
        estimate(cz).await,
        five_to_seven,
        "the heavy one is sold out"
    );

    sql("UPDATE inventory_levels SET on_hand = 0, allow_backorder = true").await;
    assert_eq!(estimate(cz).await, Value::Null, "waits for the supplier");
    sql("UPDATE inventory_levels SET allow_backorder = false").await;
    assert_eq!(estimate(cz).await, Value::Null, "sold out");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_admin_sets_the_dispatch_calendar(db: PgPool) {
    const PATH: &str = "/admin/v1/dispatch-calendar";
    let c = setup(db).await;
    let unset = json!({"weekdays": [1, 2, 3, 4, 5], "cutoff": null, "closed_days": []});
    let (status, body) = c.owner(Call::get(PATH)).await;
    assert_eq!((status, &body), (StatusCode::OK, &unset));

    let tomorrow = commerce::invoicing::prague::date(Utc::now()) + chrono::Days::new(1);
    let input = json!({"weekdays": [5, 1, 1], "cutoff": "14:00", "closed_days": [tomorrow]});
    let (status, saved) = c.owner(Call::put(PATH, input)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let expected = json!({"weekdays": [1, 5], "cutoff": "14:00:00", "closed_days": [tomorrow]});
    assert_eq!(saved, expected);
    assert_eq!(c.owner(Call::get(PATH)).await.1, expected);

    let far = tomorrow + chrono::Days::new(5 * 366);
    for bad in [
        json!({"weekdays": [], "cutoff": null, "closed_days": []}),
        json!({"weekdays": [8], "cutoff": null, "closed_days": []}),
        json!({"weekdays": [1], "cutoff": null, "closed_days": [far]}),
        json!({"weekdays": [1], "cutoff": "25:00", "closed_days": []}),
    ] {
        let (status, body) = c.owner(Call::put(PATH, bad)).await;
        assert!(status.is_client_error(), "{body}");
    }
    assert_eq!(c.owner(Call::get(PATH)).await.1, expected, "kept");
    let (status, _) = c.owner(Call::put(PATH, unset.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c.owner(Call::get(PATH)).await.1, unset);
}
