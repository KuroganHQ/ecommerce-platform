use axum::http::StatusCode;
use commerce::payments::{self, tatrapay::questions};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::gopay_payments::started;
use crate::order_edits::{Ctx, Trouble, last_attempt};
use crate::payment_providers::{ACCEPTED, CONFLICT, DONE, NOTHING, SILENT, StandIn, payment};

const GOPAY: StandIn = StandIn::Gopay;

impl Ctx {
    /// GoPay's message about a payment, and the question it leads to.
    pub(crate) async fn gopay_writes(&self, attempt: &Value) {
        let id = attempt["id"].as_str().unwrap().parse().unwrap();
        let rested = "UPDATE payment_attempts SET asked_at = now() - interval '1 minute'
                      WHERE id = $1";
        self.sql(rested, id).await;
        let to = format!(
            "/webhooks/gopay?id={}",
            attempt["provider_ref"].as_str().unwrap()
        );
        Call::get(&to).send_text(&self.pay.s).await;
        self.bank_is_asked(id).await;
        self.pay.process_events().await;
    }

    pub(crate) async fn last_refund_was_sent(&self, order: Uuid, minutes_ago: i32) {
        let mut tx = self.tx().await;
        let sent = "UPDATE refunds SET sent_at = now() - make_interval(mins => $2)
                    WHERE order_id = $1 AND sent_at IS NOT NULL AND status = 'pending'";
        let sent = sqlx::query(sent).bind(order).bind(minutes_ago);
        sent.execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Orders sold by `sell` are paid without it.
    pub(crate) async fn gopay_has_said_its_last_word(&self) {
        let mut tx = self.tx().await;
        let said = "UPDATE payment_attempts SET final_at = now(), ask_at = NULL
                    WHERE method = 'gopay' AND status = 'succeeded' AND final_at IS NULL";
        sqlx::query(said).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn sold_through_gopay(&self) -> (Uuid, Value, String) {
        let id = self.sell("gopay").await;
        self.gopay_has_said_its_last_word().await;
        let paid = payment(&self.order(id).await).clone();
        let reference = paid["provider_ref"].as_str().unwrap().to_owned();
        (id, paid, reference)
    }

    async fn tries_again(&self, refund: Uuid) -> (StatusCode, Value) {
        let again = format!("/admin/v1/refunds/{refund}/retry");
        self.as_owner(&again, json!({})).await
    }

    fn sent_to_gopay(&self) -> Vec<Value> {
        std::mem::take(&mut *self.gopay.refunds_asked.lock().unwrap())
    }

    async fn will_ask(&self, attempt: Uuid) -> bool {
        let planned = "SELECT ask_at IS NOT NULL FROM payment_attempts WHERE id = $1";
        let planned = sqlx::query_scalar(planned).bind(attempt);
        planned.fetch_one(&mut *self.tx().await).await.unwrap()
    }

    async fn made_at_gopay(&self, order: Uuid) -> Vec<(i64, String)> {
        sqlx::query_as(
            "SELECT amount_minor, status FROM refunds
             WHERE order_id = $1 AND reason = 'made in GoPay' ORDER BY amount_minor",
        )
        .bind(order)
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_without_an_answer_is_looked_up_and_sent_again_after_10_minutes(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, ..) = c.sold_through_gopay().await;
    GOPAY.answers_refunds_with(&c, NOTHING);
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, SILENT);
    assert_eq!(c.sent_to_gopay(), [json!({"amount": 7_900})]);

    GOPAY.answers_refunds_with(&c, DONE);
    for minutes in [0, 9] {
        c.last_refund_was_sent(id, minutes).await;
        let (status, body) = c.tries_again(refund).await;
        assert_eq!(
            (status, &body["code"]),
            (CONFLICT, &json!("refund_sent_just_now")),
            "{minutes}"
        );
    }
    assert!(c.sent_to_gopay().is_empty());
    c.last_refund_was_sent(id, 11).await;
    assert_eq!(c.tries_again(refund).await.0, StatusCode::OK);
    assert_eq!(c.sent_to_gopay().len(), 1);
    assert_eq!(c.paid_back(id).await, [7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_listed_refund_is_ours_also_when_our_clock_is_ahead(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    for (minutes_before, is_ours) in [(0, true), (4, true), (6, false)] {
        let (id, _, reference) = c.sold_through_gopay().await;
        GOPAY.answers_refunds_with(&c, NOTHING);
        let (_, refund) = c.return_shipping(id).await;
        c.sent_to_gopay();
        c.gopay
            .has_refunded(&reference, 7_900, "SUCCESS", minutes_before);
        GOPAY.answers_refunds_with(&c, DONE);
        let (status, body) = c.tries_again(refund).await;
        assert!(c.sent_to_gopay().is_empty(), "{minutes_before}");
        let there = c.made_at_gopay(id).await;
        if is_ours {
            assert_eq!(status, StatusCode::OK, "{minutes_before}: {body}");
            assert_eq!(c.paid_back(id).await, [7_900], "{minutes_before}");
            assert_eq!(there, []);
        } else {
            assert_eq!(status, CONFLICT, "{minutes_before}: {body}");
            assert_eq!(there, [(7_900, "succeeded".into())]);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_parts_of_the_same_amount_take_one_listed_refund_each(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    let (runtime, tenant) = (&c.pay.runtime, c.pay.shop.tenant);
    let cfg = &c.pay.s.checkout.payments;
    GOPAY.answers_refunds_with(&c, NOTHING);
    for _ in 0..2 {
        let sent = payments::refund(runtime, cfg, tenant, attempt, 500, None, "t").await;
        assert!(sent.is_err());
    }
    c.gopay.has_refunded(&reference, 500, "SUCCESS", 0);
    for _ in 0..2 {
        c.gopay_writes(&paid).await;
        let open = (500, "pending".to_owned());
        let done = (500, "succeeded".to_owned());
        assert_eq!(c.refunds(id).await, [done, open], "one is still open");
    }
    c.gopay.has_refunded(&reference, 500, "SUCCESS", 0);
    c.gopay_writes(&paid).await;
    assert_eq!(c.paid_back(id).await, [1_000]);
    assert_eq!(c.made_at_gopay(id).await, []);
}

#[sqlx::test(migrations = "../../migrations")]
async fn trying_a_failed_refund_again_sends_a_new_one(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, reference) = c.sold_through_gopay().await;
    GOPAY.answers_refunds_with(&c, ACCEPTED);
    let (status, refund) = c.return_shipping(id).await;
    assert_eq!(status, StatusCode::CREATED);
    c.gopay.refund_becomes(&reference, "FAILED");
    c.bank_is_asked(last_attempt(&c.order(id).await)).await;
    assert_eq!(c.refund_state(refund).await, "failed");
    c.sent_to_gopay();

    GOPAY.answers_refunds_with(&c, DONE);
    let (status, body) = c.tries_again(refund).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        c.sent_to_gopay().len(),
        1,
        "the failed one is no answer to it"
    );
    c.gopay_writes(&paid).await;
    let ends = [(7_900, "failed".into()), (7_900, "succeeded".into())];
    assert_eq!(c.refunds(id).await, ends);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_card_refund_that_fails_after_days_is_found_without_a_message(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, _, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    GOPAY.answers_refunds_with(&c, ACCEPTED);
    let (_, refund) = c.return_shipping(id).await;
    let gone = Call::delete("/admin/v1/modules/gopay/account");
    let (status, body) = c.pay.admin(gone, &c.pay.owner).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("gopay_open_payments"))
    );
    for days in [0, 3, 7] {
        c.last_refund_was_sent(id, days * 24 * 60).await;
        c.bank_is_asked(attempt).await;
        assert_eq!(c.refund_state(refund).await, "pending");
        assert!(c.will_ask(attempt).await, "day {days}: still asked");
    }
    c.gopay.refund_becomes(&reference, "FAILED");
    c.bank_is_asked(attempt).await;
    assert_eq!(c.refund_state(refund).await, "failed");
    c.bank_is_asked(attempt).await;
    let gone = Call::delete("/admin/v1/modules/gopay/account");
    let (status, body) = c.pay.admin(gone, &c.pay.owner).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_made_at_gopay_is_recorded_once(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, reference) = c.sold_through_gopay().await;
    let total = paid["amount_minor"].as_i64().unwrap();
    let mut expected = Vec::new();
    for (amount, state, shown) in [
        (1_000, "PARTIALLY_REFUNDED", "partially_refunded"),
        (total - 1_000, "REFUNDED", "refunded"),
    ] {
        c.gopay.has_refunded(&reference, amount, "SUCCESS", 0);
        c.gopay.becomes(&reference, state);
        expected.push((amount, "succeeded".to_owned()));
        for _ in 0..2 {
            c.gopay_writes(&paid).await;
            assert_eq!(c.made_at_gopay(id).await, expected);
            assert_eq!(c.payment_status(id).await, shown);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_read_whether_a_part_or_the_whole_was_refused(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, _) = c.sold_through_gopay().await;
    let total = paid["amount_minor"].as_i64().unwrap();
    let attempt = last_attempt(&c.order(id).await);
    let (runtime, tenant) = (&c.pay.runtime, c.pay.shop.tenant);
    let cfg = &c.pay.s.checkout.payments;
    for answer in ["400", "409"] {
        GOPAY.answers_refunds_with(&c, answer);
        for (amount, code) in [(1, "refund_part_too_early"), (total, "refund_not_there")] {
            let no = payments::refund(runtime, cfg, tenant, attempt, amount, None, "t").await;
            assert_eq!(no.unwrap_err().code(), code, "{answer} {amount}");
        }
    }
    let states = c.refunds(id).await;
    assert!(
        states.iter().all(|(_, state)| state == "failed"),
        "{states:?}"
    );
    assert_eq!(c.payment_status(id).await, "paid");
}

#[sqlx::test(migrations = "../../migrations")]
async fn refunds_made_before_we_heard_of_the_payment_are_recorded(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    for staff_cancel in [false, true] {
        let (placed, attempt, reference) = started(&c).await;
        c.gopay.has_refunded(&reference, 1_000, "SUCCESS", 0);
        c.gopay.becomes(&reference, "PARTIALLY_REFUNDED");
        if staff_cancel {
            assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
        }
        for _ in 0..2 {
            c.bank_is_asked(attempt).await;
            c.pay.process_events().await;
        }
        let there = c.made_at_gopay(placed.id).await;
        assert_eq!(there, [(1_000, "succeeded".into())], "{staff_cancel}");
        c.bank_is_asked(attempt).await;
        assert!(!c.will_ask(attempt).await, "{staff_cancel}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_open_at_gopay_is_followed_when_ours_beside_it_is_refused(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, _, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    c.gopay.has_refunded(&reference, 1_000, "REQUESTED", 0);
    GOPAY.answers_refunds_with(&c, "409");
    let (status, ours) = c.return_shipping(id).await;
    assert_eq!(status, CONFLICT);
    assert_eq!(c.refund_state(ours).await, "failed");
    assert_eq!(c.made_at_gopay(id).await, [(1_000, "pending".into())]);
    c.gopay.refund_becomes(&reference, "FAILED");
    c.bank_is_asked(attempt).await;
    assert_eq!(c.made_at_gopay(id).await, [(1_000, "failed".into())]);
    assert!(!c.will_ask(attempt).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_is_followed_when_we_stop_while_sending_it(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, _, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    GOPAY.answers_refunds_with(&c, ACCEPTED);
    let no_answer = c.gopay.held.write().await;
    let sent = async {
        while c.gopay.refunds.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        _ = c.return_shipping(id) => panic!("GoPay has not answered"),
        () = sent => {}
    }
    drop(no_answer);
    c.bank_is_asked(attempt).await;
    assert_eq!(c.refunds(id).await, [(7_900, "pending".into())]);
    c.gopay.refund_becomes(&reference, "FAILED");
    c.bank_is_asked(attempt).await;
    assert_eq!(c.refunds(id).await, [(7_900, "failed".into())]);
    assert!(!c.will_ask(attempt).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn reading_an_open_refund_again_does_not_lengthen_its_8_days(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    c.gopay.has_refunded(&reference, 1_000, "REQUESTED", 0);
    c.gopay_writes(&paid).await;
    assert!(c.will_ask(attempt).await, "first seen now");
    c.last_refund_was_sent(id, 8 * 24 * 60 + 1).await;
    for _ in 0..2 {
        c.gopay_writes(&paid).await;
        assert_eq!(c.made_at_gopay(id).await, [(1_000, "pending".into())]);
        assert!(!c.will_ask(attempt).await);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_an_old_payment_is_not_lost_while_gopay_is_down(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, _, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    let long_ago = "UPDATE payment_attempts SET asked_at = now() - interval '30 days',
                    asked_since = now() - interval '30 days' WHERE id = $1";
    c.sql(long_ago, attempt).await;
    c.gopay.has_refunded(&reference, 1_000, "SUCCESS", 0);
    c.gopay.becomes(&reference, "PARTIALLY_REFUNDED");
    *c.gopay.trouble.lock().unwrap() = Some(Trouble::Down);
    let message = format!("/webhooks/gopay?id={reference}");
    Call::get(&message).send_text(&c.pay.s).await;
    let (db, cfg) = (&c.pay.runtime, &c.pay.s.checkout.payments);
    let asked = questions::ask_now(db, cfg, c.pay.shop.tenant, attempt).await;
    assert!(asked.is_err());
    *c.gopay.trouble.lock().unwrap() = None;
    c.bank_is_asked(attempt).await;
    assert_eq!(c.made_at_gopay(id).await, [(1_000, "succeeded".into())]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_gopay_lists_later_than_it_says_so_is_waited_for(db: PgPool) {
    let c = GOPAY.shop(&db, "gopay").await;
    let (id, paid, reference) = c.sold_through_gopay().await;
    let attempt = last_attempt(&c.order(id).await);
    c.gopay.becomes(&reference, "PARTIALLY_REFUNDED");
    for _ in 0..2 {
        c.gopay_writes(&paid).await;
        assert!(c.will_ask(attempt).await);
    }
    GOPAY.answers_refunds_with(&c, "409");
    assert_eq!(c.return_shipping(id).await.0, CONFLICT);
    assert!(c.will_ask(attempt).await, "staff look in between");
    c.gopay.has_refunded(&reference, 1_000, "SUCCESS", 0);
    c.bank_is_asked(attempt).await;
    assert_eq!(c.made_at_gopay(id).await, [(1_000, "succeeded".into())]);
    assert!(!c.will_ask(attempt).await);
}
