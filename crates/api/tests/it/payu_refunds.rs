use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::payu::PayU;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt, setup_shop};
use crate::payment_deadline::PAYU_ACCOUNT;
use crate::payment_providers::{
    ACCEPTED, CONFLICT, DONE, NOTHING, News, REFUSED, StandIn, payment,
};
use crate::payu_payments::{KEY, account};

const PAYU: StandIn = StandIn::Payu;

impl Ctx {
    async fn waiting_refund(&self) -> (Uuid, Uuid, Value) {
        let id = self.sell("payu").await;
        PAYU.answers_refunds_with(self, ACCEPTED);
        let (status, refund) = self.return_shipping(id).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(self.refunds(id).await, [(7_900, "pending".into())]);
        (id, refund, payment(&self.order(id).await).clone())
    }

    fn numbers_sent(&self) -> Vec<Uuid> {
        std::mem::take(&mut *self.payu.refunds_asked.lock().unwrap())
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_no_refund_of_the_shop_is_not_kept(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let (id, refund, paid) = c.waiting_refund().await;
    let (_, second_refund, second_paid) = c.waiting_refund().await;
    let mut other = setup_shop(db.clone(), "other", "acct_2").await;
    other.has_payu(&["czk"]).await;
    let reference = |paid: &Value| paid["provider_ref"].as_str().unwrap().to_owned();
    let (order, second_order) = (reference(&paid), reference(&second_paid));
    let kept = async || -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM platform.provider_events),
                    (SELECT count(*) FROM queue.jobs WHERE kind = 'payments.provider_event')",
        )
        .fetch_one(&db)
        .await
        .unwrap()
    };
    let before = kept().await;

    let [ours, theirs] = [&c, &other].map(|shop| shop.pay.shop.tenant);
    let mut wrong: Vec<_> = (0..100)
        .map(|_| (ours, order.clone(), json!(Uuid::now_v7()), "FINALIZED"))
        .collect();
    wrong.extend([
        (
            ours,
            order.clone(),
            json!("not a number of ours"),
            "FINALIZED",
        ),
        (ours, order.clone(), Value::Null, "FINALIZED"),
        (ours, order.clone(), json!(second_refund), "FINALIZED"),
        (ours, second_order, json!(refund), "FINALIZED"),
        (ours, order.clone(), json!(refund), "PENDING"),
        (ours, order.clone(), json!(refund), "INVENTED"),
        (theirs, order.clone(), json!(refund), "FINALIZED"),
    ]);
    let mut taken = Vec::new();
    for (shop, order, number, status) in &wrong {
        let body = json!({"orderId": order, "refund": {"refundId": "1", "extRefundId": number,
                          "status": status}});
        let (code, answer) = c.sends_signed(&format!("{shop}/CZK"), &body, KEY).await;
        assert_eq!(code, StatusCode::OK, "{answer}");
        if answer["new"] != false {
            taken.push(body.to_string());
        }
    }
    assert!(taken.is_empty(), "{}", taken.join("\n"));
    assert_eq!(kept().await, before);

    c.payu.refund_becomes(refund, "FINALIZED");
    let upper = json!(refund.to_string().to_uppercase());
    for (number, new) in [
        (json!(refund), true),
        (json!(refund), false),
        (upper, false),
    ] {
        let answer = c
            .payu_says_of_refund(&order, &number, "FINALIZED", KEY)
            .await;
        assert_eq!(answer["new"], new);
        c.pay.process_events().await;
        assert_eq!(c.paid_back(id).await, [7_900]);
    }
    assert_eq!(kept().await, (before.0 + 1, before.1 + 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_a_refund_is_only_a_hint(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let (id, refund, paid) = c.waiting_refund().await;
    let order = paid["provider_ref"].as_str().unwrap();
    c.payu_says_of_refund(order, &json!(refund), "FINALIZED", KEY)
        .await;
    let event: Uuid =
        sqlx::query_scalar("SELECT id FROM platform.provider_events WHERE processed_at IS NULL")
            .fetch_one(&c.pay.runtime)
            .await
            .unwrap();
    let cfg = &c.pay.s.checkout.payments;
    let early = commerce::payments::events::process_event(&c.pay.runtime, cfg, event).await;
    assert!(
        early.is_err(),
        "PayU has not finished the refund: {early:?}"
    );
    assert_eq!(c.payment_status(id).await, "paid");

    c.payu.refund_becomes(refund, "FINALIZED");
    c.pay.process_events().await;
    assert_eq!(c.payment_status(id).await, "partially_refunded");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeat_after_a_no_has_its_own_number_and_after_no_answer_the_same(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let (id, cancelled, paid) = c.waiting_refund().await;
    let news = News::Refund(cancelled, REFUSED);
    PAYU.says(&c, "", &paid, news).await;
    c.pay.process_events().await;
    assert_eq!(c.refunds(id).await, [(7_900, "failed".into())]);
    PAYU.answers_refunds_with(&c, DONE);
    let (status, body) = c.retry(cancelled).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [7_900]);
    let sent = c.numbers_sent();
    assert_eq!(sent, c.refund_ids(id).await);
    assert_eq!((sent.len(), sent[0]), (2, cancelled));

    let refused = c.sell("payu").await;
    PAYU.answers_refunds_with(&c, REFUSED);
    assert_eq!(c.return_shipping(refused).await.0, CONFLICT);
    PAYU.answers_refunds_with(&c, DONE);
    assert_eq!(c.return_shipping(refused).await.0, StatusCode::CREATED);
    let sent = c.numbers_sent();
    assert_eq!(sent, c.refund_ids(refused).await);
    assert_eq!(sent.len(), 2);

    let silent = c.sell("payu").await;
    PAYU.answers_refunds_with(&c, NOTHING);
    let (status, waiting) = c.return_shipping(silent).await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(c.job(waiting).await.is_err());
    *c.payu.refunds_are.lock().unwrap() = "takes it silently";
    assert!(c.job(waiting).await.is_err());
    assert_eq!(c.numbers_sent(), [waiting; 3]);
    c.payu.refund_becomes(waiting, "FINALIZED");
    c.job(waiting).await.unwrap();
    assert!(c.numbers_sent().is_empty(), "found there, not sent again");
    assert_eq!(c.paid_back(silent).await, [7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_may_come_before_or_after_the_answer_to_the_refund(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    for before_the_answer in [true, false] {
        let id = c.sell("payu").await;
        let paid = payment(&c.order(id).await).clone();
        PAYU.answers_refunds_with(&c, ACCEPTED);
        let sent = c.payu.refunds.lock().unwrap().len();
        let finishes = async || {
            let arrived = || c.payu.refunds.lock().unwrap().len() > sent;
            for _ in 0..1_000 {
                if arrived() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(arrived(), "PayU was never asked for the refund");
            let refund = c.refund_ids(id).await[0];
            assert!(
                PAYU.says(&c, "", &paid, News::Refund(refund, DONE))
                    .await
                    .new
            );
            c.pay.process_events().await;
            assert_eq!(c.paid_back(id).await, [7_900]);
        };
        let status = if before_the_answer {
            let asks = c.return_shipping(id);
            PAYU.hold_answers_until(&c, finishes(), asks).await.0
        } else {
            let status = c.return_shipping(id).await.0;
            finishes().await;
            status
        };
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(c.refunds(id).await, [(7_900, "succeeded".into())]);
        assert_eq!(c.payment_status(id).await, "partially_refunded");
        assert_eq!(c.documents(id).await.len(), 2);
    }
    assert_eq!(c.told_about_refunds().await.len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_waiting_refund_keeps_the_account_for_two_weeks(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let (_, done, paid) = c.waiting_refund().await;
    let (status, body) = c.removes_payu().await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("payu_open_payments"))
    );
    let until: chrono::DateTime<chrono::Utc> = body["field"].as_str().unwrap().parse().unwrap();
    let days = (until - chrono::Utc::now()).num_days();
    assert!((13..=14).contains(&days), "{until}");
    PAYU.says(&c, "", &paid, News::Refund(done, DONE)).await;
    c.pay.process_events().await;
    assert_eq!(c.removes_payu().await.0, StatusCode::NO_CONTENT);

    let mut c = setup_shop(db.clone(), "later", "acct_later").await;
    c.has_payu(&["czk"]).await;
    c.offers("payu", true).await;
    let (id, ..) = c.waiting_refund().await;
    let long_ago = "UPDATE refunds SET created_at = now() - interval '14 days 1 minute'
                    WHERE order_id = $1";
    c.sql(long_ago, id).await;
    assert_eq!(c.removes_payu().await.0, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn old_payments_are_refunded_while_no_new_one_can_start(db: PgPool) {
    let mut c = PAYU.shop(&db, "payu").await;
    let id = c.sell("payu").await;
    let address = c.payu.address.lock().unwrap().clone();
    let off = Payments {
        payu: Some(PayU::new(&address, None).unwrap()),
        ..c.pay.s.checkout.payments.clone()
    };
    c.pay.s.checkout = Arc::new(Settings {
        payments: off,
        packeta: None,
    });
    PAYU.answers_refunds_with(&c, NOTHING);
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    PAYU.answers_refunds_with(&c, DONE);
    c.job(refund).await.unwrap();
    assert_eq!(c.paid_back(id).await, [7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_read_that_the_balance_at_payu_is_too_low(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let id = c.sell("payu").await;
    for (answer, code) in [
        ("NO_BALANCE", "refund_no_balance"),
        ("PAID", "refund_rejected"),
    ] {
        PAYU.answers_refunds_with(&c, answer);
        let (status, body) = c.refund(id, json!({"shipping": true})).await;
        assert_eq!((status, &body["code"]), (CONFLICT, &json!(code)));
    }
    assert_eq!(c.documents(id).await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_waits_for_its_account_to_be_entered_again(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let id = c.sell("payu").await;
    let sold = c.sell("payu").await;
    assert_eq!(c.removes_payu().await.0, StatusCode::NO_CONTENT);
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    let enters = async |settings: Value| {
        let call = Call::put(PAYU_ACCOUNT, json!({ "settings": settings }));
        c.pay.admin(call, &c.pay.owner).await
    };
    let (status, body) = enters(json!(account(&["czk"]))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut other = account(&["czk"]);
    other.insert("czk_pos_id".into(), "9".into());
    let (status, body) = enters(json!(other)).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("payu_open_payments"))
    );
    c.job(refund).await.unwrap();
    c.job(refund).await.unwrap();
    assert_eq!(c.numbers_sent(), [refund]);
    assert_eq!(c.paid_back(id).await, [7_900]);
    assert_eq!(c.return_shipping(sold).await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_read_that_the_balance_is_too_low_for_a_late_payment(db: PgPool) {
    let c = PAYU.shop(&db, "payu").await;
    let placed = c.place("payu").await;
    let attempt = last_attempt(&c.order(placed.id).await);
    c.open_form(&placed, attempt).await;
    c.deadline_passes(placed.id).await;
    let order = c.order(placed.id).await;
    PAYU.says(&c, "", payment(&order), News::Paid).await;
    c.pay.process_events().await;
    let url = format!("/admin/v1/orders/{}/exception/refund", placed.id);
    PAYU.answers_refunds_with(&c, "NO_BALANCE");
    let (status, body) = c.as_owner(&url, json!({})).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("refund_no_balance"))
    );
    assert_eq!(c.refunds(placed.id).await, [(20_800, "failed".into())]);
    PAYU.answers_refunds_with(&c, DONE);
    let (status, body) = c.as_owner(&url, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(placed.id).await, [20_800]);
}
