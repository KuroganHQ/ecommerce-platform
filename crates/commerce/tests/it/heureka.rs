use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use axum::routing::post;
use chrono::Utc;
use commerce::checkout::{self, PlaceOrderInput};
use commerce::consent::{self, ConsentPurpose, Subject};
use commerce::heureka::{self, AccountInput, Country, Heureka, OrderReport, Status};
use commerce::notifications::{self, SuppressionReason};
use commerce::storefront::PublicUrls;
use commerce::{checkout_access, flows, privacy};
use platform::crypto::SecretBox;
use platform::db::tenant_tx;
use platform::http::SafeClient;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::{Shop, raw_order, shop};
use uuid::Uuid;

use crate::checkout::{ctx, methods, place, ready_cart, settings, summary};

const CZ_KEY: &str = "c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2";
const SK_KEY: &str = "5d5d5d5d5d5d5d5d5d5d5d5d5d5d5d5d";
const BUYER: &str = "buyer@example.com";

#[derive(Clone)]
struct StandIn {
    status: Arc<Mutex<u16>>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl StandIn {
    fn answers(&self, status: u16) {
        *self.status.lock().unwrap() = status;
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

async fn stand_in() -> (Heureka, StandIn) {
    async fn log(
        State(s): State<StandIn>,
        uri: OriginalUri,
        body: String,
    ) -> Result<(StatusCode, String), StatusCode> {
        s.calls
            .lock()
            .unwrap()
            .push((uri.0.to_string(), serde_json::from_str(&body).unwrap()));
        let status = *s.status.lock().unwrap();
        assert_ne!(status, 0, "the answer gets lost");
        let status = StatusCode::from_u16(status).unwrap();
        Ok((status, json!({ "echo": body }).to_string()))
    }
    let s = StandIn {
        status: Arc::new(Mutex::new(200)),
        calls: Arc::default(),
    };
    let app = Router::new().fallback(post(log)).with_state(s.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = SafeClient::new(["localhost".to_owned()]).unwrap();
    (Heureka::new(secrets(), http, Some(base)), s)
}

fn secrets() -> SecretBox {
    SecretBox::new(&[7; 32])
}

async fn switch(
    db: &PgPool,
    s: &Shop,
    country: Country,
    market: Uuid,
    key: Option<&str>,
    on: bool,
) {
    let mut tx = tenant_tx(db, s.tenant).await.unwrap();
    let input = AccountInput {
        key: key.map(str::to_owned),
        market_id: market,
        enabled: on,
    };
    heureka::configure(&mut tx, &secrets(), "owner", country, &input)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn on_in_cz(db: &PgPool, s: &Shop) {
    switch(db, s, Country::Cz, s.cz, Some(CZ_KEY), true).await;
}

async fn placed(db: &PgPool, s: &Shop, refused: Option<bool>) -> Uuid {
    let m = methods(db, s).await;
    let token = ready_cart(db, s, &m, 2, BUYER).await;
    let input = PlaceOrderInput {
        heureka_refused: refused,
        ..summary(db, s, &token).await
    };
    place(db, s, &token, "k", &input).await.unwrap().order_id
}

async fn captured(db: &PgPool, s: &Shop, market: Uuid, currency: &str) -> Uuid {
    let order = raw_order(db, s, market, currency, 12_900, 1, "confirmed").await;
    let mut tx = tenant_tx(db, s.tenant).await.unwrap();
    heureka::capture(&mut tx, market, order, false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    order
}

async fn of(db: &PgPool, s: &Shop, order: Uuid) -> Option<OrderReport> {
    let mut tx = tenant_tx(db, s.tenant).await.unwrap();
    heureka::for_order(&mut tx, order).await.unwrap()
}

async fn status(db: &PgPool, s: &Shop, order: Uuid) -> Option<Status> {
    of(db, s, order).await.map(|r| r.status)
}

async fn jobs(owner: &PgPool) -> Vec<Value> {
    sqlx::query_scalar("SELECT payload FROM queue.jobs WHERE kind = 'heureka.report'")
        .fetch_all(owner)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_is_sent_once_with_the_item_ids_of_the_feed(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "once").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;

    let order = placed(&rt, &s, Some(false)).await;
    assert_eq!(status(&rt, &s, order).await, Some(Status::Waiting));
    assert_eq!(
        jobs(&db).await,
        [json!({ "order_id": order })],
        "the job names the order and nothing about the buyer"
    );

    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();
    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();

    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let ctx = ctx(&mut tx, s.cz).await;
    let feed = commerce::feeds::export::items(&mut tx, &ctx).await.unwrap();
    let sku: String = sqlx::query_scalar("SELECT sku FROM variants WHERE id = $1")
        .bind(s.variants[0])
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let number: i64 = sqlx::query_scalar("SELECT number FROM orders WHERE id = $1")
        .bind(order)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let item = feed.iter().find(|i| i.id == sku).unwrap();
    assert_eq!(
        stand_in.calls(),
        [(
            "/cz/shop-certification/v2/order/log".to_owned(),
            json!({
                "apiKey": CZ_KEY, "email": BUYER, "orderId": number,
                "productItemIds": [item.id],
            })
        )]
    );
    assert_eq!(status(&rt, &s, order).await, Some(Status::Sent));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_stays_with_the_order_and_nothing_is_sent(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "refused").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;

    let order = placed(&rt, &s, Some(true)).await;
    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();

    assert_eq!(status(&rt, &s, order).await, Some(Status::Refused));
    assert!(jobs(&db).await.is_empty() && stand_in.calls().is_empty());
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let newsletter = consent::latest(
        &mut tx,
        &Subject::Email(BUYER.into()),
        ConsentPurpose::EmailMarketing,
    )
    .await
    .unwrap();
    assert_eq!(
        newsletter, None,
        "a refusal says nothing about the newsletter"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_checkout_that_did_not_offer_the_choice_sends_nothing(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "unasked").await;
    on_in_cz(&rt, &s).await;
    let order = placed(&rt, &s, None).await;
    assert_eq!(of(&rt, &s, order).await, None);
    assert!(jobs(&db).await.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_checkout_offers_the_choice_only_while_the_service_is_on(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "offer").await;
    let m = methods(&rt, &s).await;
    let token = ready_cart(&rt, &s, &m, 1, BUYER).await;
    let offered = async || {
        let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
        let ctx = ctx(&mut tx, s.cz).await;
        let cart = checkout_access::open(&mut tx, &ctx, &token).await.unwrap();
        let view = checkout::view(&mut tx, &ctx, &settings(), &cart).await;
        view.unwrap().heureka
    };
    assert_eq!(offered().await, None);
    switch(&rt, &s, Country::Sk, s.sk, Some(SK_KEY), true).await;
    assert_eq!(offered().await, None, "the other market");
    on_in_cz(&rt, &s).await;
    assert_eq!(offered().await, Some(Country::Cz));
    switch(&rt, &s, Country::Cz, s.cz, None, false).await;
    assert_eq!(offered().await, None);

    let input = PlaceOrderInput {
        heureka_refused: Some(false),
        ..summary(&rt, &s, &token).await
    };
    let order = place(&rt, &s, &token, "k", &input).await.unwrap().order_id;
    assert_eq!(
        of(&rt, &s, order).await,
        None,
        "off when the order was placed"
    );
    let order = raw_order(&rt, &s, s.cz, "CZK", 12_900, 1, "confirmed").await;
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    heureka::capture(&mut tx, s.cz, order, true).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(status(&rt, &s, order).await, Some(Status::Refused));
    assert!(jobs(&db).await.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_is_left_to_staff_and_never_sent_again(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "lost").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    for answer in [0, 500, 302] {
        stand_in.answers(answer);
        let before = stand_in.calls().len();
        let order = captured(&rt, &s, s.cz, "CZK").await;
        for _ in 0..3 {
            heureka::report(&rt, &heureka, s.tenant, order)
                .await
                .unwrap();
        }
        assert_eq!(stand_in.calls().len(), before + 1, "{answer}");
        assert_eq!(
            status(&rt, &s, order).await,
            Some(Status::Unclear),
            "{answer}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_worker_that_died_during_the_call_does_not_repeat_it(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "died").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let order = captured(&rt, &s, s.cz, "CZK").await;
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    sqlx::query("UPDATE heureka_orders SET status = 'sending'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();

    assert!(stand_in.calls().is_empty());
    assert_eq!(status(&rt, &s, order).await, Some(Status::Unclear));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_call_says_why(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "why").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    for (answer, expected) in [(401, Status::WrongKey), (400, Status::Rejected)] {
        stand_in.answers(answer);
        let order = captured(&rt, &s, s.cz, "CZK").await;
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        assert_eq!(status(&rt, &s, order).await, Some(expected));
    }
    assert_eq!(stand_in.calls().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn each_country_gets_the_orders_of_its_market_with_its_key(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "both").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    switch(&rt, &s, Country::Sk, s.sk, Some(SK_KEY), true).await;
    for (market, currency) in [(s.cz, "CZK"), (s.sk, "EUR")] {
        let order = captured(&rt, &s, market, currency).await;
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
    }
    let sent: Vec<_> = stand_in
        .calls()
        .into_iter()
        .map(|(path, body)| (path, body["apiKey"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(
        sent,
        [
            (
                "/cz/shop-certification/v2/order/log".into(),
                CZ_KEY.to_owned()
            ),
            (
                "/sk/shop-certification/v2/order/log".into(),
                SK_KEY.to_owned()
            ),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_service_switched_off_in_between_sends_nothing(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "between").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let order = captured(&rt, &s, s.cz, "CZK").await;
    switch(&rt, &s, Country::Cz, s.cz, None, false).await;
    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();
    assert!(stand_in.calls().is_empty());
    assert_eq!(status(&rt, &s, order).await, Some(Status::SwitchedOff));
}

#[sqlx::test(migrations = "../../migrations")]
async fn people_who_objected_to_marketing_are_not_sent(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "objected").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let choose = async |purpose, granted| {
        let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
        let buyer = Subject::Email(BUYER.into());
        consent::record_server(&mut tx, &buyer, purpose, granted, "v1", "unsubscribe", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let sent = async || {
        let order = captured(&rt, &s, s.cz, "CZK").await;
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        status(&rt, &s, order).await.unwrap()
    };
    for purpose in [
        ConsentPurpose::EmailMarketing,
        ConsentPurpose::ReviewInvites,
    ] {
        choose(purpose, false).await;
        assert_eq!(sent().await, Status::Objected, "{purpose:?}");
        choose(purpose, true).await;
        assert_eq!(sent().await, Status::Sent, "{purpose:?}");
    }
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    notifications::suppress(&mut tx, BUYER, SuppressionReason::Complaint, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(sent().await, Status::Objected, "a complaint");
    assert_eq!(stand_in.calls().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_verified_account_objects_for_the_orders_of_its_address(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "account").await;
    let (heureka, _) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let account: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (tenant_id, email, locale) VALUES ($1, $2, 'cs') RETURNING id",
    )
    .bind(s.tenant)
    .bind(BUYER)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let choose = async |subject, granted| {
        let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
        let purpose = ConsentPurpose::EmailMarketing;
        consent::record_server(&mut tx, &subject, purpose, granted, "v1", "account", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    let sent = async || {
        let order = captured(&rt, &s, s.cz, "CZK").await;
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        status(&rt, &s, order).await.unwrap()
    };

    choose(Subject::Customer(account), false).await;
    assert_eq!(sent().await, Status::Sent, "nobody proved the address");
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    sqlx::query("UPDATE customers SET email_verified_at = now()")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(sent().await, Status::Objected);
    choose(Subject::Email(BUYER.into()), true).await;
    assert_eq!(sent().await, Status::Objected, "a yes for the address only");
    choose(Subject::Customer(account), true).await;
    assert_eq!(sent().await, Status::Sent, "taken back where it was made");

    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let friend: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (tenant_id, email, locale, email_verified_at)
         VALUES ($1, 'friend@example.com', 'cs', now()) RETURNING id",
    )
    .bind(s.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let sent_for_a_friend = async || {
        let order = captured(&rt, &s, s.cz, "CZK").await;
        let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
        sqlx::query("UPDATE orders SET customer_id = $2 WHERE id = $1")
            .bind(order)
            .bind(friend)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        status(&rt, &s, order).await.unwrap()
    };
    choose(Subject::Customer(friend), false).await;
    choose(Subject::Customer(account), true).await;
    assert_eq!(sent_for_a_friend().await, Status::Objected, "who ordered");
    choose(Subject::Customer(account), false).await;
    choose(Subject::Customer(friend), true).await;
    choose(Subject::Email(BUYER.into()), true).await;
    assert_eq!(sent_for_a_friend().await, Status::Objected, "whose address");
}

#[sqlx::test(migrations = "../../migrations")]
async fn item_ids_follow_the_characters_of_heurekas_feed(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "itemids").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let too_long = "A".repeat(37);
    for (sku, sent) in [
        ("TEE/1_a-B", json!(["TEE/1_a-B"])),
        ("TEE 1", json!([])),
        ("TEE.1", json!([])),
        (&too_long, json!([])),
    ] {
        let order = captured(&rt, &s, s.cz, "CZK").await;
        let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
        sqlx::query("UPDATE variants SET sku = $2 WHERE id = $1")
            .bind(s.variants[0])
            .bind(sku)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        heureka::report(&rt, &heureka, s.tenant, order)
            .await
            .unwrap();
        let call = stand_in.calls().pop().unwrap();
        assert_eq!(call.1["productItemIds"], sent, "{sku}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_key_is_sealed_kept_and_never_shown(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "key").await;
    on_in_cz(&rt, &s).await;
    switch(&rt, &s, Country::Cz, s.cz, None, true).await;

    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let shown = heureka::list(&mut tx).await.unwrap();
    assert_eq!(shown.items.len(), 2);
    assert!(shown.items[0].enabled && !shown.items[1].enabled);
    assert!(!serde_json::to_string(&shown).unwrap().contains(CZ_KEY));
    let stored: Vec<u8> = sqlx::query_scalar("SELECT key_ciphertext FROM heureka_accounts")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(!stored.windows(8).any(|w| w == &CZ_KEY.as_bytes()[..8]));
    let log: String = sqlx::query_scalar("SELECT string_agg(diff::text, '') FROM audit_log")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(log.contains("key_changed") && !log.contains(CZ_KEY));

    let mut refused = async |country, key: Option<&str>, market_id| {
        let input = AccountInput {
            key: key.map(str::to_owned),
            market_id,
            enabled: true,
        };
        let done = heureka::configure(&mut tx, &secrets(), "owner", country, &input).await;
        done.unwrap_err().code()
    };
    assert_eq!(
        refused(Country::Sk, None, s.sk).await,
        "heureka_key_missing"
    );
    assert_eq!(
        refused(Country::Sk, Some("short"), s.sk).await,
        "invalid_heureka_key"
    );
    assert_eq!(
        refused(Country::Sk, Some(SK_KEY), Uuid::now_v7()).await,
        "unknown_market"
    );
    assert_eq!(
        refused(Country::Sk, Some(SK_KEY), s.cz).await,
        "heureka_market_taken"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_shop_does_not_ask_again_for_an_order_heureka_has(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "twice").await;
    let (heureka, _) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let sent = captured(&rt, &s, s.cz, "CZK").await;
    heureka::report(&rt, &heureka, s.tenant, sent)
        .await
        .unwrap();
    let refused = raw_order(&rt, &s, s.cz, "CZK", 12_900, 1, "confirmed").await;
    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    heureka::capture(&mut tx, s.cz, refused, true)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET status = 'delivered'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO shipments (tenant_id, order_id, carrier, status, delivered_at, created_by)
         SELECT tenant_id, id, 'personal_pickup', 'delivered', $1, 'test' FROM orders",
    )
    .bind(Utc::now() - chrono::Duration::days(8))
    .execute(&mut *tx)
    .await
    .unwrap();
    let buyer = Subject::Email(BUYER.into());
    let invites = ConsentPurpose::ReviewInvites;
    consent::record_server(&mut tx, &buyer, invites, true, "v1", "checkout", None)
        .await
        .unwrap();
    flows::enroll_due(&mut tx, Utc::now()).await.unwrap();
    flows::execute_due(&mut tx, &PublicUrls::default(), Utc::now())
        .await
        .unwrap();
    let runs: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT source_id, exit_reason FROM flow_runs ORDER BY exit_reason")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        runs,
        [
            (refused, "all_steps".to_owned()),
            (sent, "heureka_asks".to_owned()),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn export_and_erasure_cover_the_choice_and_what_was_sent(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "person").await;
    let (heureka, stand_in) = stand_in().await;
    on_in_cz(&rt, &s).await;
    let order = captured(&rt, &s, s.cz, "CZK").await;
    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();

    let mut tx = tenant_tx(&rt, s.tenant).await.unwrap();
    let data = privacy::access(&mut tx, "owner", BUYER).await.unwrap();
    let survey = &data["orders"][0]["heureka"];
    let sku: String = sqlx::query_scalar("SELECT sku FROM variants WHERE id = $1")
        .bind(s.variants[0])
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        (&survey["country"], &survey["status"], &survey["item_ids"]),
        (&json!("cz"), &json!("sent"), &json!([sku]))
    );
    sqlx::query("UPDATE orders SET status = 'delivered'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let request = privacy::ErasureRequest {
        email: BUYER.into(),
        confirm_email: BUYER.into(),
    };
    privacy::erase(&mut tx, "owner", &request).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(of(&rt, &s, order).await, None);
    heureka::report(&rt, &heureka, s.tenant, order)
        .await
        .unwrap();
    assert_eq!(stand_in.calls().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_slow_answer_ends_as_unclear(db: PgPool) {
    let rt = testkit::runtime_pool(&db, 4).await;
    let s = shop(&rt, "slow").await;
    on_in_cz(&rt, &s).await;
    let order = captured(&rt, &s, s.cz, "CZK").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let silent = tokio::spawn(async move {
        let mut open = Vec::new();
        loop {
            open.push(listener.accept().await.unwrap());
        }
    });
    let http = SafeClient::new(["localhost".to_owned()]).unwrap();
    let heureka = Heureka::new(secrets(), http, Some(base));
    let done = heureka::report(&rt, &heureka, s.tenant, order);
    tokio::time::timeout(Duration::from_secs(20), done)
        .await
        .unwrap()
        .unwrap();
    silent.abort();
    assert_eq!(status(&rt, &s, order).await, Some(Status::Unclear));
}
