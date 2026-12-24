use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use commerce::payments::bank::{self, BankAccountInput};
use commerce::payments::stripe::{self, Stripe};
use commerce::payments::{MethodKind, Outcome, PaymentMethodInput, Payments};
use commerce::shipping::{Carrier, ShippingMethodInput, WeightTier};
use platform::config::{StripeConfig, StripeMode};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

#[derive(Clone, Default)]
struct StripeStub {
    intents: Arc<Mutex<HashMap<String, &'static str>>>,
    keys: Arc<Mutex<HashMap<String, String>>>,
    held: Arc<tokio::sync::RwLock<()>>,
    trouble: Arc<Mutex<Option<Trouble>>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Trouble {
    CancelsWithoutAnswer,
    Down,
}

impl StripeStub {
    async fn client(&self) -> Stripe {
        type Answer = (StatusCode, Json<Value>);
        let intent = |id: &str, status: &str| -> Answer {
            (StatusCode::OK, Json(json!({"id": id, "status": status})))
        };
        let (create, get, cancel) = (self.clone(), self.clone(), self.clone());
        let router = axum::Router::new()
            .route(
                "/v1/payment_intents",
                axum::routing::post(async move |headers: HeaderMap| {
                    let id = {
                        let key = headers["idempotency-key"].to_str().unwrap().to_owned();
                        let mut keys = create.keys.lock().unwrap();
                        let next = format!("pi_{}", keys.len() + 1);
                        let id = keys.entry(key).or_insert(next).clone();
                        create.becomes(&id, "requires_payment_method");
                        id
                    };
                    drop(create.held.read().await);
                    intent(&id, "requires_payment_method")
                }),
            )
            .route(
                "/v1/payment_intents/{id}",
                axum::routing::get(async move |Path(id): Path<String>| {
                    if *get.trouble.lock().unwrap() == Some(Trouble::Down) {
                        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
                    }
                    intent(&id, get.status(&id))
                }),
            )
            .route(
                "/v1/payment_intents/{id}/cancel",
                axum::routing::post(async move |Path(id): Path<String>| {
                    let trouble = *cancel.trouble.lock().unwrap();
                    if trouble == Some(Trouble::CancelsWithoutAnswer) {
                        cancel.becomes(&id, "canceled");
                    }
                    if trouble.is_some() {
                        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
                    }
                    if cancel.status(&id) != "requires_payment_method" {
                        let code = json!({"error": {"code": "payment_intent_unexpected_state"}});
                        return (StatusCode::BAD_REQUEST, Json(code));
                    }
                    cancel.becomes(&id, "canceled");
                    intent(&id, "canceled")
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Stripe::new(
            &StripeConfig {
                mode: StripeMode::Simulator,
                api_url: url.parse().unwrap(),
                secret_key: "sk_test_x".into(),
                publishable_key: None,
                webhook_secret: STRIPE_WEBHOOK_SECRET.into(),
            },
            reqwest::Client::new(),
        )
    }

    fn status(&self, id: &str) -> &'static str {
        self.intents.lock().unwrap()[id]
    }

    fn becomes(&self, id: &str, status: &'static str) {
        self.intents.lock().unwrap().insert(id.into(), status);
    }
}

struct Ctx {
    stripe: StripeStub,
    s: api::AppState,
    shop: Shop,
    runtime: PgPool,
    home: Uuid,
    staff: String,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "edit").await;
    let stripe = StripeStub::default();
    let mut s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    s.checkout = Arc::new(commerce::checkout::Settings {
        payments: Payments {
            stripe: Some(stripe.client().await),
            ..s.checkout.payments.clone()
        },
        packeta: None,
    });
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let home = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PacketaHome,
            name_i18n: [("cs".to_owned(), "Domů".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 7900,
            free_over_minor: None,
            weight_tiers: vec![WeightTier {
                up_to_g: 5_000,
                price_minor: 7900,
            }],
            cod_allowed: true,
            cod_fee_minor: 3900,
            active: true,
            position: 0,
            counter_recording_confirmed: false,
        },
    )
    .await
    .unwrap()
    .id;
    bank::configure_account(
        &mut tx,
        "t",
        None,
        shop.cz,
        &BankAccountInput {
            iban: Some("CZ6508000000192000145399".into()),
            bic: None,
            account_name: Some("Demo s.r.o.".into()),
            fio_token: None,
            clear_fio_token: false,
            account_id: None,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO stripe_accounts (tenant_id, account_id, livemode, charges_enabled,
             details_submitted, card_payments) VALUES ($1, 'acct_1', false, true, true, 'active')",
    )
    .bind(shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE variants SET weight_g = 1000")
        .execute(&mut *tx)
        .await
        .unwrap();
    for kind in [
        MethodKind::Stripe,
        MethodKind::BankTransfer,
        MethodKind::Cod,
    ] {
        commerce::payments::configure(
            &mut tx,
            "t",
            &s.checkout.payments,
            shop.cz,
            kind,
            &PaymentMethodInput {
                enabled: Some(true),
                position: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    commerce::content::legal::put_entity(
        &mut tx,
        "t",
        &commerce::content::legal::LegalEntity {
            company_name: "Demo s.r.o.".into(),
            company_id: "12345678".into(),
            street: "Dlouhá 1".into(),
            city: "Praha".into(),
            postal_code: "110 00".into(),
            country: "CZ".into(),
            email: "shop@example.test".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    testkit::staff(&runtime, shop.tenant, "employee", "staff").await;
    Ctx {
        stripe,
        s,
        shop,
        runtime,
        home,
        staff: sign(&claims("employee")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn sf(&self, call: Call<'_>) -> (Value, axum::response::Response) {
        let (status, body, res) = call
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.cz.to_string())
            .header("x-shop-origin", self.shop.origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.s)
            .await;
        assert!(status.is_success(), "{status} {body}");
        (body, res)
    }

    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.staff)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }
    async fn place(&self, method: &str, quantity: i32) -> Uuid {
        let (_, res) = self.sf(Call::post("/storefront/v1/cart", json!({}))).await;
        let shop_token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        self.sf(Call::post(
            "/storefront/v1/cart/lines",
            json!({"variant_id": self.shop.variants[0], "quantity": quantity}),
        )
        .header("x-cart-token", shop_token.clone()))
            .await;
        let (body, _) = self
            .sf(Call::post("/storefront/v1/cart/handoff", json!({}))
                .header("x-cart-token", shop_token))
            .await;
        let (body, _) = self
            .sf(Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": body["token"]}),
            ))
            .await;
        let cart = body["cart_token"].as_str().unwrap().to_owned();
        let mut view = Value::Null;
        for (path, body) in [
            ("contact", json!({"email": "jana@example.test"})),
            (
                "addresses",
                json!({"billing": {"name": "Jana", "street": "Dlouhá 12", "city": "Praha",
                                   "postal_code": "110 00", "country": "CZ"}}),
            ),
            ("shipping", json!({"method_id": self.home})),
            ("payment", json!({"method": method})),
        ] {
            let path = format!("/storefront/v1/checkout/{path}");
            view = self
                .sf(Call::put(&path, body).header("x-cart-token", cart.clone()))
                .await
                .0;
        }
        self.sf(Call::post(
            "/storefront/v1/checkout/place-order",
            json!({
                "version": view["cart"]["version"],
                "total_minor": view["totals"]["total"]["amount_minor"],
                "accept_terms": true, "accept_withdrawal": true,
            }),
        )
        .header("x-cart-token", cart)
        .key(&Uuid::now_v7().to_string()))
            .await;
        let (_, orders) = self.admin(Call::get("/admin/v1/orders")).await;
        orders["items"][0]["id"].as_str().unwrap().parse().unwrap()
    }

    async fn order(&self, id: Uuid) -> Value {
        let (status, body) = self
            .admin(Call::get(&format!("/admin/v1/orders/{id}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn preview(&self, id: Uuid, changes: &Value) -> (StatusCode, Value) {
        self.admin(Call::post(
            &format!("/admin/v1/orders/{id}/edits/preview"),
            changes.clone(),
        ))
        .await
    }
    async fn confirm(
        &self,
        id: Uuid,
        changes: &Value,
        shown: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let body = json!({
            "changes": changes,
            "old_total_minor": shown["old_total"]["amount_minor"],
            "new_total_minor": shown["new_total"]["amount_minor"],
        });
        self.admin(Call::post(&format!("/admin/v1/orders/{id}/edits"), body).key(key))
            .await
    }
    async fn change(&self, id: Uuid, changes: Value) -> Value {
        let (status, shown) = self.preview(id, &changes).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let key = Uuid::now_v7().to_string();
        let (status, body) = self.confirm(id, &changes, &shown, &key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, shown);
        self.order(id).await
    }

    async fn start_payment(&self, order: &Value) -> Uuid {
        let attempt = last_attempt(order);
        let payments = &self.s.checkout.payments;
        commerce::payments::init(&self.runtime, self.shop.tenant, payments, attempt, "/o/x")
            .await
            .unwrap();
        attempt
    }

    async fn stripe_reports_success(&self, attempt: Uuid) {
        let client = self.s.checkout.payments.stripe.as_ref().unwrap();
        let (db, tenant) = (&self.runtime, self.shop.tenant);
        stripe::simulate_payment(db, client, tenant, attempt, Outcome::Succeeded)
            .await
            .unwrap();
        let events: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM platform.provider_events WHERE processed_at IS NULL",
        )
        .fetch_all(db)
        .await
        .unwrap();
        for id in events {
            stripe::process_event(db, id).await.unwrap();
        }
    }

    async fn invoice_total(&self, id: Uuid) -> (usize, i64) {
        let rates = commerce::invoicing::Rates {
            http: reqwest::Client::new(),
            url: "http://127.0.0.1:1/cnb".into(),
        };
        let (db, tenant) = (&self.runtime, self.shop.tenant);
        let issued = commerce::invoicing::issue(db, &rates, tenant, id, chrono::Utc::now())
            .await
            .unwrap();
        let commerce::invoicing::Issued::New(invoice) = issued else {
            panic!("{issued:?}");
        };
        let mut tx = platform::db::tenant_tx(db, tenant).await.unwrap();
        let doc = commerce::invoicing::get(&mut tx, invoice).await.unwrap().1;
        (doc.lines.len(), doc.totals.gross_minor)
    }

    async fn price(&self, variant: usize, amount: i64) {
        let price = [(self.shop.variants[variant], amount)];
        testkit::pricing::set_prices(&self.runtime, self.shop.tenant, self.shop.czk, &price).await;
    }

    async fn carts(&self, db: &PgPool) -> [i64; 2] {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let carts = sqlx::query_scalar("SELECT count(*) FROM carts")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let events =
            sqlx::query_scalar("SELECT count(*) FROM queue.outbox WHERE type = 'cart.changed'")
                .fetch_one(db)
                .await
                .unwrap();
        [carts, events]
    }

    async fn sql(&self, sql: &'static str, order: Uuid) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql)
            .bind(order)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn reserved(&self) -> [i32; 2] {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let mut out = [0; 2];
        for (n, v) in out.iter_mut().zip(self.shop.variants) {
            *n = commerce::inventory::get(&mut tx, v).await.unwrap().reserved;
        }
        out
    }
}
fn last_attempt(order: &Value) -> Uuid {
    let attempts = order["attempts"].as_array().unwrap();
    attempts.last().unwrap()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

fn line_id(order: &Value, line: usize) -> &Value {
    &order["order"]["lines"][line]["id"]
}

fn lines(order: &Value) -> Vec<[i64; 3]> {
    order["order"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            [
                l["quantity"].as_i64().unwrap(),
                l["unit_price"]["amount_minor"].as_i64().unwrap(),
                l["total"]["amount_minor"].as_i64().unwrap(),
            ]
        })
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_added_item_raises_the_bank_transfer_and_reserves_stock(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer", 1).await;
    let before = c.order(id).await;
    assert_eq!(c.reserved().await, [1, 0]);

    let changes = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 2}]});
    let (status, shown) = c.preview(id, &changes).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["old_total"]["amount_minor"], 20_800);
    assert_eq!(shown["new_total"]["amount_minor"], 50_600);
    assert_eq!(shown["difference"]["amount_minor"], 29_800);
    assert_eq!(c.order(id).await["order"], before["order"]);
    assert_eq!(c.reserved().await, [1, 0]);

    let (status, body) = c.confirm(id, &changes, &shown, "k1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = c.order(id).await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [2, 14_900, 29_800]]);
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(c.reserved().await, [1, 2]);
    let (old, new) = (
        &before["order"]["payment"]["bank_transfer"],
        &after["order"]["payment"]["bank_transfer"],
    );
    assert_eq!(new["amount"]["amount_minor"], 50_600);
    assert_eq!(new["variable_symbol"], old["variable_symbol"]);
    assert_ne!(new["qr_svg"], old["qr_svg"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_card_order_is_paid_once_with_the_new_total(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 2).await;
    let before = c.order(id).await;
    let old = last_attempt(&before);
    let after = c
        .change(
            id,
            json!({"lines": [{"order_line_id": line_id(&before, 0), "quantity": 1}],
                   "add": [{"variant_id": c.shop.variants[1], "quantity": 1}]}),
        )
        .await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [1, 14_900, 14_900]]);
    assert_eq!(c.reserved().await, [1, 1]);
    assert_eq!(c.stripe.status("pi_1"), "canceled");
    let left = after["order"]["payment"]["expires_at"].as_str().unwrap();
    let left = left.parse::<chrono::DateTime<chrono::Utc>>().unwrap() - chrono::Utc::now();
    assert_eq!(left.num_hours(), 7 * 24 - 1);

    c.stripe_reports_success(old).await;
    let late = c.order(id).await;
    assert_eq!(late["order"]["payment"]["status"], "unpaid");
    assert_eq!(late["order"]["status"], "pending");
    assert_eq!(late["order"]["exception"], "late_payment");

    let new = c.start_payment(&after).await;
    assert_ne!(new, old);
    c.stripe_reports_success(new).await;
    let paid = c.order(id).await;
    assert_eq!(paid["order"]["payment"]["status"], "paid");
    assert_eq!(paid["attempts"][1]["amount_minor"], 35_700);
    assert_eq!(c.invoice_total(id).await, (3, 35_700));
    let (status, body) = c
        .preview(id, &json!({"add": [{"variant_id": c.shop.variants[1]}]}))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("order_paid"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_card_payment_that_is_going_through_stops_the_change(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 1).await;
    let before = c.order(id).await;
    let changes = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 1}]});
    let (_, shown) = c.preview(id, &changes).await;
    c.stripe.becomes("pi_1", "processing");
    let (status, body) = c.confirm(id, &changes, &shown, "k").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "payment_in_progress");
    assert_eq!(c.order(id).await, before);
    assert_eq!(c.reserved().await, [1, 0]);

    c.stripe.becomes("pi_1", "canceled");
    let (status, body) = c.confirm(id, &changes, &shown, "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.order(id).await["order"]["total"]["amount_minor"], 35_700);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_card_attempt_is_closed_too(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 1).await;
    let before = c.order(id).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    commerce::payments::apply_outcome(&mut tx, last_attempt(&before), Outcome::Failed, "stripe")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let after = c
        .change(id, json!({"add": [{"variant_id": c.shop.variants[1]}]}))
        .await;
    assert_eq!(c.stripe.status("pi_1"), "canceled");
    assert_eq!(after["order"]["payment"]["status"], "unpaid");
    let new = c.start_payment(&after).await;
    c.stripe_reports_success(new).await;
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "paid");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_swap_for_the_same_money_keeps_the_payment_request(db: PgPool) {
    let c = setup(db).await;
    c.price(1, 12_900).await;
    let id = c.place("stripe", 1).await;
    let before = c.order(id).await;
    let after = c
        .change(
            id,
            json!({"lines": [{"order_line_id": line_id(&before, 0), "quantity": 0}],
                   "add": [{"variant_id": c.shop.variants[1], "quantity": 1}]}),
        )
        .await;
    assert_eq!(c.reserved().await, [0, 1]);
    assert_eq!(c.stripe.status("pi_1"), "requires_payment_method");
    assert_eq!(last_attempt(&after), last_attempt(&before));
    c.sql(
        "UPDATE orders SET payment_expires_at = payment_expires_at - interval '2 hours'
         WHERE id = $1",
        id,
    )
    .await;
    c.sql(
        "UPDATE payment_attempts SET expires_at = expires_at - interval '2 hours'
         WHERE order_id = $1",
        id,
    )
    .await;
    let later = c.order(id).await;
    assert_eq!(
        later["order"]["payment"]["expires_at"],
        later["attempts"][0]["expires_at"]
    );
    let same = c.start_payment(&later).await;
    c.stripe_reports_success(same).await;
    let paid = c.order(id).await;
    assert_eq!(paid["order"]["payment"]["status"], "paid");
    assert_eq!(paid["order"]["exception"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_answer_stripe_never_gives_is_not_taken_for_a_cancellation(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 1).await;
    let before = c.order(id).await;
    let changes = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    let (_, shown) = c.preview(id, &changes).await;
    *c.stripe.trouble.lock().unwrap() = Some(Trouble::Down);
    let (status, _) = c.confirm(id, &changes, &shown, "k").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(c.order(id).await, before);
    *c.stripe.trouble.lock().unwrap() = Some(Trouble::CancelsWithoutAnswer);
    let (status, body) = c.confirm(id, &changes, &shown, "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn pricing_a_change_leaves_no_cart_behind(db: PgPool) {
    let c = setup(db.clone()).await;
    let id = c.place("bank_transfer", 1).await;
    let carts = c.carts(&db).await;
    let changes = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    let (_, shown) = c.preview(id, &changes).await;
    assert_eq!(c.carts(&db).await, carts);
    c.price(1, 15_900).await;
    let (status, refused) = c.confirm(id, &changes, &shown, "k1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["preview"], c.preview(id, &changes).await.1);
    assert_eq!(c.carts(&db).await, carts);
    let (status, _) = c.confirm(id, &changes, &refused["preview"], "k2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c.carts(&db).await, carts);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_tabs_open_the_same_card_payment(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 1).await;
    let order = c
        .change(id, json!({"add": [{"variant_id": c.shop.variants[1]}]}))
        .await;
    let (first, second) = tokio::join!(c.start_payment(&order), c.start_payment(&order));
    assert_eq!(first, second);
    assert_eq!(c.stripe.intents.lock().unwrap().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_delivery_collects_the_new_total_until_a_label_exists(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("cod", 3).await;
    let before = c.order(id).await;
    let after = c
        .change(
            id,
            json!({"lines": [{"order_line_id": line_id(&before, 0), "quantity": 1}]}),
        )
        .await;
    assert_eq!(after["order"]["status"], "confirmed");
    assert_eq!(after["order"]["total"]["amount_minor"], 24_700);
    assert_eq!(after["order"]["payment"]["expires_at"], Value::Null);
    assert_eq!(after["attempts"][0]["amount_minor"], 24_700);
    assert_eq!(after["order"]["charges"].as_array().unwrap().len(), 2);
    assert_eq!(c.reserved().await, [1, 0]);

    c.price(0, 9_900).await;
    let after = c
        .change(
            id,
            json!({"lines": [{"order_line_id": line_id(&before, 0), "quantity": 2}]}),
        )
        .await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [1, 9_900, 9_900]]);
    assert_eq!(c.reserved().await, [2, 0]);

    let changes = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    for (sql, code) in [
        (
            "INSERT INTO shipments (tenant_id, order_id, carrier, status, created_by)
             SELECT tenant_id, id, 'packeta_home', 'label_created', 't' FROM orders WHERE id = $1",
            "label_exists",
        ),
        (
            "UPDATE orders SET status = 'shipped' WHERE id = $1",
            "order_shipped",
        ),
        (
            "UPDATE orders SET status = 'cancelled' WHERE id = $1",
            "order_cancelled",
        ),
        (
            "UPDATE orders SET status = 'confirmed', payment_status = 'paid' WHERE id = $1",
            "order_paid",
        ),
    ] {
        c.sql(sql, id).await;
        let (status, body) = c.preview(id, &changes).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!(code))
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn confirming_twice_makes_one_change(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer", 1).await;
    let changes = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 1}]});
    let (_, shown) = c.preview(id, &changes).await;
    let (first, second) = tokio::join!(
        c.confirm(id, &changes, &shown, "same"),
        c.confirm(id, &changes, &shown, "same")
    );
    assert_eq!(first, (StatusCode::OK, shown.clone()));
    assert_eq!(second, first);
    let (status, body) = c.confirm(id, &changes, &shown, "other").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("order_changed"))
    );
    let order = c.order(id).await;
    assert_eq!(lines(&order).len(), 2);
    assert_eq!(c.reserved().await, [1, 1]);
    let changed: Vec<&Value> = order["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "items_changed")
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["actor"], "employee");
    assert_eq!(changed[0]["data"]["old_total_minor"], 20_800);
    assert_eq!(changed[0]["data"]["new_total_minor"], 35_700);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_price_or_missing_stock_refuses_the_change_staff_confirmed(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer", 1).await;
    let before = c.order(id).await;
    let changes = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 2}]});
    let (_, shown) = c.preview(id, &changes).await;
    c.price(1, 15_900).await;
    let (status, body) = c.confirm(id, &changes, &shown, "k1").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("order_changed"))
    );
    assert_eq!(body["preview"]["new_total"]["amount_minor"], 52_600);
    assert_eq!(c.order(id).await, before);

    c.sql(
        "UPDATE inventory_levels SET on_hand = 1 WHERE variant_id <>
             (SELECT variant_id FROM order_lines WHERE order_id = $1)",
        id,
    )
    .await;
    let (status, body) = c.confirm(id, &changes, &body["preview"], "k2").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("insufficient_stock"))
    );
    assert_eq!(body["detail"], "only 1 in stock");
    assert_eq!(c.order(id).await, before);
    assert_eq!(c.reserved().await, [1, 0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn changes_that_make_no_sense_are_refused(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.runtime, "other").await;
    let id = c.place("cod", 1).await;
    let order = c.order(id).await;
    let line = line_id(&order, 0);
    for (changes, status, code) in [
        (
            json!({"lines": [{"order_line_id": line, "quantity": 0}]}),
            StatusCode::CONFLICT,
            "last_item",
        ),
        (
            json!({"lines": [{"order_line_id": line, "quantity": 1}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "nothing_to_change",
        ),
        (
            json!({"add": [{"variant_id": other.variants[0]}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_variant",
        ),
        (
            json!({"add": [{"variant_id": Uuid::now_v7()}]}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_variant",
        ),
        (
            json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 5}]}),
            StatusCode::CONFLICT,
            "shipping_unavailable",
        ),
    ] {
        let (got, body) = c.preview(id, &changes).await;
        assert_eq!((got, &body["code"]), (status, &json!(code)), "{changes}");
    }
    c.sql(
        "UPDATE markets SET currency = 'EUR',
             price_list_id = (SELECT id FROM price_lists WHERE code = 'eur')
         WHERE id = (SELECT market_id FROM orders WHERE id = $1)",
        id,
    )
    .await;
    let (_, body) = c
        .preview(id, &json!({"add": [{"variant_id": c.shop.variants[1]}]}))
        .await;
    assert_eq!(body["code"], "currency_changed");
    testkit::staff(&c.runtime, other.tenant, "employee", "staff").await;
    let (status, body, _) = Call::post(
        &format!("/admin/v1/orders/{id}/edits/preview"),
        json!({"add": [{"variant_id": other.variants[0]}]}),
    )
    .token(&c.staff)
    .tenant(other.tenant)
    .send(&c.s)
    .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::NOT_FOUND, &json!("not_found"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_opened_during_the_change_gets_no_request_for_the_old_total(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe", 1).await;
    let add = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    let replaced = last_attempt(&c.change(id, add.clone()).await);
    let answering = c.stripe.held.write().await;
    let payments = &c.s.checkout.payments;
    let opened = commerce::payments::init(&c.runtime, c.shop.tenant, payments, replaced, "/o/x");
    let (opened, _) = tokio::join!(opened, async {
        while c.stripe.intents.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        c.change(id, add).await;
        drop(answering);
    });
    assert_eq!(opened.unwrap_err().code(), "attempt_not_pending");
}
