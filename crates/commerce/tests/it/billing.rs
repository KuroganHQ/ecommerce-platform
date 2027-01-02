use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{Duration, Utc};
use commerce::billing::{self, Billing, PlanChoice};
use commerce::payments::stripe::{Processed, Stripe};
use commerce::plans::{self, BillingCurrency, BillingInterval, PaidPlan, ShopState};
use platform::config::{BillingConfig, StripeConfig, StripeMode};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

const SECRET: &str = "whsec_billing_test_0123456789";
const ADMIN: &str = "https://admin.example.test";

type Form = Vec<(String, String)>;

#[derive(Default)]
struct Account {
    subscriptions: BTreeMap<String, Value>,
    sessions: Vec<Value>,
    prices: Vec<Value>,
    products: BTreeMap<String, Value>,
    portals: Vec<Value>,
    writes: Vec<(String, Form)>,
    held_read: Option<HeldRead>,
}

struct HeldRead {
    snapshot: oneshot::Sender<Value>,
    release: oneshot::Receiver<()>,
}

type Fake = Arc<Mutex<Account>>;

fn pairs(query: &str) -> Form {
    reqwest::Url::parse(&format!("http://form.test/?{query}"))
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn field<'a>(form: &'a Form, name: &str) -> Option<&'a str> {
    form.iter().find(|(k, _)| k == name).map(|(_, v)| &**v)
}

fn refused(status: StatusCode, code: &str) -> Response {
    (status, axum::Json(json!({ "error": { "code": code } }))).into_response()
}

async fn answer(State(fake): State<Fake>, method: Method, uri: Uri, body: String) -> Response {
    let form = pairs(&body);
    let query = pairs(uri.query().unwrap_or_default());
    let mut a = fake.lock().await;
    if method == Method::POST {
        a.writes.push((uri.path().to_owned(), form.clone()));
    }
    let path: Vec<&str> = uri.path().trim_start_matches("/v1/").split('/').collect();
    let missing = || refused(StatusCode::NOT_FOUND, "resource_missing");
    let found = match (method.as_str(), &path[..]) {
        ("GET", ["subscriptions", id]) => {
            let Some(found) = a.subscriptions.get(*id).cloned() else {
                return missing();
            };
            if let Some(held) = a.held_read.take() {
                drop(a);
                held.snapshot.send(found.clone()).unwrap();
                held.release.await.unwrap();
            }
            found
        }
        ("POST", ["customers"]) => json!({ "id": "cus_new" }),
        ("GET", ["prices"]) => {
            let key = field(&query, "lookup_keys[]");
            let data: Vec<_> = (a.prices.iter())
                .filter(|p| p["active"] == true && p["lookup_key"].as_str() == key)
                .cloned()
                .collect();
            json!({ "data": data })
        }
        ("POST", ["prices"]) => {
            let key = field(&form, "lookup_key");
            for p in &mut a.prices {
                if p["lookup_key"].as_str() == key {
                    assert_eq!(field(&form, "transfer_lookup_key"), Some("true"));
                    p["lookup_key"] = Value::Null;
                }
            }
            let price = json!({
                "id": format!("price_{}", a.prices.len()),
                "active": true,
                "lookup_key": key,
                "product": field(&form, "product"),
                "unit_amount": field(&form, "unit_amount").unwrap().parse::<i64>().unwrap(),
                "currency": field(&form, "currency"),
                "recurring": { "interval": field(&form, "recurring[interval]") },
                "tax_behavior": field(&form, "tax_behavior"),
                "metadata": { "plan": field(&form, "metadata[plan]") },
            });
            a.prices.push(price.clone());
            price
        }
        ("POST", ["prices", id]) => {
            let price = a.prices.iter_mut().find(|p| p["id"] == *id).unwrap();
            price["active"] = json!(field(&form, "active") == Some("true"));
            price.clone()
        }
        ("GET", ["products", id]) => match a.products.get(*id) {
            Some(p) => p.clone(),
            None => return missing(),
        },
        ("POST", ["products"]) => {
            let id = field(&form, "id").unwrap();
            let product = json!({ "id": id, "name": field(&form, "name"), "active": true });
            a.products.insert(id.to_owned(), product.clone());
            product
        }
        ("GET", ["billing_portal", "configurations"]) => json!({ "data": a.portals }),
        ("POST", ["billing_portal", "configurations"]) => {
            let portal = json!({
                "id": format!("bpc_{}", a.portals.len()),
                "metadata": { "commerce_plans": field(&form, "metadata[commerce_plans]") },
            });
            a.portals.push(portal.clone());
            portal
        }
        ("POST", ["billing_portal", "configurations", id]) => json!({ "id": id }),
        ("POST", ["billing_portal", "sessions"]) => json!({ "url": "https://portal.stripe.test/" }),
        ("POST", ["checkout", "sessions"]) => {
            let id = format!("cs_{}", a.sessions.len());
            let url = format!("https://checkout.stripe.test/{id}");
            let session = json!({ "id": id, "status": "open", "subscription": null, "url": url });
            a.sessions.push(session.clone());
            session
        }
        ("GET", ["checkout", "sessions", id]) => a.session(id).clone(),
        ("POST", ["checkout", "sessions", id, "expire"]) => {
            let session = a.session(id);
            if session["status"] != "open" {
                return refused(StatusCode::BAD_REQUEST, "session_not_open");
            }
            session["status"] = json!("expired");
            session.clone()
        }
        other => panic!("nobody asks Stripe for {other:?}"),
    };
    axum::Json(found).into_response()
}

