use std::sync::Arc;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::checkout::Settings;
use commerce::modules::{ModuleKind, accounts};
use commerce::payments::tatrapay::questions;
use commerce::payments::{self, Payments};
use commerce::storefront::PublicUrls;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Placed, Trouble, last_attempt, setup_shop};
use crate::payment_providers::payment;
use crate::paypal_stand_in::Capture;
use crate::waiting_order_edits::change_of;

const RANDOM: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ACCOUNT: &str = "/admin/v1/modules/paypal/account";

impl Ctx {
    pub(crate) async fn has_paypal(&mut self) {
        let secrets = Arc::new(SecretBox::new(&[5; 32]));
        let nowhere = || "http://127.0.0.1:1/x".to_owned();
        let sealed = Some(secrets.clone());
        let carriers = Carriers::new(
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            sealed,
        )
        .unwrap();
        let account = [("client_id", "shop"), ("client_secret", "good")]
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .into();
        let mut tx = self.tx().await;
        accounts::configure(&mut tx, &carriers, "t", ModuleKind::Paypal, None, account)
            .await
            .unwrap();
        for sql in [
            "UPDATE carrier_accounts SET check_result = 'passed', checked_at = now()",
            "INSERT INTO enabled_carriers (tenant_id, carrier)
             SELECT tenant_id, carrier FROM carrier_accounts",
        ] {
            sqlx::query(sql).execute(&mut *tx).await.unwrap();
        }
        sqlx::query("UPDATE carrier_accounts SET hook_id = 'WH1', hook_hash = $1")
            .bind(commerce::capability::hash(RANDOM))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        self.pay.s.carriers = Some(carriers);
        self.pay.s.checkout = Arc::new(Settings {
            payments: Payments {
                paypal: Some(self.paypal.client().await),
                secrets: Some(secrets),
                ..self.pay.s.checkout.payments.clone()
            },
            packeta: None,
        });
    }

    async fn hears(&self, random: &str, body: &str) -> (StatusCode, String) {
        let url = format!("/webhooks/paypal/{}/{random}", self.pay.shop.tenant);
        let call = Call::post_raw(&url, body.to_owned(), "application/json");
        let (status, text, _) = call.send_text(&self.pay.s).await;
        (status, text)
    }

    pub(crate) async fn paypal_writes(&self, attempt: Uuid, id: &str) {
        let body = json!({"id": "WH-1", "event_type": "CHECKOUT.ORDER.APPROVED",
                          "resource": {"id": id, "payer": {"email_address": "x@example.test"}}});
        let (status, _) = self.hears(RANDOM, &body.to_string()).await;
        assert_eq!(status, StatusCode::OK);
        self.paypal_is_asked_if_due(attempt).await.unwrap();
    }

    /// PayPal's message about a refund names only the capture.
    pub(crate) async fn paypal_writes_of_refunds(&self, attempt: &Value) {
        let capture = format!("C{}", attempt["provider_ref"].as_str().unwrap());
        let attempt = attempt["id"].as_str().unwrap().parse().unwrap();
        self.sql(
            "UPDATE payment_attempts SET asked_at = NULL WHERE id = $1",
            attempt,
        )
        .await;
        self.hears_of_a_refund_of(&capture).await;
        self.paypal_is_asked_if_due(attempt).await.unwrap();
    }

    pub(crate) async fn hears_of_a_refund_of(&self, capture: &str) {
        let up = format!("https://api.paypal.test/v2/payments/captures/{capture}");
        let body = json!({"id": "WH-2", "event_type": "PAYMENT.CAPTURE.REFUNDED",
                          "resource": {"id": "R1", "links": [{"rel": "self", "href": "https://x/R1"},
                                                             {"rel": "up", "href": up}]}});
        let (status, _) = self.hears(RANDOM, &body.to_string()).await;
        assert_eq!(status, StatusCode::OK);
    }

    pub(crate) async fn refund_state(&self, refund: Uuid) -> String {
        let state = "SELECT status FROM refunds WHERE id = $1";
        let state = sqlx::query_scalar(state).bind(refund);
        state.fetch_one(&mut *self.tx().await).await.unwrap()
    }

