use std::sync::Arc;

use axum::http::StatusCode;
use commerce::checkout::Settings;
use commerce::orders::PAID_EVENT;
use commerce::payments::{Payments, stripe};
use commerce::staff_mail;
use platform::config::StripeMode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Placed, last_attempt, line_id, setup};
use crate::paid_order_edits::without;

async fn with_keys(db: PgPool) -> Ctx {
    let mut c = setup(db).await;
    let payments = c.pay.s.checkout.payments.clone();
    c.pay.s.checkout = Arc::new(Settings {
        payments: Payments {
            stripe: Some(c.stripe.client(StripeMode::Test).await),
            ..payments
        },
        packeta: None,
    });
    c
}

impl Ctx {
    async fn intent(&self, attempt: Uuid) -> (String, i64) {
        let row =
            sqlx::query_as("SELECT provider_ref, amount_minor FROM payment_attempts WHERE id = $1");
        let row = row.bind(attempt).fetch_one(&mut *self.tx().await).await;
        row.unwrap()
    }

    async fn charged(&self, attempt: Uuid, details: Value) {
        let (intent, amount) = self.intent(attempt).await;
        let charge = json!({"id": "ch_1", "object": "charge", "payment_intent": intent,
            "amount": amount, "currency": "czk", "payment_method_details": details});
        self.stripe_says("charge.succeeded", charge).await;
    }

    async fn intent_is(&self, attempt: Uuid, kind: &str) {
        let (intent, amount) = self.intent(attempt).await;
        let object = json!({"id": intent, "object": "payment_intent", "amount": amount,
            "currency": "czk", "metadata": {"attempt_id": attempt}});
        self.stripe_says(&format!("payment_intent.{kind}"), object)
            .await;
    }

    async fn mail(&self, template: &str) -> String {
        let sql = "SELECT body_text FROM email_messages WHERE template = $1
                   ORDER BY created_at DESC LIMIT 1";
        let mail = sqlx::query_scalar(sql).bind(template);
        mail.fetch_one(&mut *self.tx().await).await.unwrap()
    }

