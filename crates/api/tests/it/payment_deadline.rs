use axum::http::StatusCode;
use commerce::payments;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Placed, SLOW, last_attempt, setup_shop, waiting};
use crate::payment_providers::{Cancelling, News, StandIn, payment};
use crate::waiting_order_edits::change_of;

const OVERDUE: &str =
    "UPDATE orders SET payment_expires_at = now() - interval '1 minute' WHERE id = $1";
const A_DAY_OVER: &str =
    "UPDATE orders SET payment_expires_at = now() - interval '24 hours 1 minute' WHERE id = $1";
const ASKED_JUST_NOW: &str =
    "UPDATE orders SET expiry_next_at = now() + interval '5 minutes' WHERE id = $1";
const TIME_TO_ASK: &str =
    "UPDATE orders SET expiry_next_at = now() - interval '1 second' WHERE id = $1";

impl Ctx {
    async fn expire_up_to(&self, max: i32) -> usize {
        let (db, s) = (&self.pay.runtime, &self.pay.s);
        payments::expire_due(db, &s.checkout.payments, &s.public_urls, max)
            .await
            .unwrap()
    }

    async fn expire(&self) -> usize {
        self.expire_up_to(100).await
    }

    async fn order_with_open_form(&self, method: &str) -> (Placed, String) {
        let placed = self.place(method).await;
        let order = self.order(placed.id).await;
        self.tatra
            .expects_the_question_of_an_opened_link(payment(&order));
        if method == "paypal" {
            let id = payment(&order)["provider_ref"].as_str().unwrap();
            self.paypal.expects_a_question(id);
        }
        self.besteron
            .expects_the_question_of_an_opened_link(payment(&order));
        self.gopay
            .expects_the_question_of_an_opened_link(payment(&order));
        let (status, body) = self.open_form(&placed, last_attempt(&order)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let order = self.order(placed.id).await;
        let reference = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
        (placed, reference)
    }

    async fn overdue(&self, method: &str) -> (Placed, String) {
        let started = self.order_with_open_form(method).await;
        self.sql(OVERDUE, started.0.id).await;
        started
    }

    async fn order_payment_exception(&self, id: Uuid) -> [String; 3] {
        let order = self.order(id).await["order"].clone();
        let word = |v: &Value| v.as_str().unwrap_or("-").to_owned();
        [
            word(&order["status"]),
            word(&order["payment"]["status"]),
            word(&order["exception"]),
        ]
    }

    async fn says(&self, provider: StandIn, id: Uuid, news: News) {
        let order = self.order(id).await;
        let message = Uuid::now_v7().to_string();
        provider.says(self, &message, payment(&order), news).await;
        self.pay.process_events().await;
    }

    async fn mails(&self, template: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM email_messages WHERE template = $1")
            .bind(template)
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn page(&self, placed: &Placed) -> Value {
        let call = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = self.pay.sf(call).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["payment"].clone()
    }
}

const PAID: [&str; 3] = ["confirmed", "paid", "-"];
const LATE: [&str; 3] = ["cancelled", "paid", "late_payment"];
const WAITS: [&str; 3] = ["pending", "unpaid", "-"];
const EXPIRED: [&str; 3] = ["cancelled", "expired", "-"];

#[sqlx::test(migrations = "../../migrations")]
async fn a_success_while_the_order_waits_pays_it_without_an_exception(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let (placed, _) = c.overdue(method).await;
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, PAID);
        assert_eq!(c.expire().await, 0);
        assert_eq!(c.order_payment_exception(placed.id).await, PAID);
        assert_eq!(c.mails("order_cancelled").await, 0);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_success_after_the_24_hours_is_a_late_payment(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let (placed, _) = c.order_with_open_form(method).await;
        c.sql(A_DAY_OVER, placed.id).await;
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, LATE);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn nobody_is_asked_to_pay_between_the_24_hours_and_the_next_run(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let changed = c.sell(method).await;
        let asked = c.ask_for_more(changed, &c.one_more()).await;
        c.open_from_email(last_attempt(&asked)).await;
        c.time_runs_out(&db, changed).await;
        let over = "UPDATE order_edits SET expires_at = expires_at - interval '24 hours'
             WHERE order_id = $1 AND status = 'waiting'";
        c.sql(over, changed).await;
        let (placed, _) = c.order_with_open_form(method).await;
        c.sql(A_DAY_OVER, placed.id).await;
        for id in [changed, placed.id] {
            let payment = c.order(id).await["order"]["payment"].clone();
            assert!(payment["checking_until"].is_string(), "{payment}");
        }
        assert_eq!(c.expire().await, 2);
        for id in [changed, placed.id] {
            let payment = c.order(id).await["order"]["payment"].clone();
            assert_eq!(payment["checking_until"], Value::Null);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failure_while_the_order_waits_does_not_expire_it_yet(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let (placed, _) = c.overdue(method).await;
        c.says(provider, placed.id, News::Declined).await;
        assert_eq!(
            c.order_payment_exception(placed.id).await,
            ["pending", "failed", "-"]
        );
        assert_eq!(c.page(&placed).await["can_retry"], false);
        assert_eq!(c.expire().await, 1);
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
        let may_still_be_paid = matches!(provider, StandIn::Stripe);
        let asked = provider.times_asked_to_cancel(&c);
        assert_eq!(asked, usize::from(may_still_be_paid));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn paid_at_the_provider_when_we_ask_pays_the_order_once(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        provider.customer_has_paid(&c, &reference);
        assert_eq!(c.expire().await, 0);
        assert_eq!(c.order_payment_exception(placed.id).await, PAID);
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, PAID);
        assert_eq!(
            c.order(placed.id).await["attempts"][0]["status"],
            "succeeded"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_success_between_the_answer_and_the_second_lock_wins(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        let paid = Box::pin(c.says(provider, placed.id, News::Paid));
        let expired = provider
            .after_cancel_before_answer(&c, &reference, Box::pin(c.expire()), paid)
            .await;
        assert_eq!(expired, 0);
        assert_eq!(c.order_payment_exception(placed.id).await, PAID);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_workers_ask_once_and_expire_once(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let (placed, _) = c.overdue(method).await;
        let mut busy = c.tx().await;
        sqlx::query("SELECT FROM orders WHERE id = $1 FOR UPDATE")
            .bind(placed.id)
            .execute(&mut *busy)
            .await
            .unwrap();
        let both_know_the_order = async {
            waiting(&db, 2).await;
            busy.rollback().await.unwrap();
        };
        let (one, two, ()) = tokio::join!(c.expire(), c.expire(), both_know_the_order);
        assert_eq!(one + two, 1);
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
        assert_eq!(provider.times_asked_to_cancel(&c), 1);
        assert_eq!(c.mails("order_cancelled").await, 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_cancel_while_the_provider_is_asked(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        let staff = async {
            let (status, body) = c.cancel(placed.id).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        };
        let expired = provider
            .after_cancel_before_answer(&c, &reference, c.expire(), staff)
            .await;
        assert_eq!(expired, 0);
        assert_eq!(c.order_payment_exception(placed.id).await[0], "cancelled");
        assert_eq!(c.mails("order_cancelled").await, 1);
        assert_eq!(c.reserved().await, [0, 0]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_crash_after_cancelled_is_repeated_and_ends_the_same(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        let never = std::future::pending::<()>();
        let crash = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            provider.after_cancel_before_answer(&c, &reference, c.expire(), never),
        );
        assert!(crash.await.is_err());
        assert_eq!(c.order_payment_exception(placed.id).await, WAITS);
        assert_eq!(c.expire().await, 0, "not asked again at once");
        c.sql(TIME_TO_ASK, placed.id).await;
        assert_eq!(c.expire().await, 1);
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_start_that_was_on_its_way_at_the_deadline_gives_no_payable_order(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        provider.refuses_to_start(&c, true);
        let placed = c.place(method).await;
        provider.refuses_to_start(&c, false);
        let attempt = last_attempt(&c.order(placed.id).await);
        let before = provider.starts(&c);
        let start = async {
            let deadline = async {
                for _ in 0..500 {
                    if provider.starts(&c) > before {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                c.sql(OVERDUE, placed.id).await;
                assert_eq!(c.expire().await, 1);
            };
            tokio::join!(c.open_form(&placed, attempt), deadline).0
        };
        let release = async {
            for _ in 0..250 {
                if c.order_payment_exception(placed.id).await == EXPIRED {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        let (status, body) = provider.hold_answers_until(&c, release, start).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "attempt_not_pending");
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_waits_while_the_customer_pays_or_the_provider_is_silent(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        let reserved = c.reserved().await;
        assert_ne!(reserved, [0, 0]);
        provider.customer_is_paying(&c, &reference, true);
        assert_eq!(c.expire().await, 0);
        assert_eq!(c.expire().await, 0);
        assert_eq!(provider.times_asked_to_cancel(&c), 1);
        for shown in [
            c.page(&placed).await,
            c.order(placed.id).await["order"]["payment"].clone(),
        ] {
            let time = |key: &str| {
                shown[key]
                    .as_str()
                    .unwrap()
                    .parse::<chrono::DateTime<chrono::Utc>>()
            };
            let (until, deadline) = (time("checking_until").unwrap(), time("expires_at").unwrap());
            assert_eq!(until - deadline, chrono::Duration::hours(24));
            assert_eq!(shown["can_retry"], false);
        }

        provider.has_trouble(&c, Some(Cancelling::Down));
        c.sql(TIME_TO_ASK, placed.id).await;
        assert_eq!(c.expire().await, 0);
        assert_eq!(c.order_payment_exception(placed.id).await, WAITS);
        assert_eq!(c.reserved().await, reserved);
        assert_eq!(c.mails("order_cancelled").await, 0);

        c.sql(A_DAY_OVER, placed.id).await;
        c.sql(TIME_TO_ASK, placed.id).await;
        assert_eq!(c.expire().await, 1, "24 hours without a clear answer");
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
        assert_eq!(c.reserved().await, [0, 0]);
        assert_eq!(c.page(&placed).await["checking_until"], Value::Null);
        provider.has_trouble(&c, None);
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, LATE);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_a_started_payment_it_expires_at_the_deadline(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        provider.refuses_to_start(&c, true);
        for method in [method, "bank_transfer"] {
            let placed = c.place(method).await;
            c.sql(OVERDUE, placed.id).await;
            assert_eq!(c.page(&placed).await["checking_until"], Value::Null);
            assert_eq!(c.expire().await, 1, "{method}");
            assert_eq!(
                c.order_payment_exception(placed.id).await,
                EXPIRED,
                "{method}"
            );
        }
        assert_eq!(provider.times_asked_to_cancel(&c), 0);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_silent_provider_does_not_hold_up_other_orders(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        provider.has_trouble(&c, Some(Cancelling::Down));
        for _ in 0..2 {
            let (waiting, _) = c.order_with_open_form(method).await;
            let longer = "UPDATE orders SET payment_expires_at = now() - interval '1 hour'
                 WHERE id = $1";
            c.sql(longer, waiting.id).await;
        }
        let other = c.place("bank_transfer").await;
        c.sql(OVERDUE, other.id).await;
        assert_eq!(c.expire_up_to(2).await, 0, "both places are taken once");
        assert_eq!(c.expire_up_to(2).await, 1);
        assert_eq!(c.order_payment_exception(other.id).await, EXPIRED);

        for method in [method, "bank_transfer"] {
            provider.has_trouble(&c, None);
            let id = c.sell(method).await;
            let asked = c.ask_for_more(id, &c.one_more()).await;
            c.open_from_email(last_attempt(&asked)).await;
            c.time_runs_out(&db, id).await;
        }
        provider.has_trouble(&c, Some(Cancelling::Down));
        assert_eq!(c.expire_up_to(1).await, 0);
        assert_eq!(c.expire_up_to(1).await, 1);
    }
}

const SLOW_RUNS: usize = 6;

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_first_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 0).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_second_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 1).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_third_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 2).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_fourth_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 3).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_fifth_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 4).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_beside_the_sixth_slow_provider_ends_in_time_and_the_next_one_goes_on(db: PgPool) {
    a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(db, 5).await;
}

async fn a_run_beside_a_slow_provider_ends_in_time_and_the_next_one_goes_on(
    db: PgPool,
    share: usize,
) {
    let other_shop = setup_shop(db.clone(), "other", "acct_2").await;
    for (method, provider) in StandIn::all().skip(share).step_by(SLOW_RUNS) {
        let c = provider.shop(&db, method).await;
        let change = other_shop.sell("bank_transfer").await;
        other_shop
            .ask_for_more(change, &other_shop.one_more())
            .await;
        other_shop.time_runs_out(&db, change).await;
        let stock = "UPDATE inventory_levels SET on_hand = 1000 WHERE $1 IS NOT NULL";
        c.sql(stock, change).await;
        let mut orders = Vec::new();
        for _ in 0..18 {
            orders.push(c.overdue(method).await.0.id);
        }

        provider.has_trouble(&c, Some(Cancelling::Slow));
        let started = std::time::Instant::now();
        assert_eq!(c.expire().await, 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(20) + SLOW);
        assert_eq!(change_of(&other_shop.order(change).await), &Value::Null);
        assert_eq!(provider.times_asked_to_cancel(&c), 16);

        provider.has_trouble(&c, None);
        assert_eq!(c.expire().await, 2, "what was not asked is still due");
        let mut waiting = 0;
        for id in orders {
            waiting += usize::from(c.order_payment_exception(id).await == WAITS);
        }
        assert_eq!(waiting, 16);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_last_question_does_not_reach_past_the_24_hours(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        c.open_from_email(last_attempt(&asked)).await;
        c.time_runs_out(&db, id).await;
        let change = payment(&c.order(id).await)["provider_ref"].clone();
        let (placed, order) = c.order_with_open_form(method).await;
        for reference in [change.as_str().unwrap(), &order] {
            provider.customer_is_paying(&c, reference, true);
        }
        let soon = "now() - interval '24 hours' + interval '4 seconds'";
        for sql in [
            format!("UPDATE orders SET payment_expires_at = {soon} WHERE id = $1"),
            format!("UPDATE order_edits SET expires_at = {soon} WHERE order_id = $1"),
        ] {
            let mut tx = c.tx().await;
            let id = if sql.contains("order_edits") {
                id
            } else {
                placed.id
            };
            let sql = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id);
            sql.execute(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
        }
        let before = provider.times_asked_to_cancel(&c);
        assert_eq!(c.expire().await, 0);
        assert_eq!(provider.times_asked_to_cancel(&c), before + 2);
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        assert_eq!(c.expire().await, 2);
        assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
        assert_eq!(change_of(&c.order(id).await), &Value::Null);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_nobody_has_to_ask_about_expires_while_a_provider_is_slow(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let id = c.sell("bank_transfer").await;
        c.ask_for_more(id, &c.one_more()).await;
        c.time_runs_out(&db, id).await;
        let (slow, reference) = c.overdue(method).await;
        let (runtime, s) = (&c.pay.runtime, &c.pay.s);
        let run = payments::expire_due(runtime, &s.checkout.payments, &s.public_urls, 100);
        let meanwhile = async {
            for _ in 0..250 {
                if change_of(&c.order(id).await).is_null() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert_eq!(change_of(&c.order(id).await), &Value::Null);
            assert_eq!(c.order_payment_exception(slow.id).await, WAITS);
        };
        let expired = provider
            .after_cancel_before_answer(&c, &reference, run, meanwhile)
            .await;
        assert_eq!(expired.unwrap(), 2);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_answer_for_another_amount_changes_nothing(db: PgPool) {
    for (method, provider) in StandIn::that_name_the_amount() {
        let c = provider.shop(&db, method).await;
        let (placed, reference) = c.overdue(method).await;
        let other =
            "UPDATE payment_attempts SET amount_minor = amount_minor + 1 WHERE order_id = $1";
        c.sql(other, placed.id).await;
        provider.customer_has_paid(&c, &reference);
        assert_eq!(c.expire().await, 0);
        assert_eq!(c.order_payment_exception(placed.id).await, WAITS);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_waits_and_expires_like_an_order(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        for paid in [false, true] {
            let id = c.sell(method).await;
            let asked = c.ask_for_more(id, &c.one_more()).await;
            let (status, body) = c.open_from_email(last_attempt(&asked)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let order = c.order(id).await;
            let reference = payment(&order)["provider_ref"].as_str().unwrap();
            let edit = change_of(&order)["id"].clone();
            c.time_runs_out(&db, id).await;
            provider.customer_is_paying(&c, reference, true);
            let asked = provider.times_asked_to_cancel(&c);
            assert_eq!(c.expire().await, 0);
            assert_eq!(c.expire().await, 0);
            assert_eq!(provider.times_asked_to_cancel(&c), asked + 1);
            let waits = c.order(id).await;
            assert_eq!(change_of(&waits)["id"], edit);
            assert!(waits["order"]["payment"]["checking_until"].is_string());

            if paid {
                provider.customer_has_paid(&c, reference);
            } else {
                provider.customer_is_paying(&c, reference, false);
            }
            c.sql(TIME_TO_ASK, id).await;
            assert_eq!(c.expire().await, usize::from(!paid));
            let after = c.order(id).await;
            assert_eq!(change_of(&after), &Value::Null);
            assert_eq!(after["order"]["exception"], Value::Null);
            let grown = after["order"]["total"] != order["order"]["total"];
            assert_eq!(grown, paid);
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_owner_of_the_due_functions_sees_no_paid_order_but_one_that_waits(db: PgPool) {
    let visible = async || -> Vec<Uuid> {
        let orders = sqlx::query_scalar("SELECT id FROM orders WHERE status <> 'pending'");
        orders.fetch_all(&db).await.unwrap()
    };
    let owner: String = sqlx::query_scalar("SELECT current_user")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(owner, "app_owner");
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let was_asked = c.sell(method).await;
        c.sql(ASKED_JUST_NOW, was_asked).await;
        let id = c.sell(method).await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        c.open_from_email(last_attempt(&asked)).await;
        c.time_runs_out(&db, id).await;
        assert!(visible().await.is_empty());

        provider.has_trouble(&c, Some(Cancelling::Down));
        assert_eq!(c.expire().await, 0);
        assert_eq!(visible().await, [id]);
        let written = sqlx::query("UPDATE orders SET notes = 'x'").execute(&db);
        assert_eq!(written.await.unwrap().rows_affected(), 0);
        c.sql(TIME_TO_ASK, id).await;
        assert!(visible().await.is_empty());
        provider.has_trouble(&c, None);
        let edit = change_of(&asked)["id"].clone();
        assert_eq!(c.drop_change(id, &edit).await.0, StatusCode::NO_CONTENT);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_cancel_asks_once_and_cancels_in_any_case(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let mut asked = 0;
        for (trouble, paid) in [(None, false), (Some(Cancelling::Down), false), (None, true)] {
            let (placed, reference) = c.order_with_open_form(method).await;
            if paid {
                provider.customer_has_paid(&c, &reference);
            }
            provider.has_trouble(&c, trouble);
            let (status, body) = c.cancel(placed.id).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            asked += 1;
            assert_eq!(provider.times_asked_to_cancel(&c), asked);
            let [status, _, exception] = c.order_payment_exception(placed.id).await;
            assert_eq!(status, "cancelled");
            assert_eq!(exception, if paid { "late_payment" } else { "-" });
        }
        provider.has_trouble(&c, None);
        let (placed, reference) = c.order_with_open_form(method).await;
        provider.customer_is_paying(&c, &reference, true);
        let (status, body) = c.cancel(placed.id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, LATE);
        assert_eq!(c.reserved().await, [0, 0]);
    }
}

pub(crate) const PAYU_ACCOUNT: &str = "/admin/v1/modules/payu/account";

impl Ctx {
    pub(crate) async fn removes_payu(&self) -> (StatusCode, Value) {
        self.pay
            .admin(Call::delete(PAYU_ACCOUNT), &self.pay.owner)
            .await
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_payu_account_stays_until_payu_has_said_its_last_word(db: PgPool) {
    let provider = StandIn::Payu;
    let c = provider.shop(&db, "payu").await;
    for closed_by_staff in [true, false] {
        let (placed, reference) = c.order_with_open_form("payu").await;
        provider.customer_is_paying(&c, &reference, true);
        if closed_by_staff {
            assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
        } else {
            c.sql(A_DAY_OVER, placed.id).await;
            assert_eq!(c.expire().await, 1);
        }
        let key = "0".repeat(32);
        let other = json!({"czk_pos_id": "9", "czk_client_secret": key, "czk_second_key": key});
        let change = Call::put(PAYU_ACCOUNT, json!({"settings": other}));
        for (status, body) in [
            c.removes_payu().await,
            c.pay.admin(change, &c.pay.owner).await,
        ] {
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(body["code"], "payu_open_payments");
            let until: chrono::DateTime<chrono::Utc> =
                body["field"].as_str().unwrap().parse().unwrap();
            let days = (until - chrono::Utc::now()).num_days();
            assert!((13..=14).contains(&days), "{until}");
        }
        c.says(provider, placed.id, News::Paid).await;
        assert_eq!(c.order_payment_exception(placed.id).await, LATE);
    }
    let (placed, reference) = c.order_with_open_form("payu").await;
    provider.customer_is_paying(&c, &reference, true);
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    let unheard_of = "UPDATE payment_attempts SET expires_at = now() - interval '14 days 1 minute'
                      WHERE order_id = $1";
    c.sql(unheard_of, placed.id).await;
    assert_eq!(c.removes_payu().await.0, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_payu_has_cancelled_blocks_neither_its_account_nor_the_deadline(db: PgPool) {
    let provider = StandIn::Payu;
    for (how, shop) in ["staff", "deadline", "declined"].into_iter().zip(1..) {
        let mut c = setup_shop(db.clone(), &format!("payu{shop}"), &format!("acct_{shop}")).await;
        c.has_payu(&["czk"]).await;
        c.offers("payu", true).await;
        let (placed, reference) = c.order_with_open_form("payu").await;
        match how {
            "staff" => assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK),
            "deadline" => {
                c.sql(OVERDUE, placed.id).await;
                assert_eq!(c.expire().await, 1);
            }
            _ => c.says(provider, placed.id, News::Declined).await,
        }
        assert_eq!(c.payu.status(&reference), "CANCELED");
        let (status, body) = c.removes_payu().await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{how}: {body}");
        if how == "declined" {
            c.sql(OVERDUE, placed.id).await;
            assert_eq!(c.expire().await, 1, "nothing is left to ask PayU");
            assert_eq!(c.order_payment_exception(placed.id).await, EXPIRED);
            assert_eq!(c.reserved().await, [0, 0]);
        }
    }
}
