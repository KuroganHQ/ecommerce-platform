use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use commerce::payments::bank::{self, BankAccountInput};
use commerce::payments::stripe::{self, Stripe};
use commerce::payments::{Outcome, Payments};
use platform::config::{StripeConfig, StripeMode};
use platform::db::TenantTx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::besteron_stand_in::BesteronStub;
use crate::common::*;
use crate::gopay_stand_in::GopayStub;
use crate::payments;
use crate::paypal_stand_in::PaypalStub;
use crate::payu_stand_in::PayuStub;
use crate::tatrapay_stand_in::TatraStub;

#[derive(Clone, Default)]
pub(crate) struct StripeStub {
    pub(crate) refunds_are: Arc<Mutex<&'static str>>,
    pub(crate) refunds: Arc<Mutex<HashMap<String, i64>>>,
    pub(crate) refunds_of_intent_are: Arc<Mutex<Option<(&'static str, &'static str)>>>,
    intents: Arc<Mutex<HashMap<String, &'static str>>>,
    pub(crate) keys: Arc<Mutex<HashMap<String, String>>>,
    pub(crate) starts: Arc<Mutex<usize>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) cancels: Arc<Mutex<usize>>,
    pub(crate) bodies: Arc<Mutex<Vec<(String, String)>>>,
    pub(crate) refused_param: Arc<Mutex<Option<&'static str>>>,
    pub(crate) hosts: Arc<Mutex<Vec<String>>>,
    pub(crate) refused_host: Arc<Mutex<Option<&'static str>>>,
    pub(crate) without_certificate: Arc<Mutex<Vec<&'static str>>>,
    pub(crate) disabled_host: Arc<Mutex<Option<&'static str>>>,
    pub(crate) hosts_with_wallets: Arc<Mutex<Vec<String>>>,
    pub(crate) validated: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trouble {
    CancelsWithoutAnswer,
    Down,
    Slow,
}

pub(crate) const SLOW: std::time::Duration = std::time::Duration::from_secs(11);