impl Account {
    fn session(&mut self, id: &str) -> &mut Value {
        self.sessions.iter_mut().find(|s| s["id"] == id).unwrap()
    }

    fn last_write(&self, path: &str) -> Form {
        let of_path = |(p, _): &&(String, Form)| p == path;
        self.writes.iter().rfind(of_path).unwrap().1.clone()
    }
}

async fn fake_stripe(fake: Fake) -> String {
    let router = axum::Router::new().fallback(answer).with_state(fake);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn stripe(api: &str, webhook_secret: &str) -> Stripe {
    Stripe::new(
        &StripeConfig {
            mode: StripeMode::Simulator,
            api_url: api.parse().unwrap(),
            secret_key: "sk_test_x".into(),
            publishable_key: None,
            webhook_secret: webhook_secret.into(),
        },
        reqwest::Client::new(),
    )
}

struct Fixture {
    db: PgPool,
    owner: PgPool,
    billing: Billing,
    signer: Stripe,
    stripe: Fake,
    tenant: Uuid,
}

async fn fixture(owner: &PgPool) -> Fixture {
    let db = testkit::runtime_pool(owner, 4).await;
    let fake = Fake::default();
    let api = fake_stripe(fake.clone()).await;
    let billing = Billing::new(
        Some(&stripe("http://127.0.0.1:1", "whsec_connect_0123456789")),
        &BillingConfig {
            webhook_secret: Some(SECRET.into()),
            mock_url: Some(api.parse().unwrap()),
            automatic_tax: false,
        },
    )
    .unwrap();
    billing.sync_plans().await.unwrap();
    plans::set_billing_on(true);
    let (tenant, _) = testkit::tenant(&db, "billed").await;
    testkit::on_trial(&db, tenant).await;
    Fixture {
        db,
        owner: owner.clone(),
        billing,
        signer: stripe(&api, SECRET),
        stripe: fake,
        tenant,
    }
}

fn grow() -> PlanChoice {
    PlanChoice {
        plan: PaidPlan::Grow,
        interval: BillingInterval::Month,
        currency: BillingCurrency::Czk,
    }
}

const GROW: ShopState = ShopState::Subscribed {
    plan: PaidPlan::Grow,
};

impl Fixture {
    async fn set(&self, id: &str, status: &str, plan: &str) {
        let mut a = self.stripe.lock().await;
        let key = format!("{plan}_month_czk");
        let price = a.prices.iter().find(|p| p["lookup_key"] == *key).cloned();
        let ended_at = (status == "canceled").then(|| Utc::now().timestamp());
        let subscription = json!({
            "id": id,
            "customer": "cus_new",
            "status": status,
            "ended_at": ended_at,
            "cancel_at_period_end": false,
            "items": { "data": [{ "price": price, "current_period_end": 1_900_000_000 }] },
        });
        a.subscriptions.insert(id.to_owned(), subscription);
    }

    async fn pay(&self, subscription: &str, status: &str) {
        self.set(subscription, status, "grow").await;
        let mut a = self.stripe.lock().await;
        let session = a.sessions.last_mut().unwrap();
        session["status"] = json!("complete");
        session["subscription"] = json!(subscription);
    }

    async fn event(&self, event: &str, kind: &str, subscription: &str) -> Processed {
        let object = json!({ "id": subscription, "customer": "cus_new" });
        let id = self.receive_unprocessed(event, kind, object).await;
        billing::process_event(&self.db, &self.billing, id)
            .await
            .unwrap()
    }

    async fn receive_unprocessed(&self, event_id: &str, kind: &str, object: Value) -> Uuid {
        let raw = json!({ "id": event_id, "type": kind, "livemode": false, "data": { "object": object } })
            .to_string();
        let sig = self.signer.sign(raw.as_bytes(), Utc::now()).unwrap();
        assert!(
            billing::receive(&self.db, &self.billing, &sig, raw.as_bytes())
                .await
                .unwrap()
        );
        let id: Uuid =
            sqlx::query_scalar("SELECT id FROM platform.provider_events WHERE event_id = $1")
                .bind(event_id)
                .fetch_one(&self.db)
                .await
                .unwrap();
        let job: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM queue.jobs WHERE kind = $1 AND payload->>'id' = $2",
        )
        .bind(billing::EVENT_JOB)
        .bind(id.to_string())
        .fetch_one(&self.owner)
        .await
        .unwrap();
        assert_eq!(job, 1, "the billing job is enqueued");
        id
    }

    async fn checkout(&self) -> Result<String, platform::Error> {
        let email = "owner@example.test";
        let billing = Some(&self.billing);
        billing::checkout(&self.db, billing, self.tenant, email, &grow(), ADMIN).await
    }

    async fn portal(&self) -> Result<String, platform::Error> {
        billing::portal(&self.db, Some(&self.billing), self.tenant, ADMIN).await
    }

    async fn sweep(&self) {
        billing::sweep(&self.db, &self.billing).await.unwrap();
    }

    async fn overview(&self) -> billing::BillingOverview {
        billing::overview(&self.db, Some(&self.billing), self.tenant)
            .await
            .unwrap()
    }

    async fn state(&self) -> ShopState {
        let mut db = self.db.acquire().await.unwrap();
        plans::state(&mut db, self.tenant).await.unwrap()
    }

    async fn wait(&self, days: i32) {
        sqlx::query(
            "UPDATE platform.tenants SET trial_ends_at = trial_ends_at - make_interval(days => $2),
                 lapsed_at = lapsed_at - make_interval(days => $2) WHERE id = $1",
        )
        .bind(self.tenant)
        .bind(days)
        .execute(&self.db)
        .await
        .unwrap();
    }

    async fn sessions(&self) -> Vec<String> {
        let a = self.stripe.lock().await;
        let status = |s: &Value| s["status"].as_str().unwrap().to_owned();
        a.sessions.iter().map(status).collect()
    }
}