    pub(crate) async fn paypal_is_asked_if_due(
        &self,
        attempt: Uuid,
    ) -> Result<(), platform::Error> {
        let (db, cfg) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        questions::ask_now(db, cfg, self.pay.shop.tenant, attempt).await
    }

    pub(crate) async fn paypal_is_asked(&self, attempt: Uuid) -> Result<(), platform::Error> {
        let due = "UPDATE payment_attempts SET ask_at = now(), asked_at = NULL,
                       capture_asked_at = capture_asked_at - interval '2 minutes'
                   WHERE id = $1 AND final_at IS NULL";
        self.sql(due, attempt).await;
        self.paypal_is_asked_if_due(attempt).await
    }

    pub(crate) async fn paypal_may_still_answer(&self, attempt: Uuid) -> bool {
        self.sql(
            "UPDATE payment_attempts SET asked_at = NULL WHERE id = $1",
            attempt,
        )
        .await;
        let open = "SELECT final_at IS NULL FROM payment_attempts WHERE id = $1";
        let open = sqlx::query_scalar(open).bind(attempt);
        open.fetch_one(&mut *self.tx().await).await.unwrap()
    }

    async fn stands(&self, order: Uuid) -> [String; 3] {
        let order = self.order(order).await["order"].clone();
        let word = |v: &Value| v.as_str().unwrap_or("-").to_owned();
        [
            word(&order["status"]),
            word(&order["payment"]["status"]),
            word(&order["exception"]),
        ]
    }

    async fn deadline(&self, order: Uuid) -> usize {
        let past = "UPDATE orders SET payment_expires_at = now() - interval '1 minute',
                        expiry_next_at = NULL WHERE id = $1 AND status = 'pending'";
        self.sql(past, order).await;
        let (db, cfg) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        payments::expire_due(db, cfg, &PublicUrls::default(), 100)
            .await
            .unwrap()
    }

    pub(crate) async fn starts_again(&self, placed: &Placed) -> (StatusCode, Value) {
        let url = format!("{}/payment-attempts", placed.page);
        let call = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = self.pay.sf(call).await;
        (status, body)
    }

    pub(crate) async fn minutes_to_the_next_question(&self, attempt: Uuid) -> Option<i64> {
        let sql = "SELECT round(extract(epoch FROM ask_at - now()) / 60)::bigint
                   FROM payment_attempts WHERE id = $1";
        let next = sqlx::query_scalar(sql).bind(attempt);
        next.fetch_one(&mut *self.tx().await).await.unwrap()
    }
}

async fn shop(db: &PgPool, name: &str) -> Ctx {
    let mut c = setup_shop(db.clone(), name, &format!("acct_{name}")).await;
    c.has_paypal().await;
    c.offers("paypal", true).await;
    c
}

async fn started(c: &Ctx) -> (Placed, Uuid, String) {
    let placed = c.place("paypal").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    (placed, last_attempt(&order), id)
}