impl StripeStub {
    pub(crate) async fn client(&self, mode: StripeMode) -> Stripe {
        type Answer = (StatusCode, Json<Value>);
        let intent = |id: &str, status: &str| -> Answer {
            let secret = format!("{id}_secret");
            let body = json!({"id": id, "status": status, "client_secret": secret});
            (StatusCode::OK, Json(body))
        };
        let (listed, added) = (self.clone(), self.clone());
        let (create, get, cancel) = (self.clone(), self.clone(), self.clone());
        let (known, sent, validated) = (self.clone(), self.clone(), self.clone());
        let router = axum::Router::new()
            .route(
                "/v1/payment_intents",
                axum::routing::post(async move |headers: HeaderMap, body: String| {
                    let key = headers["idempotency-key"].to_str().unwrap().to_owned();
                    let refused = create
                        .refused_param
                        .lock()
                        .unwrap()
                        .filter(|p| body.contains(p));
                    create.bodies.lock().unwrap().push((key.clone(), body));
                    if let Some(param) = refused {
                        let error = json!({"error": {"type": "invalid_request_error",
                            "code": "parameter_unknown", "param": param}});
                        return (StatusCode::BAD_REQUEST, Json(error));
                    }
                    let id = {
                        let mut keys = create.keys.lock().unwrap();
                        let next = format!("pi_{}", keys.len() + 1);
                        let id = keys.entry(key).or_insert(next).clone();
                        create.becomes(&id, "requires_payment_method");
                        id
                    };
                    *create.starts.lock().unwrap() += 1;
                    drop(create.held.read().await);
                    intent(&id, "requires_payment_method")
                }),
            )
            .route(
                "/v1/payment_intents/{id}",
                axum::routing::get(async move |Path(id): Path<String>| {
                    if matches!(
                        *get.trouble.lock().unwrap(),
                        Some(Trouble::Down | Trouble::Slow)
                    ) {
                        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
                    }
                    (StatusCode::OK, Json(get.known(&id)))
                }),
            )
            .route(
                "/v1/accounts/{id}",
                axum::routing::get(async || {
                    Json(json!({"charges_enabled": true, "details_submitted": true,
                        "capabilities": {"card_payments": "active", "blik_payments": "active"}}))
                }),
            )
            .route(
                "/v1/payment_method_domains",
                axum::routing::get(async move || listed.known_hosts())
                    .post(async move |body: String| added.add_host(&body)),
            )
            .route(
                "/v1/payment_method_domains/{id}/validate",
                axum::routing::post(async move |Path(id): Path<String>| {
                    let host = id.strip_prefix("pmd_").unwrap();
                    validated.validated.lock().unwrap().push(host.into());
                    Json(validated.look_at(host))
                }),
            )
            .route(
                "/v1/refunds",
                axum::routing::get(async move || known.known_refunds())
                    .post(async move |body: String| sent.refund(&body)),
            )
            .route(
                "/v1/payment_intents/{id}/cancel",
                axum::routing::post(async move |Path(id): Path<String>| {
                    *cancel.cancels.lock().unwrap() += 1;
                    let trouble = *cancel.trouble.lock().unwrap();
                    if trouble == Some(Trouble::CancelsWithoutAnswer) {
                        cancel.becomes(&id, "canceled");
                    }
                    if trouble == Some(Trouble::Slow) {
                        tokio::time::sleep(SLOW).await;
                    }
                    if trouble.is_some() {
                        return (StatusCode::BAD_GATEWAY, Json(Value::Null));
                    }
                    if cancel.status(&id) != "requires_payment_method" {
                        let code = json!({"error": {"code": "payment_intent_unexpected_state"}});
                        return (StatusCode::BAD_REQUEST, Json(code));
                    }
                    cancel.becomes(&id, "canceled");
                    drop(cancel.held.read().await);
                    intent(&id, "canceled")
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Stripe::new(
            &StripeConfig {
                mode,
                api_url: url.parse().unwrap(),
                secret_key: "sk_test_x".into(),
                publishable_key: Some("pk_test_x".into()),
                webhook_secret: STRIPE_WEBHOOK_SECRET.into(),
            },
            reqwest::Client::new(),
        )
    }

    fn known(&self, id: &str) -> Value {
        let keys = self.keys.lock().unwrap();
        let (key, _) = keys.iter().find(|(_, known)| *known == id).unwrap();
        let bodies = self.bodies.lock().unwrap();
        let (_, body) = bodies.iter().rfind(|(sent, _)| sent == key).unwrap();
        let field = |name: &str| {
            let mut fields = body.split('&').filter_map(|f| f.split_once('='));
            fields.find(|(k, _)| k.contains(name)).unwrap().1.to_owned()
        };
        json!({"object": "payment_intent", "id": id, "status": self.status(id),
               "client_secret": format!("{id}_secret"), "livemode": false,
               "amount": field("amount").parse::<i64>().unwrap(), "currency": field("currency"),
               "metadata": {"attempt_id": field("attempt_id")}})
    }

    fn known_hosts(&self) -> Json<Value> {
        let hosts = self.hosts.lock().unwrap();
        let known = hosts.iter().map(|h| self.host(h));
        Json(json!({"data": known.collect::<Vec<_>>(), "has_more": false}))
    }

    fn add_host(&self, body: &str) -> (StatusCode, Json<Value>) {
        let host = body.strip_prefix("domain_name=").unwrap().to_owned();
        if *self.refused_host.lock().unwrap() == Some(host.as_str()) {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        let mut hosts = self.hosts.lock().unwrap();
        assert!(!hosts.contains(&host), "{host} is registered twice");
        hosts.push(host.clone());
        (StatusCode::OK, Json(self.look_at(&host)))
    }

    fn host(&self, host: &str) -> Value {
        let active = self.hosts_with_wallets.lock().unwrap();
        let status = ["inactive", "active"][usize::from(active.iter().any(|h| h == host))];
        json!({"id": format!("pmd_{host}"), "domain_name": host,
            "enabled": *self.disabled_host.lock().unwrap() != Some(host),
            "apple_pay": {"status": status}, "google_pay": {"status": "active"}})
    }

    fn look_at(&self, host: &str) -> Value {
        if !self.without_certificate.lock().unwrap().contains(&host) {
            self.hosts_with_wallets.lock().unwrap().push(host.into());
        }
        self.host(host)
    }

    fn known_refunds(&self) -> Json<Value> {
        let status = *self.refunds_are.lock().unwrap();
        let refunds = self.refunds.lock().unwrap();
        let known = refunds.keys().map(
            |id| json!({"id": format!("re_{id}"), "status": status, "metadata": {"refund_id": id}}),
        );
        Json(json!({"data": known.collect::<Vec<_>>(), "has_more": false}))
    }

    fn refund(&self, body: &str) -> (StatusCode, Json<Value>) {
        let field = |name: &str| {
            let mut fields = body.split('&').filter_map(|f| f.split_once('='));
            fields.find(|(k, _)| k.contains(name)).unwrap().1.to_owned()
        };
        let mut status = *self.refunds_are.lock().unwrap();
        if let Some((intent, instead)) = *self.refunds_of_intent_are.lock().unwrap()
            && field("payment_intent") == intent
        {
            status = instead;
        }
        if status.is_empty() {
            return (StatusCode::BAD_GATEWAY, Json(Value::Null));
        }
        if let Ok(code) = status.parse() {
            let error = json!({"error": {"code": "refund_not_made"}});
            return (StatusCode::from_u16(code).unwrap(), Json(error));
        }
        let (id, amount) = (field("refund_id"), field("amount").parse().unwrap());
        assert_eq!(
            self.refunds.lock().unwrap().insert(id.clone(), amount),
            None
        );
        let answer = json!({"id": format!("re_{id}"), "status": status});
        (StatusCode::OK, Json(answer))
    }

    pub(crate) fn status(&self, id: &str) -> &'static str {
        self.intents.lock().unwrap()[id]
    }

    pub(crate) fn becomes(&self, id: &str, status: &'static str) {
        self.intents.lock().unwrap().insert(id.into(), status);
    }
}

pub(crate) struct Ctx {
    pub(crate) stripe: StripeStub,
    pub(crate) payu: PayuStub,
    pub(crate) tatra: TatraStub,
    pub(crate) paypal: PaypalStub,
    pub(crate) besteron: BesteronStub,
    pub(crate) gopay: GopayStub,
    pub(crate) pay: payments::Ctx,
}

pub(crate) struct Placed {
    pub(crate) id: Uuid,
    pub(crate) page: String,
    pub(crate) cart: String,
}

pub(crate) async fn setup(db: PgPool) -> Ctx {
    setup_shop(db, "pay", "acct_1").await
}

pub(crate) async fn setup_shop(db: PgPool, slug: &str, stripe_account: &str) -> Ctx {
    let stripe = StripeStub::default();
    let mut pay = payments::setup_shop(db, slug).await;
    pay.s.checkout = Arc::new(commerce::checkout::Settings {
        payments: Payments {
            stripe: Some(stripe.client(StripeMode::Simulator).await),
            ..pay.s.checkout.payments.clone()
        },
        packeta: None,
    });
    let c = Ctx {
        stripe,
        payu: PayuStub::default(),
        tatra: TatraStub::default(),
        paypal: PaypalStub::default(),
        besteron: BesteronStub::default(),
        gopay: GopayStub::default(),
        pay,
    };
    let mut tx = c.tx().await;
    bank::configure_account(
        &mut tx,
        "t",
        None,
        c.pay.shop.cz,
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
             details_submitted, card_payments)
         SELECT DISTINCT tenant_id, $1, false, true, true, 'active' FROM markets",
    )
    .bind(stripe_account)
    .execute(&mut *tx)
    .await
    .unwrap();
    for sql in [
        "UPDATE variants SET weight_g = 1000",
        r#"UPDATE shipping_methods SET weight_tiers = '[{"up_to_g": 5000, "price_minor": 7900}]'"#,
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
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
    c
}

impl Ctx {
    pub(crate) async fn tx(&self) -> TenantTx {
        platform::db::tenant_tx(&self.pay.runtime, self.pay.shop.tenant)
            .await
            .unwrap()
    }

    pub(crate) async fn sql(&self, sql: &'static str, order: Uuid) {
        let mut tx = self.tx().await;
        sqlx::query(sql)
            .bind(order)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    pub(crate) fn one_more(&self) -> Value {
        json!({"add": [{"variant_id": self.pay.shop.variants[1], "quantity": 1}]})
    }

    pub(crate) async fn place(&self, method: &str) -> Placed {
        let (placed, cart) = self.pay.place(method).await;
        Placed {
            id: placed["order_id"].as_str().unwrap().parse().unwrap(),
            page: placed["confirmation_url"]
                .as_str()
                .unwrap()
                .replace("/o/", "/storefront/v1/orders/"),
            cart,
        }
    }

    pub(crate) async fn order(&self, id: Uuid) -> Value {
        let url = format!("/admin/v1/orders/{id}");
        let (status, body) = self.pay.admin(Call::get(&url), &self.pay.employee).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub(crate) async fn preview(&self, id: Uuid, changes: &Value) -> (StatusCode, Value) {
        let url = format!("/admin/v1/orders/{id}/edits/preview");
        let call = Call::post(&url, changes.clone());
        self.pay.admin(call, &self.pay.employee).await
    }

    pub(crate) async fn confirm(
        &self,
        id: Uuid,
        changes: &Value,
        shown: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let url = format!("/admin/v1/orders/{id}/edits");
        let body = json!({
            "changes": changes,
            "confirmation": shown["confirmation"],
        });
        let call = Call::post(&url, body).key(key);
        self.pay.admin(call, &self.pay.employee).await
    }

    pub(crate) async fn change(&self, id: Uuid, changes: Value) -> Value {
        let (status, shown) = self.preview(id, &changes).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let key = Uuid::now_v7().to_string();
        let (status, body) = self.confirm(id, &changes, &shown, &key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, shown);
        self.order(id).await
    }

    pub(crate) async fn refused(&self, id: Uuid, changes: &Value, status: StatusCode, code: &str) {
        let (got, body) = self.preview(id, changes).await;
        assert_eq!((got, &body["code"]), (status, &json!(code)), "{changes}");
    }

    pub(crate) async fn open_form(&self, placed: &Placed, attempt: Uuid) -> (StatusCode, Value) {
        let url = format!("{}/payment-attempts/{attempt}/init", placed.page);
        let call = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = self.pay.sf(call).await;
        (status, body)
    }

    pub(crate) async fn stripe_reports_success(&self, attempt: Uuid) {
        let client = self.pay.s.checkout.payments.stripe.as_ref().unwrap();
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        stripe::simulate_payment(db, client, tenant, attempt, Outcome::Succeeded)
            .await
            .unwrap();
        self.pay.process_events().await;
    }

    async fn invoice_total(&self, id: Uuid) -> (usize, i64) {
        let rates = commerce::invoicing::Rates {
            http: reqwest::Client::new(),
            url: "http://127.0.0.1:1/cnb".into(),
            ecb_url: "http://127.0.0.1:1/ecb".into(),
        };
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        let issued = commerce::invoicing::issue(db, &rates, tenant, id, chrono::Utc::now())
            .await
            .unwrap();
        let commerce::invoicing::Issued::New(invoice) = issued else {
            panic!("{issued:?}");
        };
        let doc = commerce::invoicing::get(&mut self.tx().await, invoice)
            .await
            .unwrap()
            .1;
        (doc.lines.len(), doc.totals.gross_minor)
    }

    pub(crate) async fn price(&self, variant: usize, amount: i64) {
        let shop = &self.pay.shop;
        let price = [(shop.variants[variant], amount)];
        testkit::pricing::set_prices(&self.pay.runtime, shop.tenant, shop.czk, &price).await;
    }

    async fn carts(&self, db: &PgPool) -> [i64; 2] {
        let count = "SELECT count(*) FROM carts";
        let events = "SELECT count(*) FROM queue.outbox WHERE type = 'cart.changed'";
        [
            sqlx::query_scalar(count)
                .fetch_one(&mut *self.tx().await)
                .await
                .unwrap(),
            sqlx::query_scalar(events).fetch_one(db).await.unwrap(),
        ]
    }

    pub(crate) async fn emails(&self) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT locale, subject, body_text FROM email_messages
             WHERE template = 'order_changed' ORDER BY created_at, id",
        )
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }

    pub(crate) async fn reserved(&self) -> [i32; 2] {
        let mut tx = self.tx().await;
        let mut out = [0; 2];
        for (n, v) in out.iter_mut().zip(self.pay.shop.variants) {
            *n = commerce::inventory::get(&mut tx, v).await.unwrap().reserved;
        }
        out
    }
}

pub(crate) async fn waiting(db: &PgPool, sessions: i64) {
    let blocked = "SELECT count(*) FROM pg_stat_activity
         WHERE datname = current_database() AND wait_event_type = 'Lock'";
    for _ in 0..1_000 {
        let now: i64 = sqlx::query_scalar(blocked).fetch_one(db).await.unwrap();
        if now >= sessions {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{sessions} sessions never waited for the order");
}

pub(crate) fn last_attempt(order: &Value) -> Uuid {
    let attempts = order["attempts"].as_array().unwrap();
    attempts.last().unwrap()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

pub(crate) fn line_id(order: &Value, line: usize) -> &Value {
    &order["order"]["lines"][line]["id"]
}

pub(crate) fn lines(order: &Value) -> Vec<[i64; 3]> {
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
    let id = c.place("bank_transfer").await.id;
    let before = c.order(id).await;
    let changes = json!({"add": [{"variant_id": c.pay.shop.variants[1], "quantity": 2}]});
    let (status, shown) = c.preview(id, &changes).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["old_total"]["amount_minor"], 20_800);
    assert_eq!(shown["new_total"]["amount_minor"], 50_600);
    assert_eq!(shown["difference"]["amount_minor"], 29_800);
    assert_eq!(c.order(id).await["order"], before["order"]);
    assert_eq!(c.reserved().await, [1, 0]);

    let after = c.change(id, changes).await;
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
    let placed = c.place("stripe").await;
    let id = placed.id;
    let old = last_attempt(&c.order(id).await);
    let after = c.change(id, c.one_more()).await;
    let new = last_attempt(&after);
    assert_ne!(new, old);
    assert_eq!(c.stripe.status("pi_1"), "canceled");
    let left = after["order"]["payment"]["expires_at"].as_str().unwrap();
    let left = left.parse::<chrono::DateTime<chrono::Utc>>().unwrap() - chrono::Utc::now();
    assert_eq!(left.num_hours(), 7 * 24 - 1);

    let (status, body) = c.open_form(&placed, old).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "attempt_not_pending");
    let page = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
    let (_, page, _) = c.pay.sf(page).await;
    assert_eq!(page["total"]["amount_minor"], 35_700);
    assert_eq!(page["payment"]["attempt"]["id"], json!(new));
    assert_eq!(page["payment"]["attempt"]["status"], "pending");
    assert_eq!(page["payment"]["can_pay"], true);
    let (status, body) = c.open_form(&placed, new).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    c.stripe_reports_success(old).await;
    let late = c.order(id).await;
    assert_eq!(late["order"]["payment"]["status"], "unpaid");
    assert_eq!(late["order"]["status"], "pending");
    assert_eq!(late["order"]["exception"], "late_payment");
    let conflict = StatusCode::CONFLICT;
    c.refused(id, &c.one_more(), conflict, "payment_exception")
        .await;

    c.stripe_reports_success(new).await;
    let paid = c.order(id).await;
    assert_eq!(paid["order"]["payment"]["status"], "paid");
    assert_eq!(paid["attempts"][1]["amount_minor"], 35_700);
    assert_eq!(c.invoice_total(id).await, (3, 35_700));
    c.refused(id, &c.one_more(), conflict, "payment_exception")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_card_payment_that_is_going_through_stops_the_change(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe").await.id;
    let before = c.order(id).await;
    let (_, shown) = c.preview(id, &c.one_more()).await;
    c.stripe.becomes("pi_1", "processing");
    let (status, body) = c.confirm(id, &c.one_more(), &shown, "k").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "payment_in_progress");
    assert_eq!(c.order(id).await, before);
    assert_eq!(c.reserved().await, [1, 0]);

    c.stripe.becomes("pi_1", "canceled");
    let (status, body) = c.confirm(id, &c.one_more(), &shown, "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_answer_stripe_never_gives_is_not_taken_for_a_cancellation(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("stripe").await.id;
    let before = c.order(id).await;
    let (_, shown) = c.preview(id, &c.one_more()).await;
    *c.stripe.trouble.lock().unwrap() = Some(Trouble::Down);
    let (status, _) = c.confirm(id, &c.one_more(), &shown, "k").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(c.order(id).await, before);
    *c.stripe.trouble.lock().unwrap() = Some(Trouble::CancelsWithoutAnswer);
    let (status, body) = c.confirm(id, &c.one_more(), &shown, "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_card_attempt_is_closed_too(db: PgPool) {
    let c = setup(db).await;
    let placed = c.place("stripe").await;
    let failed = last_attempt(&c.order(placed.id).await);
    let mut tx = c.tx().await;
    commerce::payments::apply_outcome(&mut tx, failed, Outcome::Failed, "stripe")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let after = c.change(placed.id, c.one_more()).await;
    assert_eq!(c.stripe.status("pi_1"), "canceled");
    assert_eq!(after["order"]["payment"]["status"], "unpaid");
    let (status, body) = c.open_form(&placed, last_attempt(&after)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_swap_for_the_same_money_keeps_the_payment_request(db: PgPool) {
    let c = setup(db).await;
    c.price(1, 12_900).await;
    let placed = c.place("stripe").await;
    let id = placed.id;
    let before = c.order(id).await;
    let mut swap = c.one_more();
    swap["lines"] = json!([{"order_line_id": line_id(&before, 0), "quantity": 0}]);
    let after = c.change(id, swap).await;
    assert_eq!(c.reserved().await, [0, 1]);
    assert_eq!(c.stripe.status("pi_1"), "requires_payment_method");
    assert_eq!(last_attempt(&after), last_attempt(&before));
    assert!(!c.emails().await[0].2.contains("už neplatí"));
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
    let same = last_attempt(&later);
    let (status, body) = c.open_form(&placed, same).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c.stripe_reports_success(same).await;
    let paid = c.order(id).await;
    assert_eq!(paid["order"]["payment"]["status"], "paid");
    assert_eq!(paid["order"]["exception"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_tabs_open_the_same_card_payment(db: PgPool) {
    let c = setup(db).await;
    let placed = c.place("stripe").await;
    let attempt = last_attempt(&c.change(placed.id, c.one_more()).await);
    let (first, second) =
        tokio::join!(c.open_form(&placed, attempt), c.open_form(&placed, attempt));
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(first, second);
    assert_eq!(c.stripe.intents.lock().unwrap().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_opened_during_the_change_gets_no_request_for_the_old_total(db: PgPool) {
    let c = setup(db).await;
    let placed = c.place("stripe").await;
    let replaced = last_attempt(&c.change(placed.id, c.one_more()).await);
    let answering = c.stripe.held.write().await;
    let ((status, body), ()) = tokio::join!(c.open_form(&placed, replaced), async {
        while c.stripe.intents.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        c.change(placed.id, c.one_more()).await;
        drop(answering);
    });
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "attempt_not_pending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_delivery_collects_the_new_total_until_a_label_exists(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("cod").await.id;
    let before = c.order(id).await;
    c.price(0, 9_900).await;
    let quantity = |order: &Value, line, n| json!({"lines": [{"order_line_id": line_id(order, line), "quantity": n}]});
    let more = c.change(id, quantity(&before, 0, 3)).await;
    assert_eq!(lines(&more), [[1, 12_900, 12_900], [2, 9_900, 19_800]]);
    assert_eq!(c.reserved().await, [3, 0]);
    let after = c.change(id, quantity(&more, 1, 1)).await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [1, 9_900, 9_900]]);
    assert_eq!(c.reserved().await, [2, 0]);
    assert_eq!(after["order"]["status"], "confirmed");
    assert_eq!(after["order"]["total"]["amount_minor"], 34_600);
    assert_eq!(after["order"]["payment_fee"]["amount_minor"], 3_900);
    assert_eq!(after["order"]["payment"]["expires_at"], Value::Null);
    assert_eq!(after["attempts"][0]["amount_minor"], 34_600);

    for (sql, code) in [
        (
            "INSERT INTO order_charges (tenant_id, order_id, kind, base_minor, discount_minor,
                 total_minor, tax_minor, net_minor, portions)
             SELECT tenant_id, id, 'rounding', 40, 0, 40, 0, 40, '[]' FROM orders WHERE id = $1",
            "charge_not_supported",
        ),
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
            "cash_collected",
        ),
    ] {
        c.sql(sql, id).await;
        c.refused(id, &c.one_more(), StatusCode::CONFLICT, code)
            .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn confirming_twice_makes_one_change(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer").await.id;
    let changes = c.one_more();
    let (_, shown) = c.preview(id, &changes).await;
    let (first, second) = tokio::join!(
        c.confirm(id, &changes, &shown, "same"),
        c.confirm(id, &changes, &shown, "same")
    );
    assert_eq!(first, (StatusCode::OK, shown.clone()));
    assert_eq!(second, first);
    let (status, body) = c.confirm(id, &changes, &shown, "other").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "order_changed");
    let order = c.order(id).await;
    assert_eq!(lines(&order).len(), 2);
    assert_eq!(c.reserved().await, [1, 1]);
    let mut events = order["events"].as_array().unwrap().clone();
    events.retain(|e| e["kind"] == "items_changed");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["actor"], "employee");
    assert_eq!(events[0]["data"]["old_total_minor"], 20_800);
    assert_eq!(events[0]["data"]["new_total_minor"], 35_700);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_price_or_missing_stock_refuses_the_change_and_leaves_no_cart_behind(db: PgPool) {
    let c = setup(db.clone()).await;
    let id = c.place("bank_transfer").await.id;
    let (before, carts) = (c.order(id).await, c.carts(&db).await);
    let changes = json!({"add": [{"variant_id": c.pay.shop.variants[1], "quantity": 2}]});
    let (_, shown) = c.preview(id, &changes).await;
    c.price(1, 15_900).await;
    let (status, refused) = c.confirm(id, &changes, &shown, "k1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["code"], "order_changed");
    assert_eq!(refused["preview"]["new_total"]["amount_minor"], 52_600);
    assert_eq!(refused["preview"], c.preview(id, &changes).await.1);

    let on_hand = "UPDATE inventory_levels SET on_hand = CASE on_hand WHEN 10 THEN 1 ELSE 10 END
         WHERE variant_id <> (SELECT variant_id FROM order_lines WHERE order_id = $1)";
    c.sql(on_hand, id).await;
    let (status, short) = c.confirm(id, &changes, &refused["preview"], "k2").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(short["code"], "insufficient_stock");
    assert_eq!(short["detail"], "only 1 in stock");
    assert_eq!(c.order(id).await, before);
    assert_eq!(c.reserved().await, [1, 0]);
    c.sql(on_hand, id).await;
    let (status, _) = c.confirm(id, &changes, &refused["preview"], "k3").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(c.carts(&db).await, carts);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_confirm_the_items_they_saw_and_not_only_the_totals(db: PgPool) {
    let c = setup(db).await;
    c.price(1, 12_900).await;
    let id = c.place("bank_transfer").await.id;
    let before = c.order(id).await;
    let swap = |order: &Value, to: usize| {
        json!({"lines": [{"order_line_id": line_id(order, 0), "quantity": 0}],
               "add": [{"variant_id": c.pay.shop.variants[to], "quantity": 1}]})
    };
    let (_, shown) = c.preview(id, &c.one_more()).await;
    let swapped = c.change(id, swap(&before, 1)).await;
    let (status, refused) = c.confirm(id, &c.one_more(), &shown, "k1").await;
    assert_eq!(refused["preview"]["new_total"], shown["new_total"]);
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("order_changed"))
    );
    assert_eq!(c.order(id).await, swapped);

    let both = json!({"add": [{"variant_id": c.pay.shop.variants[0], "quantity": 1},
                              {"variant_id": c.pay.shop.variants[1], "quantity": 1}]});
    let (_, shown) = c.preview(id, &both).await;
    c.price(0, 12_900 + 500).await;
    c.price(1, 12_900 - 500).await;
    let (status, refused) = c.confirm(id, &both, &shown, "k2").await;
    assert_eq!(refused["preview"]["new_total"], shown["new_total"]);
    assert_eq!(
        (status, &refused["code"]),
        (StatusCode::CONFLICT, &json!("order_changed"))
    );
    assert_eq!(c.order(id).await, swapped);
    let (status, _) = c.confirm(id, &both, &refused["preview"], "k3").await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = "../../migrations")]
async fn several_added_items_keep_the_order_staff_asked_for(db: PgPool) {
    let c = setup(db.clone()).await;
    let id = c.place("bank_transfer").await.id;
    let [first, second] = c.pay.shop.variants;
    let changes = json!({"add": [{"variant_id": second}, {"variant_id": first}]});
    sqlx::raw_sql("CREATE SEQUENCE cart_line_ids; GRANT USAGE ON cart_line_ids TO app_runtime")
        .execute(&db)
        .await
        .unwrap();
    let mut shown = Vec::new();
    for ids in [
        "ALTER TABLE cart_lines ALTER COLUMN id
         SET DEFAULT lpad(nextval('cart_line_ids')::text, 32, '0')::uuid",
        "ALTER TABLE cart_lines ALTER COLUMN id
         SET DEFAULT lpad((1000000 - nextval('cart_line_ids'))::text, 32, '0')::uuid",
    ] {
        sqlx::raw_sql(ids).execute(&db).await.unwrap();
        let (status, preview) = c.preview(id, &changes).await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        shown.push(preview);
    }
    assert_eq!(shown[0], shown[1]);
    let (status, body) = c.confirm(id, &changes, &shown[0], "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let order = c.order(id).await;
    assert_eq!(order["order"]["lines"][1]["variant_id"], json!(second));
    assert_eq!(order["order"]["lines"][2]["variant_id"], json!(first));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_order_page_shows_a_total_and_a_payment_request_that_belong_together(db: PgPool) {
    let c = setup(db.clone()).await;
    let placed = c.place("stripe").await;
    let old = last_attempt(&c.order(placed.id).await);
    let mut change = c.tx().await;
    for sql in [
        "LOCK TABLE payment_attempts IN ACCESS EXCLUSIVE MODE",
        "UPDATE orders SET total_minor = 35700",
        "UPDATE payment_attempts SET status = 'expired'",
        "INSERT INTO payment_attempts (tenant_id, order_id, method, amount_minor, currency)
         SELECT tenant_id, id, 'stripe', 35700, 'CZK' FROM orders",
    ] {
        sqlx::query(sql).execute(&mut *change).await.unwrap();
    }
    let page = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
    let ((status, page, _), ()) = tokio::join!(c.pay.sf(page), async {
        waiting(&db, 1).await;
        change.commit().await.unwrap();
    });
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"]["amount_minor"], 20_800);
    assert_eq!(page["payment"]["attempt"]["id"], json!(old));
    assert_eq!(page["payment"]["attempt"]["status"], "pending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_transfer_assigned_during_the_change_does_not_pay_the_new_total(db: PgPool) {
    let c = setup(db.clone()).await;
    let id = c.place("bank_transfer").await.id;
    let transfer = Uuid::now_v7();
    let mut tx = c.tx().await;
    let number: i64 = sqlx::query_scalar(
        "WITH sent AS (
             INSERT INTO bank_transactions (id, tenant_id, bank_account_id, bank_tx_id, booked_on,
                 amount_minor, currency, source, raw, status)
             SELECT $1, tenant_id, id, 't1', current_date, 20800, 'CZK', 'camt053', '{}', 'unmatched'
             FROM bank_accounts)
         SELECT number FROM orders",
    )
    .bind(transfer)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (_, shown) = c.preview(id, &c.one_more()).await;
    let mut busy = c.tx().await;
    sqlx::query("SELECT 1 FROM orders WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *busy)
        .await
        .unwrap();
    let assign = async {
        waiting(&db, 1).await;
        let mut tx = c.tx().await;
        let input =
            serde_json::from_value(json!({"action": "assign", "order_number": number.to_string()}));
        bank::resolve(&mut tx, "t", transfer, &input.unwrap())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let release = async {
        waiting(&db, 2).await;
        busy.rollback().await.unwrap();
    };
    let more = c.one_more();
    let ((changed, body), (), ()) =
        tokio::join!(c.confirm(id, &more, &shown, "k"), assign, release);
    assert_eq!(changed, StatusCode::OK, "{body}");
    let order = c.order(id).await;
    assert_eq!(order["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(order["order"]["payment"]["status"], "unpaid");
    let status: String = sqlx::query_scalar("SELECT status FROM bank_transactions")
        .fetch_one(&mut *c.tx().await)
        .await
        .unwrap();
    assert_eq!(status, "partial");
}

#[sqlx::test(migrations = "../../migrations")]
async fn changes_that_make_no_sense_are_refused(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.pay.runtime, "other").await;
    let id = c.place("cod").await.id;
    let order = c.order(id).await;
    let line = line_id(&order, 0);
    let (conflict, invalid) = (StatusCode::CONFLICT, StatusCode::UNPROCESSABLE_ENTITY);
    let quantity = |n: i32| json!({"lines": [{"order_line_id": line, "quantity": n}]});
    let add = |v: Uuid, n: i32| json!({"add": [{"variant_id": v, "quantity": n}]});
    for (changes, status, code) in [
        (quantity(0), conflict, "last_item"),
        (quantity(1), invalid, "nothing_to_change"),
        (add(other.variants[0], 1), invalid, "unknown_variant"),
        (add(Uuid::now_v7(), 1), invalid, "unknown_variant"),
        (
            add(c.pay.shop.variants[1], 5),
            conflict,
            "shipping_unavailable",
        ),
    ] {
        c.refused(id, &changes, status, code).await;
    }
    c.sql(
        "UPDATE markets SET currency = 'EUR',
             price_list_id = (SELECT id FROM price_lists WHERE code = 'eur')
         WHERE id = (SELECT market_id FROM orders WHERE id = $1)",
        id,
    )
    .await;
    c.refused(id, &c.one_more(), conflict, "currency_changed")
        .await;
    testkit::staff(&c.pay.runtime, other.tenant, "employee", "staff").await;
    let (status, body, _) = Call::post(
        &format!("/admin/v1/orders/{id}/edits/preview"),
        add(other.variants[0], 1),
    )
    .token(&c.pay.employee)
    .tenant(other.tenant)
    .send(&c.pay.s)
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "not_found");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_customer_gets_one_email_that_can_pay_from_any_device(db: PgPool) {
    let c = setup(db).await;
    let mut asked = Vec::new();
    for (n, (method, locale, subject, asks)) in [
        (
            "stripe",
            "cs",
            "byla změněna",
            "Dřívější výzva k platbě už neplatí",
        ),
        (
            "bank_transfer",
            "sk",
            "bola zmenená",
            "Predchádzajúca výzva na platbu už neplatí",
        ),
        ("cod", "en", "was changed", "when you collect the parcel"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = c.place(method).await.id;
        let mut tx = c.tx().await;
        sqlx::query("UPDATE orders SET locale = $2 WHERE id = $1")
            .bind(id)
            .bind(locale)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let after = c.change(id, c.one_more()).await;
        let emails = c.emails().await;
        assert_eq!(emails.len(), n + 1);
        let (got, title, text) = &emails[n];
        assert_eq!(got, locale);
        assert!(title.contains(subject), "{title}");
        assert!(text.contains(asks), "{text}");
        let total = after["order"]["total"]["formatted"].as_str().unwrap();
        assert!(text.contains(total), "{total} not in {text}");
        let link = text.split("/o/").nth(1).unwrap();
        let end = link.find(char::is_whitespace).unwrap_or(link.len());
        asked.push((link[..end].to_owned(), last_attempt(&after)));
    }
    for ((link, attempt), status) in
        asked
            .into_iter()
            .zip([StatusCode::OK, StatusCode::FORBIDDEN, StatusCode::FORBIDDEN])
    {
        let page = Placed {
            id: Uuid::nil(),
            page: format!("/storefront/v1/orders/{link}"),
            cart: String::new(),
        };
        assert_eq!(c.open_form(&page, attempt).await.0, status);
    }
    let logged: Vec<(String, Value)> = sqlx::query_as(
        "SELECT actor, diff FROM audit_log WHERE action = 'order.items_changed' ORDER BY id",
    )
    .fetch_all(&mut *c.tx().await)
    .await
    .unwrap();
    assert_eq!(logged.len(), 3);
    assert_eq!(logged[0].0, "employee");
    assert_eq!(logged[0].1["old_total_minor"], 20_800);
    assert_eq!(logged[0].1["new_total_minor"], 35_700);
}