    async fn owns_two_domains(&self) {
        let mut tx = self.tx().await;
        for host in ["one.example", "two.example"] {
            sqlx::query(
                "INSERT INTO platform.domains (hostname, tenant_id, market_id) VALUES ($1, $2, $3)",
            )
            .bind(host)
            .bind(self.pay.shop.tenant)
            .bind(self.pay.shop.cz)
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query("UPDATE platform.domains SET verified_at = now() WHERE hostname = $1")
                .bind(host)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
    }

    async fn paid_with(&self, placed: &Placed) -> Value {
        self.order(placed.id).await["order"]["payment"]["paid_with"].clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn nobody_is_asked_to_pay_again_while_the_bank_confirms(db: PgPool) {
    let c = with_keys(db).await;
    let placed = c.place("stripe").await;
    let attempt = last_attempt(&c.order(placed.id).await);
    let (intent, _) = c.intent(attempt).await;
    for (status, next) in [
        ("requires_payment_method", "stripe"),
        ("requires_action", "stripe"),
        ("processing", "none"),
        ("succeeded", "none"),
        ("requires_payment_method", "stripe"),
    ] {
        c.stripe.becomes(&intent, status);
        let (code, body) = c.open_form(&placed, attempt).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        assert_eq!(body["action"]["type"], next, "{status}: {body}");
    }
    c.intent_is(attempt, "processing").await;
    assert_eq!(
        c.order(placed.id).await["order"]["payment"]["status"],
        "unpaid"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn unwanted_methods_are_excluded_and_a_stripe_that_cannot_exclude_still_takes_money(
    db: PgPool,
) {
    let c = with_keys(db).await;
    c.place("stripe").await;
    let sent = std::mem::take(&mut *c.stripe.bodies.lock().unwrap());
    assert_eq!(sent.len(), 1);
    for method in ["sepa_debit", "klarna", "paypal"] {
        let excluded = format!("excluded_payment_method_types%5B%5D={method}");
        assert!(sent[0].1.contains(&excluded), "{method}: {}", sent[0].1);
    }

    *c.stripe.refused_param.lock().unwrap() = Some("excluded_payment_method_types");
    let placed = c.place("stripe").await;
    let attempt = last_attempt(&c.order(placed.id).await);
    let (_, body) = c.open_form(&placed, attempt).await;
    assert_eq!(body["action"]["type"], "stripe", "{body}");
    let sent = std::mem::take(&mut *c.stripe.bodies.lock().unwrap());
    assert_eq!(sent.len(), 2, "once more, without the parameter");
    assert_eq!(sent[0].0, sent[1].0, "the same payment");
    assert!(!sent[1].1.contains("excluded_payment_method_types"));

    *c.stripe.refused_param.lock().unwrap() = Some("currency");
    c.place("stripe").await;
    assert_eq!(
        c.stripe.bodies.lock().unwrap().len(),
        1,
        "no other refusal is repeated"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_order_and_its_mails_name_the_method_the_customer_used(db: PgPool) {
    let c = with_keys(db).await;
    let card = |wallet: Value| json!({"type": "card", "card": {"last4": "4242", "wallet": wallet}});
    for (details, word, name) in [
        (json!({"type": "blik"}), json!("blik"), "BLIK"),
        (json!({"type": "p24"}), json!("p24"), "Przelewy24"),
        (card(Value::Null), json!("card"), "Platba kartou"),
        (
            card(json!({"type": "apple_pay"})),
            json!("apple_pay"),
            "Apple Pay",
        ),
        (
            card(json!({"type": "google_pay"})),
            json!("google_pay"),
            "Google Pay",
        ),
        (
            json!({"type": "brand_new"}),
            json!("brand_new"),
            "Online platba",
        ),
        (json!({"type": "<b>"}), Value::Null, "Online platba"),
    ] {
        let placed = c.place("stripe").await;
        let attempt = last_attempt(&c.order(placed.id).await);
        c.charged(attempt, details).await;
        c.intent_is(attempt, "succeeded").await;
        c.charged(attempt, json!({"type": "later_word"})).await;
        let order = c.order(placed.id).await;
        assert_eq!(order["order"]["payment"]["status"], "paid");
        let (said, paid) = (c.paid_with(&placed).await, "later_word");
        assert_eq!(said, if word.is_null() { json!(paid) } else { word });
        let text = order.to_string();
        let runs = text.split(|c: char| c != '-' && !c.is_ascii_hexdigit());
        let without_random_ids = runs.filter(|run| run.len() < 32);
        let mut numbers = without_random_ids.flat_map(|run| run.split(|c: char| !c.is_numeric()));
        assert!(
            !numbers.any(|digits| digits == "4242" || digits.len() >= 13),
            "the word only"
        );
        let (db, tenant) = (&c.pay.runtime, c.pay.shop.tenant);
        staff_mail::new_order(db, "http://admin.test", tenant, placed.id, PAID_EVENT)
            .await
            .unwrap();
        let mail = c.mail("staff_order").await;
        assert!(mail.contains(&format!("{name} (zaplaceno)")), "{mail}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_charge_that_is_not_ours_is_left_alone(db: PgPool) {
    let c = with_keys(db).await;
    let charge = json!({"object": "charge", "payment_intent": "pi_of_somebody",
        "payment_method_details": {"type": "blik"}});
    c.stripe_says("charge.succeeded", charge).await;
    let outcome: String = sqlx::query_scalar("SELECT outcome FROM platform.provider_events")
        .fetch_one(&c.pay.runtime)
        .await
        .unwrap();
    assert_eq!(outcome, "ignored");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_late_bank_payment_goes_the_way_of_every_late_payment(db: PgPool) {
    let c = with_keys(db).await;
    let placed = c.place("stripe").await;
    let attempt = last_attempt(&c.order(placed.id).await);
    c.sql(
        "UPDATE orders SET payment_expires_at = now() - interval '25 hours' WHERE id = $1",
        placed.id,
    )
    .await;
    c.charged(attempt, json!({"type": "p24"})).await;
    c.intent_is(attempt, "succeeded").await;
    let order = c.order(placed.id).await;
    assert_eq!(order["order"]["exception"], "late_payment");
    assert_eq!(c.paid_with(&placed).await, "p24");

    let failed = c.place("stripe").await;
    let attempt = last_attempt(&c.order(failed.id).await);
    c.sql(
        "UPDATE orders SET payment_expires_at = now() - interval '25 hours' WHERE id = $1",
        failed.id,
    )
    .await;
    c.intent_is(attempt, "payment_failed").await;
    let order = c.order(failed.id).await;
    assert_eq!(order["order"]["status"], "cancelled");
    assert_eq!(order["order"]["exception"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_of_a_bank_payment_ends_later_and_its_mail_names_the_account(db: PgPool) {
    let c = with_keys(db).await;
    for (method, text) in [("blik", "bankovní účet"), ("card", "na kartu")] {
        *c.stripe.refunds_are.lock().unwrap() = "pending";
        let placed = c.place("stripe").await;
        let attempt = last_attempt(&c.order(placed.id).await);
        c.charged(attempt, json!({"type": method})).await;
        c.intent_is(attempt, "succeeded").await;
        c.issue(placed.id).await;
        let url = format!("/admin/v1/orders/{}/refunds", placed.id);
        let (status, refund) = c.as_owner(&url, json!({"shipping": true})).await;
        assert_eq!(status, StatusCode::CREATED, "{refund}");
        assert_eq!(c.order(placed.id).await["refunds"][0]["status"], "pending");

        let (intent, _) = c.intent(attempt).await;
        let id = c.order(placed.id).await["refunds"][0]["id"].clone();
        let done = json!({"id": format!("re_{}", id.as_str().unwrap()), "object": "refund",
            "payment_intent": intent, "amount": 7900, "currency": "czk", "status": "succeeded",
            "metadata": {"refund_id": id}});
        c.stripe_says("refund.updated", done).await;
        assert_eq!(
            c.order(placed.id).await["refunds"][0]["status"],
            "succeeded"
        );
        let mail = c.mail("order_refunded").await;
        assert!(mail.contains(text), "{method}: {mail}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn mails_name_the_way_back_of_the_payments_that_are_refunded(db: PgPool) {
    let c = setup(db).await;
    let (card, account, mixed) = ("na kartu", "bankovní účet", "stejným způsobem");
    let paid_by_both = async |price, pieces| {
        let (id, order) = c.dearer_swap(price, pieces).await;
        c.sql(
            "UPDATE payment_attempts a SET paid_with = CASE WHEN EXISTS (SELECT FROM order_edits e
                 WHERE e.paid_attempt_id = a.id) THEN 'blik' ELSE 'card' END
             WHERE order_id = $1 AND status = 'succeeded'",
            id,
        )
        .await;
        let named = c.order(id).await["attempts"].as_array().unwrap().clone();
        let named: Vec<_> = named.iter().map(|a| a["paid_with"].clone()).collect();
        assert_eq!(named, [json!(null), json!("card"), json!("blik")]);
        (id, order)
    };

    let (id, order) = paid_by_both(20_000, 2).await;
    let one = json!([{"order_line_id": line_id(&order, 1), "quantity": 1}]);
    for (refund, way, back) in [
        (json!({"shipping": true}), card, [7_900, 0]),
        (json!({"lines": one}), account, [7_900, 20_000]),
        (json!({"lines": one}), mixed, [22_800, 25_100]),
    ] {
        let (status, body) = c.refund(id, refund).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(c.paid_back(id).await, back);
        let mail = c.mail("order_refunded").await;
        assert!(mail.contains(way), "{way}: {mail}");
    }

    for (price, line, way, back) in [
        (20_000, 0, card, [20_000, 0]),
        (40_000, 1, mixed, [14_900, 25_100]),
    ] {
        let (id, order) = paid_by_both(price, 1).await;
        c.change_paid(id, without(&order, line)).await;
        assert_eq!(c.paid_back(id).await, back);
        let mail = c.mail("order_changed").await;
        assert!(mail.contains(way), "{way}: {mail}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_account_reports_which_methods_it_has(db: PgPool) {
    let c = with_keys(db).await;
    let account = json!({"id": "acct_1", "object": "account", "charges_enabled": true,
        "details_submitted": true, "capabilities": {"card_payments": "active",
        "blik_payments": "active", "p24_payments": "pending", "transfers": "active",
        "odd_payments": {"no": "word"}}});
    c.stripe_says("account.updated", account).await;
    let call = Call::get("/admin/v1/payments/stripe");
    let (status, body) = c.pay.admin(call, &c.pay.employee).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["account"]["capabilities"],
        json!({"card_payments": "active", "blik_payments": "active", "p24_payments": "pending"})
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_account_that_gets_ready_orders_its_hosts_whoever_sees_it_first(db: PgPool) {
    let c = with_keys(db.clone()).await;
    let ordered = async || {
        let sql = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.stripe_hosts'";
        let jobs: i64 = sqlx::query_scalar(sql).fetch_one(&db).await.unwrap();
        jobs
    };
    let account = json!({"id": "acct_1", "object": "account", "charges_enabled": true,
        "details_submitted": true, "capabilities": {"card_payments": "active"}});
    let refresh = "/admin/v1/payments/stripe/refresh";
    for seen_first_by_the_admin in [true, false] {
        let before = ordered().await;
        let mut tx = c.tx().await;
        sqlx::query("UPDATE stripe_accounts SET charges_enabled = false")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        for by_the_admin in [seen_first_by_the_admin, !seen_first_by_the_admin] {
            if by_the_admin {
                let (status, body) = c.as_owner(refresh, json!({})).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["account"]["ready"], true);
            } else {
                c.stripe_says("account.updated", account.clone()).await;
            }
            assert_eq!(ordered().await, before + 1);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_writers_of_the_account_order_its_hosts_exactly_once(db: PgPool) {
    let c = with_keys(db.clone()).await;
    let count = async |sql| {
        let found: i64 = sqlx::query_scalar(sql).fetch_one(&db).await.unwrap();
        found
    };
    for (was_ready, jobs) in [(false, 0), (true, 1)] {
        let mut tx = c.tx().await;
        sqlx::query("UPDATE stripe_accounts SET charges_enabled = $1")
            .bind(was_ready)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut other_writer = c.tx().await;
        sqlx::query("UPDATE stripe_accounts SET charges_enabled = NOT charges_enabled")
            .execute(&mut *other_writer)
            .await
            .unwrap();
        let refresh = c.as_owner("/admin/v1/payments/stripe/refresh", json!({}));
        let ((status, body), ()) = tokio::join!(refresh, async {
            while count(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .await
                == 0
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            other_writer.commit().await.unwrap();
        });
        assert_eq!(status, StatusCode::OK, "{body}");
        let ordered = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.stripe_hosts'";
        assert_eq!(count(ordered).await, jobs, "ready before: {was_ready}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_host_taken_before_its_certificate_gets_its_wallets_once_that_stands(db: PgPool) {
    let c = with_keys(db).await;
    c.owns_two_domains().await;
    let client = c.pay.s.checkout.payments.stripe.clone().unwrap();
    let (db, tenant) = (c.pay.runtime.clone(), c.pay.shop.tenant);
    let run = async || stripe::register_hosts(&db, &client, tenant).await;
    let (one, two) = ("checkout.one.example", "checkout.two.example");
    let wallets = || c.stripe.hosts_with_wallets.lock().unwrap().clone();
    let validated = || std::mem::take(&mut *c.stripe.validated.lock().unwrap());

    *c.stripe.without_certificate.lock().unwrap() = vec![one];
    assert_eq!(run().await.unwrap(), 2);
    assert_eq!(wallets(), [two], "one is taken, without Apple Pay");
    run()
        .await
        .expect("a host that stays inactive fails no job");
    assert_eq!(
        (validated(), wallets()),
        (vec![one.into()], vec![two.into()])
    );

    c.stripe.without_certificate.lock().unwrap().clear();
    run().await.unwrap();
    assert_eq!(validated(), [one]);
    assert_eq!(wallets(), [two, one]);
    run().await.unwrap();
    assert_eq!(validated(), [""; 0], "nothing is left to ask");

    c.stripe.hosts_with_wallets.lock().unwrap().clear();
    *c.stripe.disabled_host.lock().unwrap() = Some(one);
    run().await.unwrap();
    assert_eq!(
        validated(),
        [two],
        "the merchant switched the other one off"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_hosts_customers_pay_on_are_registered_once(db: PgPool) {
    let c = with_keys(db).await;
    let client = c.pay.s.checkout.payments.stripe.clone().unwrap();
    let (db, tenant) = (c.pay.runtime.clone(), c.pay.shop.tenant);
    let register = async || stripe::register_hosts(&db, &client, tenant).await;
    register().await.unwrap();
    assert!(
        c.stripe.hosts.lock().unwrap().is_empty(),
        "never *.localhost"
    );
    let account = stripe::account(&mut c.tx().await).await.unwrap().unwrap();
    assert_eq!(
        account.capabilities["blik_payments"], "active",
        "a shop connected before we stored them"
    );

    c.owns_two_domains().await;
    *c.stripe.refused_host.lock().unwrap() = Some("checkout.one.example");
    assert!(register().await.is_err(), "the job tries again");
    assert_eq!(
        *c.stripe.hosts.lock().unwrap(),
        ["checkout.two.example"],
        "the other one is in"
    );
    *c.stripe.refused_host.lock().unwrap() = None;
    register().await.unwrap();
    register().await.unwrap();
    assert_eq!(
        *c.stripe.hosts.lock().unwrap(),
        ["checkout.two.example", "checkout.one.example"]
    );

    let mut tx = c.tx().await;
    sqlx::query(
        "UPDATE platform.checkout_origins SET history = 'merchant_attested_never_served',
             attested_by = 't', attested_at = now(), attestation_version = 1, mode = 'same_origin'
         WHERE hostname = 'one.example'",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    register().await.unwrap();
    assert!(
        c.stripe
            .hosts
            .lock()
            .unwrap()
            .contains(&"one.example".to_owned())
    );

    c.stripe.hosts.lock().unwrap().clear();
    let mut tx = c.tx().await;
    sqlx::query("UPDATE stripe_accounts SET charges_enabled = false")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    register().await.unwrap();
    assert!(
        c.stripe.hosts.lock().unwrap().is_empty(),
        "not before the account is ready"
    );
}