const PAID: [&str; 3] = ["confirmed", "paid", "-"];
const WAITS: [&str; 3] = ["pending", "unpaid", "-"];
const EXPIRED: [&str; 3] = ["cancelled", "expired", "-"];
const LATE: [&str; 3] = ["cancelled", "paid", "late_payment"];

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_agrees_at_paypal_and_the_money_is_taken_once(db: PgPool) {
    let c = shop(&db, "one").await;
    let (placed, attempt, id) = started(&c).await;
    let order = c.order(placed.id).await;
    let sent = c.paypal.sent.lock().unwrap()[0].clone();
    let unit = &sent["purchase_units"][0];
    assert_eq!(sent["intent"], "CAPTURE");
    assert_eq!(
        unit["amount"],
        json!({"currency_code": "CZK", "value": "208.00"})
    );
    assert_eq!(unit["custom_id"], json!(attempt));
    let number = order["order"]["number"].as_str().unwrap();
    let invoice = unit["invoice_id"].as_str().unwrap();
    assert!(invoice.starts_with(&format!("{number}-")), "{invoice}");
    let page = placed.page.replace("/storefront/v1/orders/", "/o/");
    let how = &sent["payment_source"]["paypal"]["experience_context"];
    for back in ["return_url", "cancel_url"] {
        let back = how[back].as_str().unwrap();
        assert!(back.starts_with("http") && back.ends_with(&page), "{back}");
    }
    assert_eq!(
        how["payment_method_preference"],
        "IMMEDIATE_PAYMENT_REQUIRED"
    );
    assert_eq!(how["shipping_preference"], "NO_SHIPPING");
    let personal = sent.to_string();
    assert!(!personal.contains('@'), "PayPal gets no e-mail: {sent}");

    c.paypal_writes(attempt, &id).await;
    assert_eq!(c.stands(placed.id).await, WAITS, "nobody has agreed yet");
    let link =
        json!({"type": "redirect", "url": format!("https://paypal.test/checkoutnow?token={id}")});
    let (status, body) = c.open_form(&placed, attempt).await;
    assert_eq!((status, &body["action"]), (StatusCode::OK, &link));

    c.paypal.customer_agrees(&id);
    c.sql(
        "UPDATE payment_attempts SET asked_at = NULL WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal_writes(attempt, &id).await;
    assert_eq!(c.stands(placed.id).await, PAID);
    let taken: String = sqlx::query_scalar("SELECT capture_id FROM payment_attempts WHERE id = $1")
        .bind(attempt)
        .fetch_one(&mut *c.tx().await)
        .await
        .unwrap();
    assert_eq!(taken, format!("C{id}"));

    let asked = c.paypal.asked();
    c.paypal_writes(attempt, &id).await;
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.paypal.asked(), asked, "the answer was final");
    assert_eq!(asked[1], 1);
    assert_eq!(*c.paypal.tokens_given.lock().unwrap(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn coming_back_from_paypal_takes_the_money_at_once(db: PgPool) {
    let c = shop(&db, "back").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    let (status, body) = c.open_form(&placed, attempt).await;
    let taken = (StatusCode::CONFLICT, &json!("payment_at_bank"));
    assert_eq!((status, &body["code"]), taken);
    assert_eq!(c.stands(placed.id).await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_that_settle_at_once_take_the_money_once(db: PgPool) {
    let c = shop(&db, "both").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    let held = c.paypal.held.write().await;
    let answer = async {
        while c.paypal.asked()[1] == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let (status, body) = c.open_form(&placed, attempt).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        drop(held);
    };
    tokio::join!(c.open_form(&placed, attempt), answer);
    assert_eq!(c.paypal.asked()[1], 1);
    assert_eq!(c.stands(placed.id).await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn whoever_agrees_after_the_payment_was_closed_is_not_charged(db: PgPool) {
    for how in ["staff", "deadline", "changed"] {
        let c = shop(&db, how).await;
        let (placed, attempt, id) = started(&c).await;
        let reads = c.paypal.asked();
        let expected = match how {
            "staff" => {
                let (status, body) = c.cancel(placed.id).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(c.paypal.asked(), reads, "closed without a question");
                "cancelled"
            }
            "deadline" => {
                assert_eq!(c.deadline(placed.id).await, 1);
                assert_eq!(c.stands(placed.id).await, EXPIRED);
                "cancelled"
            }
            _ => {
                c.change(placed.id, c.one_more()).await;
                "pending"
            }
        };
        c.paypal.customer_agrees(&id);
        c.paypal_writes(attempt, &id).await;
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.paypal.asked()[1], 0, "{how}");
        let stands = c.stands(placed.id).await;
        assert_eq!((stands[0].as_str(), stands[2].as_str()), (expected, "-"));
        assert_ne!(stands[1], "paid", "{how}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn whoever_agreed_in_time_is_charged_at_the_deadline(db: PgPool) {
    let c = shop(&db, "time").await;
    let (placed, _, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    assert_eq!(c.deadline(placed.id).await, 0);
    assert_eq!(c.stands(placed.id).await, PAID);
    assert_eq!(c.paypal.asked()[1], 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_never_takes_the_money_twice(db: PgPool) {
    for lost in [Capture::IsLost, Capture::CompletesWithoutAnswer] {
        let was_taken = lost == Capture::CompletesWithoutAnswer;
        let c = shop(&db, if was_taken { "taken" } else { "lost" }).await;
        let (placed, attempt, id) = started(&c).await;
        c.paypal.customer_agrees(&id);
        c.paypal.captures_will(lost);
        assert!(c.paypal_is_asked(attempt).await.is_err());
        assert_eq!(c.stands(placed.id).await, WAITS);
        let next = c.minutes_to_the_next_question(attempt).await;
        assert!(next.is_some_and(|minutes| minutes <= 5), "{next:?}");
        assert_eq!(c.deadline(placed.id).await, 0, "it waits for the answer");

        c.paypal.captures_will(Capture::Completes);
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.stands(placed.id).await, PAID);
        assert_eq!(c.paypal.asked()[1], if was_taken { 1 } else { 2 });
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_capture_of_an_order_paypal_has_forgotten_is_given_up_after_8_days(db: PgPool) {
    let c = shop(&db, "gone").await;
    let (_, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::IsLost);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    c.paypal.orders.lock().unwrap().clear();
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(5));
    c.sql(
        "UPDATE payment_attempts SET asked_since = now() - interval '9 days' WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.minutes_to_the_next_question(attempt).await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_capture_without_an_answer_outlives_the_order(db: PgPool) {
    for how in ["staff", "over"] {
        let c = shop(&db, how).await;
        let (placed, attempt, id) = started(&c).await;
        c.paypal.customer_agrees(&id);
        c.paypal.captures_will(Capture::CompletesWithoutAnswer);
        assert!(c.paypal_is_asked(attempt).await.is_err());
        *c.paypal.trouble.lock().unwrap() = Some(Trouble::Down);
        if how == "staff" {
            assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
        } else {
            let over = "UPDATE orders SET expiry_next_at = NULL,
                 payment_expires_at = now() - interval '24 hours 1 minute' WHERE id = $1";
            c.sql(over, placed.id).await;
            let (db, cfg) = (&c.pay.runtime, &c.pay.s.checkout.payments);
            let expired = payments::expire_due(db, cfg, &PublicUrls::default(), 100).await;
            assert_eq!(expired.unwrap(), 1);
        }
        *c.paypal.trouble.lock().unwrap() = None;
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.stands(placed.id).await, LATE, "{how}");
        assert_eq!(c.paypal.asked()[1], 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_paypal_says_when_staff_cancel_is_kept(db: PgPool) {
    let c = shop(&db, "heard").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::WaitsWithoutAnswer);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    let heard = "SELECT authorized_at IS NOT NULL AND capture_id IS NOT NULL
                 FROM payment_attempts WHERE id = $1";
    let heard: bool = sqlx::query_scalar(heard)
        .bind(attempt)
        .fetch_one(&mut *c.tx().await)
        .await
        .unwrap();
    assert!(heard, "the money is on its way");
    c.paypal.capture_becomes(&id, "COMPLETED");
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.stands(placed.id).await, LATE);
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_refused_after_staff_cancelled_leaves_no_money_on_its_way(db: PgPool) {
    let c = shop(&db, "denied").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::Waits);
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    assert_eq!(c.stands(placed.id).await, ["cancelled", "authorized", "-"]);
    c.paypal.capture_becomes(&id, "DECLINED");
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.stands(placed.id).await, ["cancelled", "failed", "-"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn paypal_is_heard_after_we_gave_the_payment_up(db: PgPool) {
    let c = shop(&db, "late").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::WaitsWithoutAnswer);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    let over = "UPDATE orders SET expiry_next_at = NULL,
         payment_expires_at = now() - interval '24 hours 1 minute' WHERE id = $1";
    c.sql(over, placed.id).await;
    let (db, cfg) = (&c.pay.runtime, &c.pay.s.checkout.payments);
    let expired = payments::expire_due(db, cfg, &PublicUrls::default(), 100).await;
    assert_eq!(expired.unwrap(), 1);
    c.paypal_is_asked(attempt).await.unwrap();
    let heard = "SELECT authorized_at IS NOT NULL FROM payment_attempts WHERE id = $1";
    let heard = sqlx::query_scalar::<_, bool>(heard).bind(attempt);
    assert!(heard.fetch_one(&mut *c.tx().await).await.unwrap());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_payment_is_closed_and_a_new_one_can_be_made(db: PgPool) {
    let c = shop(&db, "refused").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal
        .captures_will(Capture::Refuses("INSTRUMENT_DECLINED"));
    let (status, _) = c.open_form(&placed, attempt).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(c.stands(placed.id).await, ["pending", "failed", "-"]);

    c.paypal.captures_will(Capture::Completes);
    c.paypal_writes(attempt, &id).await;
    assert_eq!(c.paypal.asked()[1], 1, "PayPal still shows it as approved");
    let (status, again) = c.starts_again(&placed).await;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    let order = c.order(placed.id).await;
    let second = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    assert_ne!(second, id);
    c.paypal.customer_agrees(&second);
    c.paypal_is_asked(last_attempt(&order)).await.unwrap();
    assert_eq!(c.stands(placed.id).await, PAID);
    assert_eq!(*c.paypal.captures.lock().unwrap(), [id, second]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_we_do_not_know_decides_nothing(db: PgPool) {
    let c = shop(&db, "unknown").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal
        .captures_will(Capture::Refuses("DUPLICATE_INVOICE_ID"));
    assert!(c.paypal_is_asked(attempt).await.is_err());
    assert_eq!(c.stands(placed.id).await, WAITS);
    assert_eq!(c.deadline(placed.id).await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_changed_order_never_pays_the_old_amount(db: PgPool) {
    let c = shop(&db, "grown").await;
    let (placed, attempt, id) = started(&c).await;
    c.sql(
        "UPDATE orders SET total_minor = total_minor + 100 WHERE id = $1",
        placed.id,
    )
    .await;
    c.paypal.customer_agrees(&id);
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.paypal.asked()[1], 0);
    assert_eq!(c.stands(placed.id).await, WAITS);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_capture_of_the_right_amount_pays(db: PgPool) {
    let c = shop(&db, "amounts").await;
    let (placed, attempt, id) = started(&c).await;
    for (currency, value) in [("CZK", "20.80"), ("EUR", "208.00"), ("CZK", "x")] {
        let amount = json!({"currency_code": currency, "value": value});
        let capture = json!({"id": "C1", "status": "COMPLETED", "amount": amount});
        let unit = json!({"payments": {"captures": [capture]}});
        let taken = json!({"id": id, "status": "COMPLETED", "purchase_units": [unit]});
        c.paypal.orders.lock().unwrap().insert(id.clone(), taken);
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.stands(placed.id).await, WAITS, "{value} {currency}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_start_that_answers_with_another_amount_gives_no_link(db: PgPool) {
    let c = shop(&db, "reused").await;
    *c.paypal.refuses_starts.lock().unwrap() = true;
    let placed = c.place("paypal").await;
    *c.paypal.refuses_starts.lock().unwrap() = false;
    let attempt = last_attempt(&c.order(placed.id).await);
    let old = json!({"id": "OLD", "status": "PAYER_ACTION_REQUIRED",
        "purchase_units": [{"amount": {"currency_code": "CZK", "value": "1.00"}}],
        "links": [{"rel": "payer-action", "href": "https://paypal.test/old"}]});
    c.paypal.orders.lock().unwrap().insert("OLD".into(), old);
    let known = (attempt.to_string(), "OLD".to_owned());
    c.paypal.requests.lock().unwrap().extend([known]);
    let (status, body) = c.open_form(&placed, attempt).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(
        payment(&c.order(placed.id).await)["provider_ref"],
        Value::Null
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_paypal_has_forgotten_is_replaced(db: PgPool) {
    let c = shop(&db, "forgotten").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.orders.lock().unwrap().clear();
    let others = [("somebody else's".to_owned(), "X".to_owned())];
    *c.paypal.requests.lock().unwrap() = others.into();
    let (status, body) = c.open_form(&placed, attempt).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let now = payment(&c.order(placed.id).await)["provider_ref"].clone();
    assert_ne!(now, json!(id));
    let url = body["action"]["url"].as_str().unwrap();
    assert!(url.ends_with(now.as_str().unwrap()), "{url}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_message_gets_the_same_answer_and_asks_at_most_every_10_seconds(db: PgPool) {
    let c = shop(&db, "messages").await;
    let (_, attempt, id) = started(&c).await;
    c.sql(
        "UPDATE payment_attempts SET ask_at = NULL WHERE id = $1",
        attempt,
    )
    .await;
    let approved = |id: &str| {
        json!({"event_type": "CHECKOUT.ORDER.APPROVED", "resource": {"id": id}}).to_string()
    };
    let right = c.hears(RANDOM, &approved("5O190127TN364715T")).await;
    assert_eq!(right.0, StatusCode::OK);
    for (random, body) in [
        ("f".repeat(64), approved(&id)),
        ("x".into(), approved(&id)),
        (RANDOM.into(), "{".into()),
        (RANDOM.into(), "[]".into()),
        (RANDOM.into(), approved("../../x")),
    ] {
        assert_eq!(c.hears(&random, &body).await, right, "{random} {body}");
    }
    let jobs = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.ask'";
    let jobs = async || -> i64 { sqlx::query_scalar(jobs).fetch_one(&db).await.unwrap() };
    assert_eq!(jobs().await, 0);
    let big = json!({"resource": {"id": id}, "x": "y".repeat(70_000)});
    let (status, _) = c.hears(RANDOM, &big.to_string()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = c.hears(&"f".repeat(64), &big.to_string()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);

    let before = c.paypal.asked()[0];
    for _ in 0..5 {
        assert_eq!(c.hears(RANDOM, &approved(&id)).await, right);
    }
    assert_eq!(jobs().await, 1, "one question is enough");
    for _ in 0..3 {
        c.paypal_writes(attempt, &id).await;
    }
    assert_eq!(c.paypal.asked()[0], before + 1);
    assert_eq!(jobs().await, 2);
    let later = "SELECT extract(epoch FROM ask_at - now())::bigint FROM payment_attempts";
    let later: Option<i64> = sqlx::query_scalar(later)
        .fetch_one(&mut *c.tx().await)
        .await
        .unwrap();
    assert!(
        later.is_some_and(|s| (5..=10).contains(&s)),
        "asked again soon: {later:?}"
    );

    let capture = json!({"event_type": "PAYMENT.CAPTURE.PENDING", "resource": {"id": "C1",
        "supplementary_data": {"related_ids": {"order_id": id}}}});
    c.sql(
        "UPDATE payment_attempts SET asked_at = NULL WHERE id = $1",
        attempt,
    )
    .await;
    c.hears(RANDOM, &capture.to_string()).await;
    c.paypal_is_asked_if_due(attempt).await.unwrap();
    assert_eq!(
        c.paypal.asked()[0],
        before + 2,
        "a message about a capture names the order too"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pending_capture_pays_nothing_and_holds_the_order_for_7_days(db: PgPool) {
    for (end, expected) in [("COMPLETED", PAID), ("DENIED", ["pending", "failed", "-"])] {
        let c = shop(&db, &end.to_lowercase()).await;
        let (placed, attempt, id) = started(&c).await;
        c.paypal.customer_agrees(&id);
        c.paypal.captures_will(Capture::Waits);
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(
            c.paypal.orders.lock().unwrap()[&id]["status"],
            "COMPLETED",
            "the order says so already"
        );
        assert_eq!(c.stands(placed.id).await, ["pending", "authorized", "-"]);
        let asked = c.paypal.asked()[0];
        assert_eq!(c.deadline(placed.id).await, 0);
        assert_eq!(c.paypal.asked()[0], asked, "the plan of questions asks");
        let order = c.order(placed.id).await;
        let held = |e: &&Value| e["kind"] == "payment_held";
        let held: Vec<_> = order["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(held)
            .collect();
        assert_eq!(held.len(), 1, "told once");
        assert_eq!(held[0]["data"]["reason"], "UNILATERAL");
        let order = order["order"]["payment"].clone();
        assert_eq!(order["at_bank"]["accepted"], true, "nobody is asked to pay");
        let until = order["checking_until"].as_str().unwrap().parse();
        let until: chrono::DateTime<chrono::Utc> = until.unwrap();
        assert_eq!(
            (until - chrono::Utc::now()).num_hours(),
            7 * 24 - 1,
            "{until}"
        );

        let end = if end == "DENIED" { "DECLINED" } else { end };
        c.paypal.capture_becomes(&id, end);
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.stands(placed.id).await, expected);
        assert_eq!(c.paypal.asked()[1], 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn paypal_is_asked_after_2_10_and_30_minutes(db: PgPool) {
    let c = shop(&db, "pace").await;
    let (_, attempt, _) = started(&c).await;
    assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(2));
    for (age, next) in [(2, Some(8)), (10, Some(20)), (30, None)] {
        let mut tx = c.tx().await;
        sqlx::query(
            "UPDATE payment_attempts SET asked_since = now() - make_interval(mins => $2)
             WHERE id = $1",
        )
        .bind(attempt)
        .bind(age)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.minutes_to_the_next_question(attempt).await, next, "{age}");
    }
    let due = "UPDATE payment_attempts SET ask_at = now() WHERE id = $1";
    c.sql(due, attempt).await;
    let before = c.paypal.asked()[0];
    let (db, cfg) = (&c.pay.runtime, &c.pay.s.checkout.payments);
    assert_eq!(questions::ask_due(db, cfg, 10).await.unwrap(), 1);
    assert_eq!(c.paypal.asked()[0], before + 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_opened_days_later_is_asked_about_like_a_new_one(db: PgPool) {
    let c = shop(&db, "days").await;
    *c.paypal.refuses_starts.lock().unwrap() = true;
    let placed = c.place("paypal").await;
    *c.paypal.refuses_starts.lock().unwrap() = false;
    let attempt = last_attempt(&c.order(placed.id).await);
    let days_ago = "UPDATE payment_attempts SET created_at = now() - interval '2 days'
                    WHERE id = $1";
    c.sql(days_ago, attempt).await;
    let opens = async || {
        let (status, body) = c.open_form(&placed, attempt).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(2));
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(10));
    };
    opens().await;
    c.sql(
        "UPDATE payment_attempts SET asked_since = now() - interval '7 hours', ask_at = NULL
         WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal.orders.lock().unwrap().clear();
    c.paypal.requests.lock().unwrap().clear();
    opens().await;

    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap();
    c.sql(
        "UPDATE payment_attempts SET asked_since = now() - interval '1 day' WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal.customer_agrees(id);
    c.paypal.captures_will(Capture::Waits);
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(5));
}

#[sqlx::test(migrations = "../../migrations")]
async fn repeated_captures_keep_the_plan_of_the_first(db: PgPool) {
    let c = shop(&db, "plan").await;
    let (_, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::IsLost);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    c.sql(
        "UPDATE payment_attempts SET asked_since = now() - interval '2 hours' WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal.captures_will(Capture::Waits);
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.paypal.asked()[1], 2);
    assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(60));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_key_holds_the_account_for_8_days_at_most(db: PgPool) {
    let c = shop(&db, "keys").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    c.paypal.captures_will(Capture::IsLost);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    *c.paypal.token.lock().unwrap() += 1;
    *c.paypal.refuses_keys.lock().unwrap() = true;
    let removes = async || c.pay.admin(Call::delete(ACCOUNT), &c.pay.owner).await;
    for (days, next) in [("7 days", true), ("8 days 1 hour", false)] {
        let mut tx = c.tx().await;
        sqlx::query(
            "UPDATE payment_attempts SET asked_since = now() - $2::text::interval WHERE id = $1",
        )
        .bind(attempt)
        .bind(days)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert!(c.paypal_is_asked(attempt).await.is_err());
        let asked_again = c.minutes_to_the_next_question(attempt).await.is_some();
        assert_eq!(asked_again, next, "{days}");
        assert_eq!(removes().await.0 == StatusCode::CONFLICT, next, "{days}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_account_that_is_gone_can_be_entered_again_while_a_payment_is_open(db: PgPool) {
    let c = shop(&db, "gone").await;
    let (_, attempt, _) = started(&c).await;
    c.sql(
        "DELETE FROM carrier_accounts WHERE carrier = 'paypal' AND $1 IS NOT NULL",
        attempt,
    )
    .await;
    let same = json!({"settings": {"client_id": "shop", "client_secret": "good"}});
    let (status, body) = c.pay.admin(Call::put(ACCOUNT, same), &c.pay.owner).await;
    assert!(status.is_success(), "{status} {body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_difference_of_a_change_is_taken_only_while_the_change_waits(db: PgPool) {
    let c = shop(&db, "more").await;
    for dropped in [false, true] {
        let id = c.sell("bank_transfer").await;
        c.sql(
            "UPDATE orders SET payment_method = 'paypal' WHERE id = $1",
            id,
        )
        .await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        let attempt = last_attempt(&asked);
        let (status, body) = c.open_from_email(attempt).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let order = c.order(id).await;
        let reference = payment(&order)["provider_ref"].as_str().unwrap();
        if dropped {
            let edit = change_of(&order)["id"].clone();
            let (status, body) = c.drop_change(id, &edit).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        }
        c.paypal.customer_agrees(reference);
        c.paypal_is_asked(attempt).await.unwrap();
        assert_eq!(c.paypal.asked()[1], 1, "only the first");
        let after = c.order(id).await;
        assert_eq!(change_of(&after), &Value::Null);
        let grown = after["order"]["total"] != order["order"]["total"];
        assert_eq!(grown, !dropped);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_token_is_replaced(db: PgPool) {
    let c = shop(&db, "token").await;
    let (placed, attempt, id) = started(&c).await;
    c.paypal.customer_agrees(&id);
    *c.paypal.token.lock().unwrap() += 1;
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.stands(placed.id).await, PAID);
    assert_eq!(*c.paypal.tokens_given.lock().unwrap(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_account_stays_while_a_payment_is_open(db: PgPool) {
    let c = shop(&db, "account").await;
    let (placed, attempt, id) = started(&c).await;
    let other = json!({"settings": {"client_id": "other", "client_secret": "good"}});
    for call in [Call::put(ACCOUNT, other), Call::delete(ACCOUNT)] {
        let (status, body) = c.pay.admin(call, &c.pay.owner).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "paypal_open_payments");
    }
    c.paypal.customer_agrees(&id);
    c.paypal_is_asked(attempt).await.unwrap();
    assert_eq!(c.stands(placed.id).await, PAID);
    let (status, body) = c.pay.admin(Call::delete(ACCOUNT), &c.pay.owner).await;
    assert!(status.is_success(), "{status} {body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn it_is_offered_in_the_currencies_paypal_takes_and_while_it_is_on(db: PgPool) {
    let c = shop(&db, "offer").await;
    let url = format!("/admin/v1/markets/{}/payment-methods", c.pay.shop.cz);
    let offered = async || {
        let (status, body) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap().clone();
        let paypal = items.into_iter().find(|m| m["kind"] == "paypal").unwrap();
        paypal["unavailable_reason"].clone()
    };
    assert_eq!(offered().await, Value::Null);
    let mut tx = c.tx().await;
    for sql in [
        "INSERT INTO platform.exchange_rates (currency, fixing_date, amount, rate_milli)
         VALUES ('HUF', (now() AT TIME ZONE 'Europe/Prague')::date, 100, 6500)
         ON CONFLICT DO NOTHING",
        "UPDATE markets SET price_list_id = NULL WHERE code = 'cz'",
        "UPDATE markets SET currency = 'HUF' WHERE code = 'cz'",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(offered().await, "paypal_currency");
    let mut tx = c.tx().await;
    let off = accounts::set_enabled(&mut tx, "t", ModuleKind::Paypal, false);
    off.await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(offered().await, "paypal_off");
}