fn closes_in(state: &ShopState) -> i64 {
    let ShopState::Grace { closes_at } = state else {
        panic!("{state:?}");
    };
    (*closes_at - Utc::now() + Duration::hours(1)).num_days()
}

#[sqlx::test(migrations = "../../migrations")]
async fn trial_then_paid_then_ended_then_paid_again(db: PgPool) {
    let f = fixture(&db).await;
    assert!(matches!(
        f.state().await,
        ShopState::Trial { ends_at: Some(_) }
    ));

    f.checkout().await.unwrap();
    f.pay("sub_1", "trialing").await;
    let outcome = f
        .event("evt_1", "customer.subscription.created", "sub_1")
        .await;
    assert!(matches!(outcome, Processed::Applied(_)), "{outcome:?}");
    assert_eq!(f.state().await, GROW);
    f.wait(200).await;
    assert_eq!(f.state().await, GROW, "the end of the trial means nothing");

    f.set("sub_1", "canceled", "grow").await;
    f.event("evt_2", "customer.subscription.deleted", "sub_1")
        .await;
    assert_eq!(closes_in(&f.state().await), 14);
    f.wait(13).await;
    assert_eq!(closes_in(&f.state().await), 1);
    f.wait(1).await;
    assert!(matches!(f.state().await, ShopState::Closed { .. }));
    let shown = f.overview().await.subscription.unwrap();
    assert!(!shown.open);
    assert_eq!(shown.current_period_end, None, "nothing renews any more");

    f.checkout().await.unwrap();
    f.pay("sub_2", "active").await;
    f.event("evt_3", "checkout.session.completed", "sub_2")
        .await;
    f.sweep().await;
    assert_eq!(f.state().await, GROW, "paying opens the shop again");

    f.set("sub_2", "canceled", "grow").await;
    f.event("evt_4", "customer.subscription.deleted", "sub_2")
        .await;
    assert_eq!(closes_in(&f.state().await), 14, "a fresh grace");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_sweep_finds_what_a_lost_event_did_not_say(db: PgPool) {
    let f = fixture(&db).await;
    f.wait(60).await;
    f.checkout().await.unwrap();
    f.sweep().await;
    assert!(
        matches!(f.state().await, ShopState::Closed { .. }),
        "an open Checkout pays nothing"
    );
    assert!(f.overview().await.checkout_open);

    f.pay("sub_1", "active").await;
    f.sweep().await;
    assert_eq!(f.state().await, GROW, "a lost activation");
    assert!(!f.overview().await.checkout_open);

    f.set("sub_1", "canceled", "grow").await;
    f.sweep().await;
    assert_eq!(closes_in(&f.state().await), 14, "a lost cancellation");

    f.wait(5).await;
    f.sweep().await;
    assert_eq!(
        closes_in(&f.state().await),
        9,
        "what is over is not read again"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_return_from_checkout_needs_no_event(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "trialing").await;
    billing::refresh(&f.db, &f.billing, f.tenant).await.unwrap();
    assert_eq!(f.state().await, GROW);
    let shown = f.overview().await.subscription.unwrap();
    assert_eq!(
        (shown.amount_minor, shown.currency, shown.interval),
        (
            Some(119_000),
            Some(BillingCurrency::Czk),
            Some(BillingInterval::Month)
        )
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn events_out_of_order_keep_what_stripe_says_now(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.set("sub_1", "canceled", "grow").await;
    f.event("evt_deleted", "customer.subscription.deleted", "sub_1")
        .await;
    f.event("evt_created", "customer.subscription.created", "sub_1")
        .await;
    f.wait(40).await;
    assert_eq!(closes_in(&f.state().await), 4);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_subscription_that_ends_late_does_not_touch_the_new_one(db: PgPool) {
    let f = fixture(&db).await;
    f.wait(60).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.set("sub_1", "canceled", "grow").await;
    f.sweep().await;
    f.checkout().await.unwrap();
    f.pay("sub_2", "active").await;
    f.sweep().await;

    let late = |event: &'static str| f.event(event, "customer.subscription.deleted", "sub_1");
    assert!(matches!(late("evt_late_1").await, Processed::Ignored(_)));
    assert_eq!(f.state().await, GROW);

    f.set("sub_2", "canceled", "grow").await;
    f.sweep().await;
    f.wait(10).await;
    assert!(matches!(late("evt_late_2").await, Processed::Ignored(_)));
    assert_eq!(closes_in(&f.state().await), 4, "the grace is not moved");
    assert!(f.checkout().await.is_ok(), "both ended, so it can pay");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_loss_is_dated_once(db: PgPool) {
    let f = fixture(&db).await;
    f.wait(60).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.set("sub_1", "past_due", "grow").await;
    f.sweep().await;
    assert_eq!(f.state().await, GROW, "Stripe still tries the card");
    f.set("sub_1", "unpaid", "grow").await;
    f.sweep().await;
    f.wait(10).await;
    for status in ["unpaid", "paused", "canceled"] {
        f.set("sub_1", status, "grow").await;
        f.sweep().await;
        assert_eq!(closes_in(&f.state().await), 4, "{status}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_early_keeps_the_rest_of_the_trial(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "trialing").await;
    f.sweep().await;
    f.set("sub_1", "canceled", "grow").await;
    f.sweep().await;
    assert!(matches!(f.state().await, ShopState::Trial { .. }));
    f.wait(35).await;
    assert_eq!(closes_in(&f.state().await), 9);
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_second_subscription_while_the_first_can_collect(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    let refused = async || f.checkout().await.unwrap_err().code();
    assert_eq!(refused().await, "subscription_exists", "before any event");
    assert_eq!(f.state().await, GROW, "and the shop has its plan already");
    for status in ["past_due", "unpaid", "paused", "incomplete"] {
        f.set("sub_1", status, "grow").await;
        assert_eq!(refused().await, "subscription_exists", "{status}");
        assert!(f.overview().await.subscription.unwrap().open, "{status}");
    }
    assert_eq!(f.sessions().await, ["complete"], "no second Checkout");

    f.set("sub_1", "canceled", "grow").await;
    assert!(f.checkout().await.is_ok(), "ended, though no event said so");
    assert_eq!(f.sessions().await, ["complete", "open"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn choosing_a_plan_again_expires_the_open_checkout(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.checkout().await.unwrap();
    assert_eq!(f.sessions().await, ["expired", "open"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_price_without_a_plan_keeps_the_last_good_state(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    let mut a = f.stripe.lock().await;
    let sub = a.subscriptions.get_mut("sub_1").unwrap();
    sub["items"]["data"][0]["price"]["metadata"] = json!({});
    drop(a);
    let outcome = f
        .event("evt_1", "customer.subscription.updated", "sub_1")
        .await;
    assert!(matches!(outcome, Processed::Rejected(_)), "{outcome:?}");
    assert_eq!(f.state().await, GROW);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_changed_plan_counts_at_once(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.set("sub_1", "active", "launch").await;
    f.event("evt_1", "customer.subscription.updated", "sub_1")
        .await;
    let plan = PaidPlan::Launch;
    assert_eq!(f.state().await, ShopState::Subscribed { plan });
    assert_eq!(f.overview().await.limits, Some(plans::PLANS[0].limits));
}

#[sqlx::test(migrations = "../../migrations")]
async fn paying_in_the_trial_starts_when_the_trial_ends(db: PgPool) {
    let f = fixture(&db).await;
    let first_payment = f.overview().await.first_payment_at.unwrap();
    f.checkout().await.unwrap();
    let form = f.stripe.lock().await.last_write("/v1/checkout/sessions");
    let trial_end = field(&form, "subscription_data[trial_end]").unwrap();
    assert_eq!(trial_end, first_payment.timestamp().to_string());
    assert_eq!(
        (Utc::now() + Duration::days(30) - first_payment).num_hours(),
        0
    );

    f.wait(28).await;
    f.checkout().await.unwrap();
    let form = f.stripe.lock().await.last_write("/v1/checkout/sessions");
    assert_eq!(field(&form, "subscription_data[trial_end]"), None);
    let days = field(&form, "subscription_data[trial_period_days]");
    assert_eq!(days, Some("2"));

    f.wait(3).await;
    assert_eq!(f.overview().await.first_payment_at, None);
    f.checkout().await.unwrap();
    let form = f.stripe.lock().await.last_write("/v1/checkout/sessions");
    assert!(
        !form.iter().any(|(k, _)| k.contains("trial")),
        "after the trial it is paid at once: {form:?}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_asks_for_the_address_and_the_vat_number(db: PgPool) {
    let f = fixture(&db).await;
    f.checkout().await.unwrap();
    let a = f.stripe.lock().await;
    let form = a.last_write("/v1/checkout/sessions");
    let key = json!("grow_month_czk");
    let price = a.prices.iter().find(|p| p["lookup_key"] == key).unwrap();
    let back = format!("{ADMIN}/billing?shop={}", f.tenant);
    for (name, value) in [
        ("line_items[0][price]", price["id"].as_str().unwrap()),
        ("billing_address_collection", "required"),
        ("tax_id_collection[enabled]", "true"),
        ("customer_update[name]", "auto"),
        ("customer_update[address]", "auto"),
        ("automatic_tax[enabled]", "false"),
        ("cancel_url", &back),
        ("success_url", &format!("{back}&checkout=done")),
    ] {
        assert_eq!(field(&form, name), Some(value), "{name}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_of_the_platform_buys_no_plan(db: PgPool) {
    let f = fixture(&db).await;
    let (managed, _) = testkit::tenant(&f.db, "managed").await;
    let billing = Some(&f.billing);
    let err = billing::checkout(&f.db, billing, managed, "o@example.test", &grow(), ADMIN)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "plan_not_needed");
    assert!(f.stripe.lock().await.sessions.is_empty());
}

#[test]
fn a_real_key_is_never_taken_for_the_stand_in() {
    let stripe = |mode| {
        let config = StripeConfig {
            mode,
            api_url: "http://127.0.0.1:1".parse().unwrap(),
            secret_key: "sk_test_x".into(),
            publishable_key: None,
            webhook_secret: SECRET.into(),
        };
        Stripe::new(&config, reqwest::Client::new())
    };
    let stand_in = |mode, mock_url: Option<&str>| {
        let config = BillingConfig {
            webhook_secret: Some(SECRET.into()),
            mock_url: mock_url.map(|url| url.parse().unwrap()),
            automatic_tax: false,
        };
        Billing::new(Some(&stripe(mode)), &config)
            .unwrap()
            .is_stand_in()
    };
    let mock = Some("http://mocks.test/stripe-billing");
    assert!(stand_in(StripeMode::Simulator, mock));
    assert!(!stand_in(StripeMode::Simulator, None));
    assert!(!stand_in(StripeMode::Test, mock));
    assert!(!stand_in(StripeMode::Live, mock));
}

#[sqlx::test(migrations = "../../migrations")]
async fn old_invoices_stay_in_reach_after_the_end(db: PgPool) {
    let f = fixture(&db).await;
    let has_account =
        async || serde_json::to_value(f.overview().await).unwrap()["has_account"].clone();
    assert_eq!(has_account().await, false, "nobody at Stripe yet");
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.set("sub_1", "canceled", "grow").await;
    f.sweep().await;
    assert!(!f.overview().await.subscription.unwrap().open);
    assert_eq!(has_account().await, true);
    assert!(f.portal().await.is_ok());
    let switched_off = billing::overview(&f.db, None, f.tenant).await.unwrap();
    assert!(!switched_off.has_account, "the portal answers 503");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_portal_offers_the_prices_of_the_currency(db: PgPool) {
    let f = fixture(&db).await;
    assert_eq!(f.portal().await.unwrap_err().code(), "no_billing_account");
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.portal().await.unwrap();
    let a = f.stripe.lock().await;
    let form = a.last_write("/v1/billing_portal/sessions");
    let czk = json!({ "commerce_plans": "CZK" });
    let portal = a.portals.iter().find(|p| p["metadata"] == czk).unwrap();
    assert_eq!(field(&form, "configuration"), portal["id"].as_str());
    let back = format!("{ADMIN}/billing?shop={}&portal=done", f.tenant);
    assert_eq!(field(&form, "return_url"), Some(&*back));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_catalog_reaches_stripe_once(db: PgPool) {
    let f = fixture(&db).await;
    let prices = async || {
        let a = f.stripe.lock().await;
        a.prices.iter().filter(|p| p["active"] == true).count()
    };
    assert_eq!(prices().await, 12);
    assert_eq!(f.stripe.lock().await.products.len(), 3);
    assert_eq!(f.stripe.lock().await.portals.len(), 2);
    assert_eq!(f.billing.sync_plans().await.unwrap(), Vec::<String>::new());
    assert_eq!(f.stripe.lock().await.prices.len(), 12, "nothing new");

    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    let old = {
        let mut a = f.stripe.lock().await;
        let key = json!("grow_month_czk");
        let price = a.prices.iter_mut().find(|p| p["lookup_key"] == key);
        let price = price.unwrap();
        price["unit_amount"] = json!(99_000);
        price["id"].clone()
    };
    assert_eq!(f.billing.sync_plans().await.unwrap(), ["grow_month_czk"]);
    assert_eq!(prices().await, 12, "the old offer is retired");
    f.sweep().await;
    assert_eq!(f.state().await, GROW, "who pays the old price keeps {old}");

    let portals = "/v1/billing_portal/configurations";
    let form = f
        .stripe
        .lock()
        .await
        .writes
        .iter()
        .find(|(p, _)| p == portals)
        .unwrap()
        .1
        .clone();
    let update = |name: &str| field(&form, &format!("features[subscription_update][{name}]"));
    assert_eq!(update("trial_update_behavior"), Some("continue_trial"));
    let offered = form.iter().filter(|(k, _)| k.ends_with("[prices][]"));
    assert_eq!(offered.count(), 6, "three plans, monthly and yearly");
}

#[sqlx::test(migrations = "../../migrations")]
async fn events_of_unknown_customers_are_ignored(db: PgPool) {
    let f = fixture(&db).await;
    f.set("sub_x", "active", "grow").await;
    let object =
        json!({ "id": "sub_x", "customer": "cus_theirs", "metadata": { "tenant_id": f.tenant } });
    let id = f
        .receive_unprocessed("evt_x", "customer.subscription.updated", object)
        .await;
    let outcome = billing::process_event(&f.db, &f.billing, id).await.unwrap();
    assert_eq!(outcome, Processed::Ignored("unknown customer".into()));

    f.checkout().await.unwrap();
    f.stripe
        .lock()
        .await
        .subscriptions
        .get_mut("sub_x")
        .unwrap()["customer"] = json!("cus_theirs");
    let outcome = f
        .event("evt_y", "customer.subscription.updated", "sub_x")
        .await;
    assert_eq!(outcome, Processed::Rejected("customer mismatch".into()));
    assert!(matches!(f.state().await, ShopState::Trial { .. }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn billing_events_need_the_billing_secret(db: PgPool) {
    let f = fixture(&db).await;
    let raw = br#"{"id":"evt_1","type":"customer.subscription.updated","livemode":false}"#;
    let connect_signed = stripe("http://127.0.0.1:1", "whsec_connect_0123456789")
        .sign(raw, Utc::now())
        .unwrap();
    let err = billing::receive(&f.db, &f.billing, &connect_signed, raw)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_signature");
}

#[sqlx::test(migrations = "../../migrations")]
async fn overlapping_events_keep_the_newest_stripe_state(db: PgPool) {
    let f = Arc::new(fixture(&db).await);
    f.checkout().await.unwrap();
    f.pay("sub_1", "active").await;
    f.sweep().await;
    f.wait(60).await;
    let object = json!({ "id": "sub_1", "customer": "cus_new" });
    let older = f
        .receive_unprocessed("evt_older", "customer.subscription.updated", object.clone())
        .await;
    let newer = f
        .receive_unprocessed("evt_newer", "customer.subscription.updated", object)
        .await;

    let (snapshot_tx, snapshot) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    f.stripe.lock().await.held_read = Some(HeldRead {
        snapshot: snapshot_tx,
        release: release_rx,
    });
    let process = |id| {
        let f = f.clone();
        tokio::spawn(async move { billing::process_event(&f.db, &f.billing, id).await })
    };
    let first = process(older);
    let read = snapshot.await.unwrap();
    assert_eq!(read["status"], "active", "the older job read Stripe");

    f.set("sub_1", "canceled", "grow").await;
    let mut second = process(newer);
    let early = tokio::time::timeout(std::time::Duration::from_millis(500), &mut second).await;
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    match early {
        Ok(done) => done.unwrap().unwrap(),
        Err(_) => second.await.unwrap().unwrap(),
    };
    assert_eq!(closes_in(&f.state().await), 14);
}
