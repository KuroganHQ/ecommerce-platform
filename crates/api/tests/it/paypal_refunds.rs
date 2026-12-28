use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::Ctx;
use crate::payment_providers::{
    ACCEPTED, CONFLICT, DONE, NOTHING, News, REFUSED, SILENT, StandIn, payment,
};

const PAYPAL: StandIn = StandIn::Paypal;
const ACCOUNT: &str = "/admin/v1/modules/paypal/account";

impl Ctx {
    async fn sold(&self) -> (Uuid, Value, String) {
        let id = self.sell("paypal").await;
        let paid = payment(&self.order(id).await).clone();
        let order = paid["provider_ref"].as_str().unwrap().to_owned();
        (id, paid, order)
    }

    async fn made_by(&self, order: Uuid) -> Vec<(i64, String, String)> {
        sqlx::query_as(
            "SELECT amount_minor, status, coalesce(reason, '-') FROM refunds WHERE order_id = $1
             ORDER BY reason NULLS FIRST, amount_minor",
        )
        .bind(order)
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }

    async fn checks_the_status(&self, refund: Uuid) -> (StatusCode, Value) {
        let check = format!("/admin/v1/refunds/{refund}/retry?check=true");
        self.as_owner(&check, json!({})).await
    }

    fn refunds_asked(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.paypal.refunds_asked.lock().unwrap())
    }

    fn numbers_asked(&self) -> Vec<Uuid> {
        let asked = self.refunds_asked().into_iter();
        asked.map(|(number, _)| number.parse().unwrap()).collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn paypal_gets_the_amount_and_our_number_twice(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, ..) = c.sold().await;
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    let sent = json!({"custom_id": refund,
                      "amount": {"currency_code": "CZK", "value": "79.00"}});
    assert_eq!(c.refunds_asked(), [(refund.to_string(), sent)]);
    assert_eq!(c.paid_back(id).await, [7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_of_another_amount_under_our_number_settles_nothing(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, order) = c.sold().await;
    *c.paypal.refunds_are.lock().unwrap() = "another amount";
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(c.numbers_asked(), [refund]);
    let stays_open = async |after: &str| {
        assert_eq!(c.refunds(id).await, [(7_900, "pending".into())], "{after}");
        assert_eq!(c.payment_status(id).await, "paid", "{after}");
        assert!(c.numbers_asked().is_empty(), "{after}: sent again");
    };
    c.paypal_writes_of_refunds(&paid).await;
    stays_open("a message").await;
    assert!(c.job(refund).await.is_err());
    stays_open("our job").await;
    assert_eq!(c.checks_the_status(refund).await.0, SILENT);
    stays_open("a check by staff").await;
    assert_eq!(c.paypal.refunds_of(&order).len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_by_staff_brings_every_refund_of_the_payment(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, _, order) = c.sold().await;
    PAYPAL.answers_refunds_with(&c, ACCEPTED);
    let (_, refund) = c.return_shipping(id).await;
    c.paypal.refund_becomes(&order, refund, "COMPLETED");
    c.paypal.has_refunded(&order, None, 1_000, "COMPLETED");
    let (status, body) = c.checks_the_status(refund).await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("succeeded"))
    );
    assert_eq!(c.paid_back(id).await, [8_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_by_staff_settles_a_refund_made_in_paypal(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, order) = c.sold().await;
    c.paypal.has_refunded(&order, None, 1_000, "PENDING");
    c.paypal_writes_of_refunds(&paid).await;
    let refund = c.refund_ids(id).await[0];
    let ends = |status: &str| {
        let mut orders = c.paypal.orders.lock().unwrap();
        let payments = &mut orders.get_mut(&order).unwrap()["purchase_units"][0]["payments"];
        payments["refunds"][0]["status"] = json!(status);
    };
    for (at_paypal, read) in [("PENDING", "pending"), ("COMPLETED", "succeeded")] {
        ends(at_paypal);
        let (_, body) = c.checks_the_status(refund).await;
        assert_eq!(c.refund_state(refund).await, read, "{body}");
    }
    assert_eq!(c.paid_back(id).await, [1_000]);
    assert!(c.numbers_asked().is_empty(), "nothing is sent for it");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_made_in_paypal_is_recorded_once(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, order) = c.sold().await;
    assert_eq!(c.return_shipping(id).await.0, StatusCode::CREATED);
    let total = paid["amount_minor"].as_i64().unwrap();
    let there = "made in PayPal".to_owned();
    let mut expected = vec![(7_900, "succeeded".to_owned(), "-".to_owned())];
    for (amount, shown) in [(1_000, "partially_refunded"), (total - 8_900, "refunded")] {
        c.paypal.has_refunded(&order, None, amount, "COMPLETED");
        expected.push((amount, "succeeded".into(), there.clone()));
        for _ in 0..2 {
            c.paypal_writes_of_refunds(&paid).await;
            assert_eq!(c.made_by(id).await, expected);
            assert_eq!(c.payment_status(id).await, shown);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_made_in_paypal_is_asked_about_until_paypal_answers(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, order) = c.sold().await;
    let attempt = paid["id"].as_str().unwrap().parse().unwrap();
    c.sql(
        "UPDATE payment_attempts SET asked_at = NULL, asked_since = now() - interval '9 days'
         WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal.has_refunded(&order, None, 1_000, "COMPLETED");
    *c.paypal.token.lock().unwrap() += 1;
    *c.paypal.refuses_keys.lock().unwrap() = true;
    c.hears_of_a_refund_of(&format!("C{order}")).await;
    assert!(c.paypal_is_asked_if_due(attempt).await.is_err());
    assert_eq!(c.made_by(id).await, []);
    assert_eq!(c.minutes_to_the_next_question(attempt).await, Some(5));

    *c.paypal.refuses_keys.lock().unwrap() = false;
    c.sql(
        "UPDATE payment_attempts SET ask_at = now() WHERE id = $1",
        attempt,
    )
    .await;
    c.paypal_is_asked_if_due(attempt).await.unwrap();
    let there = (1_000, "succeeded".into(), "made in PayPal".into());
    assert_eq!(c.made_by(id).await, [there]);
    assert_eq!(c.minutes_to_the_next_question(attempt).await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_a_refund_counts_only_for_a_capture_of_the_shop(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (_, paid, order) = c.sold().await;
    let jobs = async || -> i64 {
        let jobs = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.ask'";
        sqlx::query_scalar(jobs).fetch_one(&db).await.unwrap()
    };
    let before = jobs().await;
    for capture in ["C5O190127TN364715T", "", "../x", &order] {
        c.hears_of_a_refund_of(capture).await;
    }
    assert_eq!(jobs().await, before);
    c.sql(
        "UPDATE payment_attempts SET asked_at = NULL WHERE id = $1",
        paid["id"].as_str().unwrap().parse().unwrap(),
    )
    .await;
    for _ in 0..5 {
        c.hears_of_a_refund_of(&format!("C{order}")).await;
    }
    assert_eq!(jobs().await, before + 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_order_paypal_no_longer_shows_is_never_refunded_twice(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    for minutes in [59, 61] {
        let (id, ..) = c.sold().await;
        PAYPAL.answers_refunds_with(&c, NOTHING);
        let (status, refund) = c.return_shipping(id).await;
        assert_eq!(status, StatusCode::CREATED);
        PAYPAL.answers_refunds_with(&c, DONE);
        c.paypal.forgets_orders(true);
        let mut tx = c.tx().await;
        sqlx::query(
            "UPDATE refunds SET created_at = now() - make_interval(mins => $2) WHERE id = $1",
        )
        .bind(refund)
        .bind(minutes)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        c.refunds_asked();
        let (status, body) = c.retry(refund).await;
        let sent = c.refunds_asked().len();
        if minutes < 60 {
            assert_eq!((status, sent), (StatusCode::OK, 1), "{body}");
        } else {
            assert_eq!((status, sent), (CONFLICT, 0), "{body}");
            assert_eq!(body["code"], "refund_look_there");
            assert!(c.job(refund).await.is_err());
            let (status, body) = c.checks_the_status(refund).await;
            assert_eq!(
                (status, &body["code"]),
                (CONFLICT, &json!("refund_look_there")),
                "{body}"
            );
            assert_eq!(c.refund_state(refund).await, "pending");
        }
        c.paypal.forgets_orders(false);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_that_came_after_the_order_was_cancelled_goes_back(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let placed = c.place("paypal").await;
    let paid = payment(&c.order(placed.id).await).clone();
    let (order, attempt) = (
        paid["provider_ref"].as_str().unwrap(),
        paid["id"].as_str().unwrap().parse().unwrap(),
    );
    c.paypal.is_captured_without_an_answer(order);
    assert!(c.paypal_is_asked(attempt).await.is_err());
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    c.paypal.ends(order, "COMPLETED");
    c.paypal_is_asked(attempt).await.unwrap();
    let late = c.order(placed.id).await;
    assert_eq!(late["order"]["exception"], "late_payment");
    let url = format!("/admin/v1/orders/{}/exception/refund", placed.id);
    for (answer, code) in [
        ("REFUND_FAILED_INSUFFICIENT_FUNDS", "refund_no_balance"),
        ("REFUND_TIME_LIMIT_EXCEEDED", "refund_too_late"),
    ] {
        *c.paypal.refunds_are.lock().unwrap() = answer;
        let (status, body) = c.as_owner(&url, json!({})).await;
        assert_eq!((status, &body["code"]), (CONFLICT, &json!(code)));
    }
    PAYPAL.answers_refunds_with(&c, DONE);
    let (status, body) = c.as_owner(&url, json!({})).await;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(c.paid_back(placed.id).await, [20_800]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_read_why_paypal_gives_nothing_back(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, ..) = c.sold().await;
    for (answer, code) in [
        ("REFUND_FAILED_INSUFFICIENT_FUNDS", "refund_no_balance"),
        ("REFUND_TIME_LIMIT_EXCEEDED", "refund_too_late"),
        ("TRANSACTION_DISPUTED", "refund_disputed"),
        ("REFUND_NOT_ALLOWED", "refund_rejected"),
    ] {
        *c.paypal.refunds_are.lock().unwrap() = answer;
        let (status, body) = c.refund(id, json!({"shipping": true})).await;
        assert_eq!((status, &body["code"]), (CONFLICT, &json!(code)));
    }
    assert_eq!(c.documents(id).await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_waiting_refund_keeps_the_account_for_8_days(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, _) = c.sold().await;
    PAYPAL.answers_refunds_with(&c, ACCEPTED);
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    let removes = async || c.pay.admin(Call::delete(ACCOUNT), &c.pay.owner).await;
    let (status, body) = removes().await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("paypal_open_payments"))
    );
    PAYPAL.says(&c, "", &paid, News::Refund(refund, DONE)).await;
    assert_eq!(c.paid_back(id).await, [7_900]);
    let (second, ..) = c.sold().await;
    assert_eq!(c.return_shipping(second).await.0, StatusCode::CREATED);
    c.sql(
        "UPDATE refunds SET created_at = now() - interval '8 days 1 minute' WHERE order_id = $1",
        second,
    )
    .await;
    let (status, body) = removes().await;
    assert!(status.is_success(), "{status} {body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeat_after_a_no_has_its_own_number_and_after_no_answer_the_same(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, _) = c.sold().await;
    PAYPAL.answers_refunds_with(&c, ACCEPTED);
    let (status, failed) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    PAYPAL
        .says(&c, "", &paid, News::Refund(failed, REFUSED))
        .await;
    assert_eq!(c.refunds(id).await, [(7_900, "failed".into())]);
    PAYPAL.answers_refunds_with(&c, DONE);
    let (status, body) = c.retry(failed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [7_900]);
    let sent = c.numbers_asked();
    assert_eq!(sent, c.refund_ids(id).await);
    assert_eq!((sent.len(), sent[0]), (2, failed));

    let (refused, ..) = c.sold().await;
    PAYPAL.answers_refunds_with(&c, REFUSED);
    assert_eq!(c.return_shipping(refused).await.0, CONFLICT);
    PAYPAL.answers_refunds_with(&c, DONE);
    assert_eq!(c.return_shipping(refused).await.0, StatusCode::CREATED);
    let sent = c.numbers_asked();
    assert_eq!(sent, c.refund_ids(refused).await);
    assert_eq!(sent.len(), 2);

    let (silent, _, order) = c.sold().await;
    PAYPAL.answers_refunds_with(&c, NOTHING);
    let (status, waiting) = c.return_shipping(silent).await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(c.job(waiting).await.is_err());
    assert_eq!(c.numbers_asked(), [waiting; 2]);
    c.paypal
        .has_refunded(&order, Some(waiting), 7_900, "COMPLETED");
    c.job(waiting).await.unwrap();
    assert!(c.numbers_asked().is_empty(), "found there, not sent again");
    assert_eq!(c.paid_back(silent).await, [7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_may_come_before_the_answer_to_the_refund(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, paid, order) = c.sold().await;
    let finishes = async {
        let arrived = || !c.paypal.refunds_asked.lock().unwrap().is_empty();
        for _ in 0..1_000 {
            if arrived() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(arrived(), "PayPal was never asked for the refund");
        let refund = c.refund_ids(id).await[0];
        c.paypal
            .has_refunded(&order, Some(refund), 7_900, "COMPLETED");
        c.paypal_writes_of_refunds(&paid).await;
        assert_eq!(c.paid_back(id).await, [7_900]);
    };
    let asks = c.return_shipping(id);
    let (status, _) = PAYPAL.hold_answers_until(&c, finishes, asks).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(c.refunds(id).await, [(7_900, "succeeded".into())]);
    assert_eq!(c.payment_status(id).await, "partially_refunded");
    assert_eq!(c.documents(id).await.len(), 2);
    assert_eq!(c.told_about_refunds().await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_waits_for_its_account_to_be_entered_again(db: PgPool) {
    let c = PAYPAL.shop(&db, "paypal").await;
    let (id, ..) = c.sold().await;
    let (status, body) = c.pay.admin(Call::delete(ACCOUNT), &c.pay.owner).await;
    assert!(status.is_success(), "{status} {body}");
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    let enters = async |client: &str| {
        let settings = json!({"settings": {"client_id": client, "client_secret": "good"}});
        c.pay
            .admin(Call::put(ACCOUNT, settings), &c.pay.owner)
            .await
    };
    let (status, body) = enters("shop").await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = enters("another").await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("paypal_open_payments"))
    );
    c.job(refund).await.unwrap();
    c.job(refund).await.unwrap();
    assert_eq!(c.numbers_asked(), [refund]);
    assert_eq!(c.paid_back(id).await, [7_900]);
}
