use std::collections::HashMap;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::fulfillment::{self, LabelInput};
use commerce::invoicing::{Issued, prague};
use commerce::payments::bank;
use commerce::payments::statements::{Statement, StatementLine};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt, line_id, lines, setup, waiting};
use crate::paid_order_edits::{shown_documents, without};
use crate::payments::signed;

const CONFLICT: StatusCode = StatusCode::CONFLICT;

impl Ctx {
    pub(crate) async fn ask_for_more(&self, id: Uuid, changes: &Value) -> Value {
        let (status, shown) = self.preview(id, changes).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let key = Uuid::now_v7().to_string();
        let (status, body) = self.confirm(id, changes, &shown, &key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, shown);
        self.order(id).await
    }

    async fn asked(&self) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT subject, body_text FROM email_messages WHERE template = 'order_change_due'
             ORDER BY created_at, id",
        )
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }

    async fn emailed_page(&self) -> String {
        let (_, text) = self.asked().await.pop().unwrap();
        let token = &text.split("/o/").nth(1).unwrap()[..64];
        format!("/storefront/v1/orders/{token}")
    }

    pub(crate) async fn open_from_email(&self, attempt: Uuid) -> (StatusCode, Value) {
        let init = format!(
            "{}/payment-attempts/{attempt}/init",
            self.emailed_page().await
        );
        let (status, body, _) = self.pay.sf(Call::post(&init, json!({}))).await;
        (status, body)
    }

    pub(crate) async fn pay_difference(&self, id: Uuid) -> Value {
        let attempt = last_attempt(&self.order(id).await);
        let (status, body) = self.open_from_email(attempt).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.stripe_reports_success(attempt).await;
        self.order(id).await
    }

    async fn transfer(&self, id: Uuid, bank_tx_id: &str, amount_minor: i64) -> String {
        let number = self.order(id).await["order"]["number"].clone();
        let line = StatementLine {
            bank_tx_id: bank_tx_id.into(),
            booked_on: chrono::Utc::now().date_naive(),
            amount_minor,
            currency: "CZK".into(),
            variable_symbol: number.as_str().map(str::to_owned),
            counterparty: None,
            counterparty_name: None,
            message: None,
            raw: json!({}),
        };
        let mut tx = self.tx().await;
        let account = bank::account(&mut tx, self.pay.shop.cz).await.unwrap();
        let statement = Statement {
            lines: vec![line],
            ..Statement::default()
        };
        let account = account.unwrap().id;
        bank::import(&mut tx, "t", account, "camt053", &statement)
            .await
            .unwrap();
        let status = sqlx::query_scalar(
            "SELECT status || coalesce(' ' || reason, '') FROM bank_transactions
             WHERE bank_tx_id = $1",
        )
        .bind(bank_tx_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        status
    }

    pub(crate) async fn time_runs_out(&self, db: &PgPool, id: Uuid) {
        sqlx::raw_sql("GRANT UPDATE ON order_edits TO app_runtime")
            .execute(db)
            .await
            .unwrap();
        let past = "UPDATE order_edits SET expires_at = now() - interval '1 minute'
             WHERE order_id = $1 AND status = 'waiting'";
        self.sql(past, id).await;
    }

    async fn lapse(&self) -> Result<usize, platform::Error> {
        let s = &self.pay.s;
        commerce::payments::expire_due(&self.pay.runtime, &s.checkout.payments, &s.public_urls, 100)
            .await
    }

    pub(crate) async fn drop_change(&self, id: Uuid, edit: &Value) -> (StatusCode, Value) {
        let url = format!("/admin/v1/orders/{id}/edits/{}", edit.as_str().unwrap());
        let call = Call::delete(&url);
        self.pay.admin(call, &self.pay.employee).await
    }

    pub(crate) async fn job(&self, refund: Uuid) -> Result<(), platform::Error> {
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        let (payments, urls) = (&self.pay.s.checkout.payments, &self.pay.s.public_urls);
        commerce::refunds::resume(db, payments, urls, tenant, refund).await
    }

    pub(crate) async fn stripe_says(&self, kind: &str, object: Value) {
        let event = json!({"id": format!("evt_{}", Uuid::now_v7().simple()), "type": kind, "livemode": false,
                           "account": "acct_1", "data": {"object": object}})
        .to_string();
        let signature = signed(&self.pay, &event);
        let (status, body, _) = Call::post_raw("/webhooks/stripe", event, "application/json")
            .header("stripe-signature", signature)
            .send(&self.pay.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.pay.process_events().await;
    }

    pub(crate) async fn told_about_refunds(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT body_text FROM email_messages WHERE template = 'order_refunded'")
            .fetch_all(&mut *self.tx().await)
            .await
            .unwrap()
    }

    pub(crate) async fn paid_back(&self, id: Uuid) -> Vec<i64> {
        sqlx::query_scalar(
            "SELECT coalesce((SELECT sum(r.amount_minor) FROM refunds r
                 WHERE r.attempt_id = a.id AND r.status = 'succeeded'), 0)::bigint
             FROM payment_attempts a WHERE a.order_id = $1 AND a.status = 'succeeded'
             ORDER BY a.created_at, a.id",
        )
        .bind(id)
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }

    pub(crate) async fn refund(&self, id: Uuid, body: Value) -> (StatusCode, Value) {
        self.as_owner(&format!("/admin/v1/orders/{id}/refunds"), body)
            .await
    }

    pub(crate) async fn cancel(&self, id: Uuid) -> (StatusCode, Value) {
        self.as_owner(&format!("/admin/v1/orders/{id}/cancel"), json!({}))
            .await
    }

    async fn label(&self, id: Uuid) -> Result<(), platform::Error> {
        let nowhere = || "http://127.0.0.1:1/x".to_owned();
        let carriers = Carriers::new(
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            None,
        )
        .unwrap();
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        let storage = testkit::memory_storage();
        fulfillment::create_label(
            db,
            &carriers,
            &storage,
            tenant,
            "t",
            id,
            &LabelInput::default(),
        )
        .await
        .map(|_| ())
    }

    async fn activity_after_sale(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE action LIKE 'order.change%'
                 OR action = 'order.items_changed' ORDER BY id OFFSET 1",
        )
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
    }
}

pub(crate) fn change_of(order: &Value) -> &Value {
    &order["order"]["payment"]["change"]
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_added_item_of_a_paid_card_order_waits_until_the_customer_pays_from_the_email(
    db: PgPool,
) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let before = c.order(id).await;
    let invoice = c.documents(id).await;
    let (status, shown) = c.preview(id, &c.one_more()).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["due"]["amount_minor"], 14_900);
    assert_eq!(shown["days_to_pay"], 7);

    let asked = c.ask_for_more(id, &c.one_more()).await;
    assert_eq!(asked["order"]["lines"], before["order"]["lines"]);
    assert_eq!(asked["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(asked["order"]["payment"]["status"], "paid");
    let change = change_of(&asked);
    assert_eq!(change["difference"]["amount_minor"], 14_900);
    assert_eq!(change["new_total"]["amount_minor"], 50_600);
    assert_eq!(change["added"][0]["quantity"], 1);
    assert_eq!(c.reserved().await, [1, 2]);
    assert_eq!(c.documents(id).await, invoice);

    let (_, view, _) = c.pay.sf(Call::get(&c.emailed_page().await)).await;
    assert_eq!(view["payment"]["can_pay"], true, "{view}");
    let attempt = last_attempt(&asked);
    c.pay_difference(id).await;
    c.stripe_reports_success(attempt).await;

    let after = c.order(id).await;
    assert_eq!(after["order"]["payment"]["change"], Value::Null);
    assert_eq!(after["order"]["exception"], Value::Null);
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(lines(&after).len(), 3);
    assert_eq!(c.reserved().await, [1, 2]);
    assert!(matches!(c.issue(id).await, Issued::New(_)));
    assert!(matches!(c.issue(id).await, Issued::Existing(_)));
    let documents = c.documents(id).await;
    assert_eq!(documents[0], invoice[0]);
    assert_eq!(documents[1].totals.gross_minor, 14_900);
    c.documents_add_up(id).await;
    let events = after["events"].as_array().unwrap();
    let changed = events
        .iter()
        .rfind(|e| e["kind"] == "items_changed")
        .unwrap();
    let skus = |version: &str| {
        let items = changed["data"][version].as_array().unwrap().iter();
        items
            .map(|i| (i["quantity"].clone(), i["total"]["amount_minor"].clone()))
            .collect::<Vec<_>>()
    };
    let (one, two) = ((json!(1), json!(12_900)), (json!(1), json!(14_900)));
    assert_eq!(skus("before"), [one.clone(), two.clone()]);
    assert_eq!(skus("after"), [one, two.clone(), two]);
    let activity = ["order.change_waiting", "order.items_changed"];
    assert_eq!(c.activity_after_sale().await, activity);
    assert_eq!(c.asked().await.len(), 1);
    assert_eq!(c.emails().await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_dearer_swap_of_a_paid_transfer_is_paid_with_the_order_number(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("bank_transfer").await;
    c.price(0, 40_000).await;
    c.sql(
        "INSERT INTO product_tax_categories (tenant_id, product_id, country, code)
         SELECT DISTINCT tenant_id, product_id, 'CZ', 'reduced' FROM order_lines WHERE order_id = $1
         ON CONFLICT (tenant_id, product_id, country) DO UPDATE SET code = 'reduced'",
        id,
    )
    .await;
    let before = c.order(id).await;
    let swap = c.swap(&before, 1, 0);
    let (_, shown) = c.preview(id, &swap).await;
    assert_eq!(shown["due"]["amount_minor"], 25_100);
    let documents = [("credit_note", -14_900), ("invoice", 40_000)];
    assert_eq!(shown_documents(&shown), documents);
    let asked = c.ask_for_more(id, &swap).await;
    assert_eq!(
        change_of(&asked)["removed"][0]["total"]["amount_minor"],
        14_900
    );
    assert_eq!(c.reserved().await, [2, 1]);
    let (_, text) = c.asked().await.pop().unwrap();
    let number = asked["order"]["number"].as_str().unwrap();
    for part in ["251,00", "608,00", "Variabilní symbol", number] {
        assert!(text.contains(part), "{part} not in {text}");
    }
    let (_, view, _) = c.pay.sf(Call::get(&c.emailed_page().await)).await;
    let bank = &view["payment"]["bank_transfer"];
    assert_eq!(bank["amount"]["amount_minor"], 25_100);
    assert_eq!(bank["variable_symbol"], number);
    assert!(bank["qr_svg"].as_str().unwrap().contains("<svg"));

    assert_eq!(
        c.transfer(id, "short", 20_000).await,
        "partial amount_short"
    );
    assert_eq!(c.transfer(id, "over", 30_000).await, "overpaid amount_over");
    assert!(change_of(&c.order(id).await).is_object());
    assert_eq!(c.transfer(id, "difference", 25_100).await, "matched");
    let after = c.order(id).await;
    assert_eq!(after["order"]["total"]["amount_minor"], 60_800);
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [1, 40_000, 40_000]]);
    assert_eq!(c.reserved().await, [2, 0]);
    let (status, body) = c.cancel(id).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("invoice_pending"))
    );
    assert!(matches!(c.issue(id).await, Issued::New(_)));
    let issued = c.documents(id).await;
    let totals: Vec<i64> = issued.iter().map(|d| d.totals.gross_minor).collect();
    assert_eq!(totals, [35_700, -14_900, 40_000]);
    assert_eq!(
        issued[2].taxable_supply_date,
        prague::date(chrono::Utc::now())
    );
    c.documents_add_up(id).await;
    assert_eq!(
        c.transfer(id, "twice", 25_100).await,
        "unmatched already_paid"
    );

    let (status, body) = c.cancel(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [35_700, 25_100]);
    let left: i64 = c
        .documents(id)
        .await
        .iter()
        .map(|d| d.totals.gross_minor)
        .sum();
    assert_eq!(left, 0);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
    assert_eq!(c.reserved().await, [0, 0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_nobody_pays_lapses_once_and_late_money_goes_back(db: PgPool) {
    let c = setup(db.clone()).await;
    let id = c.sell("bank_transfer").await;
    let before = c.order(id).await;
    c.ask_for_more(id, &c.one_more()).await;
    assert_eq!(c.lapse().await.unwrap(), 0);
    c.time_runs_out(&db, id).await;
    assert_eq!(c.lapse().await.unwrap(), 1);
    assert_eq!(c.lapse().await.unwrap(), 0);
    let after = c.order(id).await;
    assert_eq!(after["order"]["lines"], before["order"]["lines"]);
    assert_eq!(change_of(&after), &Value::Null);
    assert_eq!(after["actions"]["create_label"], true);
    assert_eq!(c.reserved().await, [1, 1]);
    let activity = ["order.change_waiting", "order.change_expired"];
    assert_eq!(c.activity_after_sale().await, activity);

    assert_eq!(c.transfer(id, "late", 14_900).await, "matched");
    let late = c.order(id).await;
    assert_eq!(late["order"]["exception"], "late_payment");
    assert_eq!(late["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(late["exception_money"]["to_return"]["amount_minor"], 14_900);
    let url = format!("/admin/v1/orders/{id}/exception/refund");
    let (status, body) = c.as_owner(&url, json!({})).await;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(c.paid_back(id).await, [0, 14_900]);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "paid");
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_drop_a_waiting_change_unless_the_customer_is_paying(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let before = c.order(id).await;
    let asked = c.ask_for_more(id, &c.one_more()).await;
    let (edit, attempt) = (change_of(&asked)["id"].clone(), last_attempt(&asked));
    assert_eq!(asked["actions"]["create_label"], false);
    let refused = c.label(id).await.unwrap_err();
    assert!(matches!(
        refused,
        platform::Error::Conflict {
            code: "change_waiting",
            ..
        }
    ));
    c.refused(id, &without(&before, 1), CONFLICT, "change_waiting")
        .await;
    let (status, body) = c.refund(id, json!({"shipping": true})).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("change_waiting"))
    );

    assert_eq!(c.open_from_email(attempt).await.0, StatusCode::OK);
    c.stripe.becomes("pi_3", "processing");
    for (status, body) in [c.drop_change(id, &edit).await, c.cancel(id).await] {
        assert_eq!(
            (status, &body["code"]),
            (CONFLICT, &json!("payment_in_progress"))
        );
    }
    assert_eq!(change_of(&c.order(id).await)["id"], edit);
    assert_eq!(c.reserved().await, [1, 2]);

    c.stripe.becomes("pi_3", "requires_payment_method");
    for _ in 0..2 {
        assert_eq!(c.drop_change(id, &edit).await.0, StatusCode::NO_CONTENT);
    }
    assert_eq!(c.stripe.status("pi_3"), "canceled");
    let after = c.order(id).await;
    assert_eq!(after["order"]["lines"], before["order"]["lines"]);
    assert_eq!(c.reserved().await, [1, 1]);
    let activity = ["order.change_waiting", "order.change_dropped"];
    assert_eq!(c.activity_after_sale().await, activity);
    let (status, body) = c.open_from_email(attempt).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    c.stripe_reports_success(attempt).await;
    let late = c.order(id).await;
    assert_eq!(late["order"]["exception"], "late_payment");
    assert_eq!(late["order"]["total"]["amount_minor"], 35_700);
    let nobody = json!(Uuid::now_v7());
    assert_eq!(c.drop_change(id, &nobody).await.0, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_card_payment_of_the_difference_can_be_tried_again_but_counts_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let first = last_attempt(&c.ask_for_more(id, &c.one_more()).await);
    assert_eq!(c.open_from_email(first).await.0, StatusCode::OK);
    let mut tx = c.tx().await;
    let failed = commerce::payments::Outcome::Failed;
    commerce::payments::apply_outcome(&mut tx, first, failed, "t")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let page = c.emailed_page().await;
    let (_, view, _) = c.pay.sf(Call::get(&page)).await;
    assert_eq!(view["payment"]["status"], "paid");
    assert_eq!(view["payment"]["can_retry"], true);
    let again = format!("{page}/payment-attempts");
    let (status, body, _) = c.pay.sf(Call::post(&again, json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let after = c.pay_difference(id).await;
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(after["order"]["exception"], Value::Null);
    let (status, body) = c.drop_change(id, &after["attempts"][2]["edit_id"]).await;
    assert_eq!((status, &body["code"]), (CONFLICT, &json!("change_ended")));

    c.stripe_reports_success(first).await;
    let twice = c.order(id).await;
    assert_eq!(twice["order"]["exception"], "duplicate_payment");
    assert_eq!(twice["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(
        twice["exception_money"]["to_return"]["amount_minor"],
        14_900
    );
    assert_eq!(c.reserved().await, [1, 2]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn confirming_a_dearer_change_twice_asks_for_the_money_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let changes = c.one_more();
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
        (CONFLICT, &json!("change_waiting"))
    );
    assert_eq!(c.order(id).await["attempts"].as_array().unwrap().len(), 3);
    assert_eq!(c.asked().await.len(), 1);
    assert_eq!(c.reserved().await, [1, 2]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_the_order_drops_the_waiting_change_first(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let attempt = last_attempt(&c.ask_for_more(id, &c.one_more()).await);
    assert_eq!(c.open_from_email(attempt).await.0, StatusCode::OK);
    let (status, body) = c.cancel(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.stripe.status("pi_3"), "canceled");
    assert_eq!(c.paid_back(id).await, [35_700]);
    assert_eq!(c.reserved().await, [0, 0]);
    let activity = ["order.change_waiting", "order.change_dropped"];
    assert_eq!(c.activity_after_sale().await, activity);
    c.stripe_reports_success(attempt).await;
    let late = c.order(id).await;
    assert_eq!(late["order"]["status"], "cancelled");
    assert_eq!(late["order"]["exception"], "late_payment");
    assert_eq!(late["exception_money"]["to_return"]["amount_minor"], 14_900);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_and_the_deadline_or_a_drop_at_the_same_moment_have_one_winner(db: PgPool) {
    let c = setup(db.clone()).await;
    for (payment_first, dropped) in [(true, false), (false, false), (true, true), (false, true)] {
        let id = c.sell("stripe").await;
        let held = c.reserved().await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        let (edit, attempt) = (change_of(&asked)["id"].clone(), last_attempt(&asked));
        if !dropped {
            c.time_runs_out(&db, id).await;
        }
        let mut busy = c.tx().await;
        sqlx::query("SELECT 1 FROM orders WHERE id = $1 FOR UPDATE")
            .bind(id)
            .execute(&mut *busy)
            .await
            .unwrap();
        let turn = async |first: bool| waiting(&db, if first { 0 } else { 1 }).await;
        let pay = async {
            turn(payment_first).await;
            let mut tx = c.tx().await;
            let succeeded = commerce::payments::Outcome::Succeeded;
            commerce::payments::apply_outcome(&mut tx, attempt, succeeded, "t")
                .await
                .unwrap();
            tx.commit().await.unwrap();
        };
        let end = async {
            turn(!payment_first).await;
            if dropped {
                c.drop_change(id, &edit).await.0
            } else {
                c.lapse().await.unwrap();
                StatusCode::NO_CONTENT
            }
        };
        let release = async {
            waiting(&db, 2).await;
            busy.rollback().await.unwrap();
        };
        let ((), ended, ()) = tokio::join!(pay, end, release);
        let after = c.order(id).await;
        assert_eq!(change_of(&after), &Value::Null);
        let applied = payment_first && dropped;
        let total = if applied { 50_600 } else { 35_700 };
        assert_eq!(after["order"]["total"]["amount_minor"], total);
        let exception = if applied {
            Value::Null
        } else {
            json!("late_payment")
        };
        assert_eq!(after["order"]["exception"], exception);
        let expected = if applied {
            CONFLICT
        } else {
            StatusCode::NO_CONTENT
        };
        assert_eq!(ended, expected);
        let more = i32::from(applied);
        assert_eq!(c.reserved().await, [held[0], held[1] + more]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_later_refund_goes_back_through_the_payment_that_bought_the_piece(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.ask_for_more(id, &c.one_more()).await;
    let order = c.pay_difference(id).await;
    c.issue(id).await;
    let piece = |line| json!({"lines": [{"order_line_id": line_id(&order, line), "quantity": 1}]});
    let (status, body) = c.refund(id, piece(2)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [0, 14_900]);
    let charge = json!({"id": "ch_1", "object": "charge", "payment_intent": "pi_3",
                        "amount": 14_900, "amount_refunded": 14_900, "currency": "czk"});
    c.stripe_says("charge.refunded", charge).await;
    let status = c.order(id).await["order"]["payment"]["status"].clone();
    assert_eq!(status, "partially_refunded");
    let (status, body) = c.refund(id, piece(0)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [12_900, 14_900]);
    let documents = c.documents(id).await;
    let corrects = |n: usize| documents[n].original.as_ref().unwrap().number.clone();
    assert_eq!(corrects(2), documents[1].number);
    assert_eq!(corrects(3), documents[0].number);

    let (status, body) = c.cancel(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [35_700, 14_900]);
    let left: i64 = c
        .documents(id)
        .await
        .iter()
        .map(|d| d.totals.gross_minor)
        .sum();
    assert_eq!(left, 0);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_piece_paid_by_two_payments_goes_back_through_both_and_a_failed_part_is_paid_again(
    db: PgPool,
) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.price(0, 40_000).await;
    let swap = c.swap(&c.order(id).await, 1, 0);
    c.ask_for_more(id, &swap).await;
    let order = c.pay_difference(id).await;
    c.issue(id).await;
    let piece = json!({"lines": [{"order_line_id": line_id(&order, 1), "quantity": 1}]});

    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_2", "failed"));
    let (status, body) = c.refund(id, piece.clone()).await;
    assert_eq!(
        (status, &body["code"]),
        (CONFLICT, &json!("refund_rejected"))
    );
    assert_eq!(c.paid_back(id).await, [0, 0]);
    assert_eq!(c.documents(id).await.len(), 3);

    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", "failed"));
    let (status, body) = c.refund(id, piece).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["plan"]["amount"]["amount_minor"], 40_000);
    assert_eq!(body["refund"]["status"], "failed");
    assert_eq!(c.paid_back(id).await, [14_900, 0]);
    let documents = c.documents(id).await;
    assert_eq!(documents.len(), 4);
    assert_eq!(documents[3].totals.gross_minor, -40_000);
    assert_eq!(c.told_about_refunds().await, [""; 0]);
    let owed = c.order(id).await;
    assert_eq!(owed["order"]["payment"]["status"], "partially_refunded");
    let refunds = owed["refunds"].as_array().unwrap();
    assert_eq!(refunds.last().unwrap()["status"], "failed");
    assert_eq!(
        refunds.last().unwrap()["credit_note_id"],
        body["credit_note_id"]
    );

    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    let failed = body["refund"]["id"].as_str().unwrap();
    let (status, body) = c
        .as_owner(&format!("/admin/v1/refunds/{failed}/retry"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
    assert_eq!(c.documents(id).await.len(), 4);
    let told = c.told_about_refunds().await;
    assert_eq!(told.len(), 1);
    assert!(told[0].contains("400,00"), "{}", told[0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_through_two_payments_is_as_far_as_its_part_that_waits(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.price(0, 40_000).await;
    let swap = c.swap(&c.order(id).await, 1, 0);
    c.ask_for_more(id, &swap).await;
    let order = c.pay_difference(id).await;
    c.issue(id).await;
    let piece = json!({"lines": [{"order_line_id": line_id(&order, 1), "quantity": 1}]});

    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", ""));
    let mut parts = Vec::new();
    for _ in 0..2 {
        let (status, body) = c.refund_with_key(id, &piece, "one").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["refund"]["status"], "pending", "{body}");
        assert_eq!(body["refund"]["provider_ref"], Value::Null);
        assert_eq!(body["plan"]["amount"]["amount_minor"], 40_000);
        assert!(body["credit_note_id"].is_string(), "{body}");
        assert_eq!(c.paid_back(id).await, [14_900, 0]);
        parts.push(body["refund"]["id"].as_str().unwrap().parse().unwrap());
    }
    assert_eq!(parts[0], parts[1]);

    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    assert_eq!(c.retry(parts[0]).await.0, StatusCode::OK);
    assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
    let (status, body) = c.refund_with_key(id, &piece, "one").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["refund"]["status"], "succeeded", "{body}");
    assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_part_paid_again_after_it_failed_no_longer_fails_the_refund(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.price(0, 40_000).await;
    let swap = c.swap(&c.order(id).await, 1, 0);
    c.ask_for_more(id, &swap).await;
    let order = c.pay_difference(id).await;
    c.issue(id).await;
    let piece = json!({"lines": [{"order_line_id": line_id(&order, 1), "quantity": 1}]});

    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", "failed"));
    let (_, first) = c.refund_with_key(id, &piece, "one").await;
    assert_eq!(first["refund"]["status"], "failed", "{first}");
    let part: Uuid = first["refund"]["id"].as_str().unwrap().parse().unwrap();
    let _ = c.retry(part).await;
    let (_, again) = c.refund_with_key(id, &piece, "one").await;
    assert_eq!(again["refund"]["status"], "failed", "{again}");
    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    assert_eq!(c.retry(part).await.0, StatusCode::OK);
    let (status, body) = c.refund_with_key(id, &piece, "one").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["refund"]["status"], "succeeded", "{body}");
    assert_eq!(body["credit_note_id"], first["credit_note_id"]);
    assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_withdrawal_after_a_paid_change_returns_both_payments(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.ask_for_more(id, &c.one_more()).await;
    c.pay_difference(id).await;
    c.issue(id).await;
    let url = c.withdraw_everything(id).await;
    let (_, body) = c.as_owner(&format!("{url}/receive"), json!({})).await;
    assert_eq!(body["amount"]["amount_minor"], 50_600);
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", "failed"));
    let (status, body) = c.as_owner(&format!("{url}/refund"), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [35_700, 0]);
    let owed = c.order(id).await;
    assert_eq!(owed["order"]["payment"]["status"], "partially_refunded");
    let withdrawal = &owed["withdrawals"][0];
    assert_eq!(withdrawal["status"], "open");
    assert_eq!(withdrawal["owed"], true);
    assert_eq!(withdrawal["failed_amount"]["amount_minor"], 14_900);

    let retry = format!(
        "/admin/v1/refunds/{}/retry",
        body["refund"]["id"].as_str().unwrap()
    );
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", ""));
    let (status, body) = c.as_owner(&retry, json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let order = c.order(id).await;
    assert_eq!(order["withdrawals"][0]["status"], "open");
    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    let silent = order["refunds"].as_array().unwrap().last().unwrap()["id"].clone();
    let silent: Uuid = silent.as_str().unwrap().parse().unwrap();
    c.job(silent).await.unwrap();
    assert_eq!(c.paid_back(id).await, [35_700, 14_900]);
    let order = c.order(id).await;
    assert_eq!(order["order"]["payment"]["status"], "refunded");
    assert_eq!(order["withdrawals"][0]["status"], "refunded");
    assert_eq!(order["withdrawals"][0]["amount"]["amount_minor"], 50_600);
    assert_eq!(c.told_about_refunds().await.len(), 1);
    let totals: Vec<i64> = c
        .documents(id)
        .await
        .iter()
        .map(|d| d.totals.gross_minor)
        .collect();
    assert_eq!(totals, [35_700, 14_900, -35_700, -14_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cheaper_change_after_a_paid_one_returns_the_money_and_sales_count_it_once(db: PgPool) {
    let c = setup(db).await;
    let mut tx = c.tx().await;
    sqlx::query("UPDATE tax_profiles SET vat_payer = false, vat_id = NULL")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let id = c.sell("stripe").await;
    c.ask_for_more(id, &c.one_more()).await;
    let order = c.pay_difference(id).await;
    c.issue(id).await;
    let today = commerce::invoicing::prague::date(chrono::Utc::now());
    let url = format!("/admin/v1/analytics/dashboard?from={today}&to={today}");
    let revenue = async || {
        let (_, d) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        d["sales"][0]["revenue_minor"].as_i64().unwrap()
    };
    assert_eq!(revenue().await, 50_600);
    c.change_paid(id, without(&order, 2)).await;
    assert_eq!(c.paid_back(id).await, [0, 14_900]);
    assert_eq!(revenue().await, 35_700);
    let (status, body) = c.refund(id, json!({"shipping": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [7_900, 14_900]);
    assert_eq!(revenue().await, 27_800);
    let documents = c.documents(id).await;
    assert!(documents.iter().all(|d| d.vat_recap.is_empty()));
    let totals: Vec<i64> = documents.iter().map(|d| d.totals.gross_minor).collect();
    assert_eq!(totals, [35_700, 14_900, -14_900, -7_900]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_email_about_the_difference_is_in_the_language_of_the_order(db: PgPool) {
    let c = setup(db).await;
    let expected: HashMap<&str, [&str; 2]> = [
        ("cs", ["Doplatek k objednávce", "uhradíte doplatek 149,00"]),
        ("sk", ["Doplatok k objednávke", "uhradíte doplatok 149,00"]),
        (
            "en",
            ["difference to pay", "the difference of CZK\u{a0}149.00"],
        ),
    ]
    .into();
    for (locale, [subject, sentence]) in expected {
        let id = c.sell("stripe").await;
        let mut tx = c.tx().await;
        sqlx::query("UPDATE orders SET locale = $2 WHERE id = $1")
            .bind(id)
            .bind(locale)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        c.ask_for_more(id, &c.one_more()).await;
        let (title, text) = c.asked().await.pop().unwrap();
        assert!(title.contains(subject), "{title}");
        assert!(text.contains(sentence), "{text}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_change_takes_effect_whatever_happened_to_the_product_meanwhile(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let swap = c.swap(&c.order(id).await, 1, 1);
    let mut changes = swap;
    changes["add"][0]["quantity"] = json!(2);
    c.ask_for_more(id, &changes).await;
    c.price(1, 99_900).await;
    for sql in [
        "UPDATE inventory_levels SET on_hand = reserved WHERE $1::uuid IS NOT NULL",
        "DELETE FROM products p USING order_lines l WHERE l.order_id = $1 AND l.product_id = p.id",
    ] {
        c.sql(sql, id).await;
    }
    let after = c.pay_difference(id).await;
    assert_eq!(after["order"]["exception"], Value::Null);
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [2, 14_900, 29_800]]);
    assert!(matches!(c.issue(id).await, Issued::New(_)));
    c.documents_add_up(id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_for_a_change_the_order_can_no_longer_take_is_a_late_payment(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let attempt = last_attempt(&c.ask_for_more(id, &c.one_more()).await);
    assert_eq!(c.open_from_email(attempt).await.0, StatusCode::OK);
    let elsewhere = json!({"id": "re_dashboard", "object": "refund", "payment_intent": "pi_2",
                           "amount": 35_700, "currency": "czk", "status": "succeeded"});
    c.stripe_says("refund.created", elsewhere).await;
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
    c.stripe_reports_success(attempt).await;
    let after = c.order(id).await;
    assert_eq!(after["order"]["exception"], "late_payment");
    assert_eq!(
        after["exception_money"]["to_return"]["amount_minor"],
        14_900
    );
    assert_eq!(after["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(change_of(&after), &Value::Null);
    assert_eq!(c.reserved().await, [1, 1]);
    let outcomes: Vec<String> = sqlx::query_scalar(
        "SELECT outcome FROM platform.provider_events ORDER BY received_at DESC LIMIT 1",
    )
    .fetch_all(&c.pay.runtime)
    .await
    .unwrap();
    assert_eq!(outcomes, ["applied"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn transfers_for_an_order_without_a_change_match_as_before(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer").await.id;
    for (transfer, amount, status) in [
        ("less", 20_000, "partial amount_short"),
        ("more", 21_000, "overpaid amount_over"),
        ("exact", 20_800, "matched"),
        ("again", 20_800, "unmatched already_paid"),
    ] {
        assert_eq!(c.transfer(id, transfer, amount).await, status);
    }
    let order = c.order(id).await;
    assert_eq!(order["order"]["payment"]["status"], "paid");
    assert_eq!(order["order"]["exception"], Value::Null);
}

impl Ctx {
    /// A paid order whose second item was swapped for `pieces` dearer ones, paid by card.
    pub(crate) async fn dearer_swap(&self, price: i64, pieces: i32) -> (Uuid, Value) {
        let id = self.sell("stripe").await;
        self.price(0, price).await;
        let mut swap = self.swap(&self.order(id).await, 1, 0);
        swap["add"][0]["quantity"] = json!(pieces);
        self.ask_for_more(id, &swap).await;
        let order = self.pay_difference(id).await;
        self.issue(id).await;
        (id, order)
    }

    pub(crate) async fn refund_ids(&self, id: Uuid) -> Vec<Uuid> {
        let order = self.order(id).await;
        let refunds = order["refunds"].as_array().unwrap().iter();
        refunds
            .map(|r| r["id"].as_str().unwrap().parse().unwrap())
            .collect()
    }

    async fn owed(&self, id: Uuid) -> Vec<(String, bool)> {
        let order = self.order(id).await;
        let refunds = order["refunds"].as_array().unwrap().iter();
        refunds
            .map(|r| {
                let status = r["status"].as_str().unwrap().to_owned();
                (status, r["owed"] == json!(true))
            })
            .collect()
    }

    pub(crate) async fn retry(&self, refund: Uuid) -> (StatusCode, Value) {
        self.as_owner(&format!("/admin/v1/refunds/{refund}/retry"), json!({}))
            .await
    }

    async fn to_ship(&self) -> usize {
        let call = Call::get("/admin/v1/orders?to_ship=true");
        let (_, page) = self.pay.admin(call, &self.pay.employee).await;
        page["items"].as_array().unwrap().len()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_part_of_a_refund_is_paid_before_another_refund_takes_its_money(db: PgPool) {
    let c = setup(db).await;
    let (id, order) = c.dearer_swap(20_000, 2).await;
    let one = json!([{"order_line_id": line_id(&order, 1), "quantity": 1}]);
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", "failed"));
    let (status, body) = c.refund(id, json!({"lines": one, "shipping": true})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [7_900, 0]);
    let failed = body["refund"]["id"].as_str().unwrap().parse().unwrap();
    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    let owed = (CONFLICT, json!("refund_part_failed"));
    let (status, body) = c.refund(id, json!({"lines": one})).await;
    assert_eq!((status, body["code"].clone()), owed);
    let (status, body) = c.preview(id, &without(&order, 0)).await;
    assert_eq!((status, body["code"].clone()), owed);

    assert_eq!(c.retry(failed).await.0, StatusCode::OK);
    assert_eq!(c.paid_back(id).await, [7_900, 20_000]);
    let (status, body) = c.refund(id, json!({"lines": one})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [22_800, 25_100]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cheaper_change_sends_its_second_payout_only_after_the_first_is_accepted(db: PgPool) {
    let c = setup(db).await;
    for answer in ["failed", ""] {
        let (id, order) = c.dearer_swap(40_000, 1).await;
        let first = order["attempts"][1]["provider_ref"].as_str().unwrap();
        let first: &'static str = Box::leak(first.to_owned().into_boxed_str());
        *c.stripe.refunds_of_intent_are.lock().unwrap() = Some((first, answer));
        c.change_paid(id, without(&order, 1)).await;
        assert_eq!(c.paid_back(id).await, [0, 0]);
        let refunds = c.refund_ids(id).await;
        assert_eq!(refunds.len(), 2);
        let _ = c.job(refunds[1]).await;
        assert_eq!(c.paid_back(id).await, [0, 0]);
        *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
        for refund in refunds {
            let (status, body) = c.retry(refund).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
        assert_eq!(c.documents(id).await.len(), 4);
        c.documents_add_up(id).await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn dropping_a_change_that_ended_meanwhile_leaves_the_next_one_alone(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let asked = c.ask_for_more(id, &c.one_more()).await;
    let old = change_of(&asked)["id"].clone();
    let opened = c.open_from_email(last_attempt(&asked)).await;
    assert_eq!(opened.0, StatusCode::OK);
    let answering = c.stripe.held.write().await;
    let ((status, body), next) = tokio::join!(c.drop_change(id, &old), async {
        while c.stripe.status("pi_3") != "canceled" {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(c.drop_change(id, &old).await.0, StatusCode::NO_CONTENT);
        let next = c.ask_for_more(id, &c.one_more()).await;
        drop(answering);
        change_of(&next)["id"].clone()
    });
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(change_of(&c.order(id).await)["id"], next);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cash_order_rounded_down_and_never_changed_is_refunded_in_full(db: PgPool) {
    let c = setup(db).await;
    c.price(0, 12_945).await;
    let id = c.place("cod").await.id;
    let cod = |action: &str| format!("/admin/v1/orders/{id}/cod/{action}");
    let (status, body) = c.as_owner(&cod("deliver"), json!({})).await;
    assert!(status.is_success(), "{body}");
    let cash = json!({"tender": "cash", "collector": "carrier"});
    let (status, body) = c.as_owner(&cod("collect"), cash).await;
    assert!(status.is_success(), "{body}");
    let order = c.order(id).await;
    assert_eq!(order["order"]["rounding"]["amount_minor"], -45);
    let all = json!({"lines": [{"order_line_id": line_id(&order, 0), "quantity": 1}],
                     "shipping": true, "payment_fee": true});
    let (status, body) = c.refund(id, all).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.paid_back(id).await, [24_700]);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_whose_change_waits_is_not_in_the_list_to_ship(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    assert_eq!(c.to_ship().await, 1);
    let asked = c.ask_for_more(id, &c.one_more()).await;
    assert_eq!(c.to_ship().await, 0);
    c.drop_change(id, &change_of(&asked)["id"]).await;
    assert_eq!(c.to_ship().await, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_part_staff_paid_back_at_stripe_does_not_block_later_refunds(db: PgPool) {
    let c = setup(db).await;
    let (id, order) = c.dearer_swap(20_000, 2).await;
    let one = |line| json!([{"order_line_id": line_id(&order, line), "quantity": 1}]);
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_3", "failed"));
    c.refund(id, json!({"lines": one(1), "shipping": true}))
        .await;
    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    let by_hand = json!({"id": "re_dashboard", "object": "refund", "payment_intent": "pi_3",
                         "amount": 20_000, "currency": "czk", "status": "succeeded"});
    c.stripe_says("refund.created", by_hand).await;
    assert_eq!(c.paid_back(id).await, [7_900, 20_000]);
    let (status, body) = c.refund(id, json!({"lines": one(0)})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = c.cancel(id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.paid_back(id).await, [35_700, 25_100]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_part_is_owed_until_it_is_paid_again_here_or_at_stripe(db: PgPool) {
    let c = setup(db).await;
    for at_stripe in [false, true] {
        let (id, order) = c.dearer_swap(20_000, 2).await;
        let paid = order["attempts"].as_array().unwrap().last().unwrap();
        let intent = paid["provider_ref"].as_str().unwrap();
        let intent: &'static str = Box::leak(intent.to_owned().into_boxed_str());
        let one = json!([{"order_line_id": line_id(&order, 1), "quantity": 1}]);
        *c.stripe.refunds_of_intent_are.lock().unwrap() = Some((intent, "failed"));
        c.refund(id, json!({"lines": one, "shipping": true})).await;
        assert_eq!(
            c.owed(id).await,
            [("succeeded", false), ("failed", true)].map(owned)
        );
        let failed = c.refund_ids(id).await[1];
        c.retry(failed).await;
        assert_eq!(
            c.owed(id).await,
            [("succeeded", false), ("failed", true), ("failed", false)].map(owned)
        );
        *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
        if at_stripe {
            let by_hand = json!({"id": "re_dashboard", "object": "refund", "amount": 20_000,
                                 "payment_intent": intent, "currency": "czk",
                                 "status": "succeeded"});
            c.stripe_says("refund.created", by_hand).await;
        } else {
            assert_eq!(c.retry(failed).await.0, StatusCode::OK);
        }
        assert_eq!(
            c.owed(id).await,
            [
                ("succeeded", false),
                ("failed", false),
                ("failed", false),
                ("succeeded", false)
            ]
            .map(owned)
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_part_paid_back_at_stripe_is_not_paid_a_second_time(db: PgPool) {
    let c = setup(db).await;
    let (id, order) = c.dearer_swap(20_000, 4).await;
    let paid = order["attempts"].as_array().unwrap().last().unwrap();
    let intent = paid["provider_ref"].as_str().unwrap();
    let intent: &'static str = Box::leak(intent.to_owned().into_boxed_str());
    let one = json!([{"order_line_id": line_id(&order, 1), "quantity": 1}]);
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some((intent, "failed"));
    c.refund(id, json!({"lines": one, "shipping": true})).await;
    let failed = c.refund_ids(id).await[1];
    assert!(c.owed(id).await[1].1);
    *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
    let by_hand = |id: &str, amount: i64| {
        json!({"id": id, "object": "refund", "amount": amount, "payment_intent": intent,
               "currency": "czk", "status": "succeeded"})
    };
    c.stripe_says("refund.created", by_hand("re_other", 100))
        .await;
    assert!(c.owed(id).await[1].1);
    c.stripe_says("refund.updated", by_hand("re_same", 20_000))
        .await;
    assert!(c.owed(id).await.iter().all(|(_, owed)| !owed));
    let (status, body) = c.retry(failed).await;
    assert_eq!((status, &body["code"]), (CONFLICT, &json!("not_retryable")));
    assert_eq!(c.paid_back(id).await, [7_900, 20_100]);
    let (status, body) = c.refund(id, json!({"lines": one})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn one_payment_back_at_stripe_settles_one_of_two_failed_refunds(db: PgPool) {
    let c = setup(db).await;
    c.price(1, 12_900).await;
    let id = c.sell("stripe").await;
    let order = c.order(id).await;
    let paid = order["attempts"].as_array().unwrap().last().unwrap();
    let says = |id: &str, status: &str, ours: Value| {
        json!({"id": id, "object": "refund", "payment_intent": paid["provider_ref"],
               "amount": 12_900, "currency": "czk", "status": status, "metadata": ours})
    };
    for (line, kind) in ["refund.updated", "charge.refund.updated"]
        .into_iter()
        .enumerate()
    {
        let one = json!([{"order_line_id": line_id(&order, line), "quantity": 1}]);
        let (status, body) = c.refund(id, json!({"lines": one})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let ours = json!({"refund_id": body["refund"]["id"]});
        c.stripe_says(kind, says(&format!("re_{line}"), "failed", ours))
            .await;
    }
    assert_eq!(c.owed(id).await, [("failed", true); 2].map(owned));
    c.stripe_says(
        "refund.created",
        says("re_dashboard", "succeeded", json!({})),
    )
    .await;
    assert_eq!(
        c.owed(id).await,
        [("failed", false), ("failed", true), ("succeeded", false)].map(owned)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_older_return_at_stripe_told_late_does_not_pay_a_newer_failed_refund(db: PgPool) {
    let c = setup(db).await;
    c.price(1, 12_900).await;
    let id = c.sell("stripe").await;
    let order = c.order(id).await;
    let paid = order["attempts"].as_array().unwrap().last().unwrap();
    let before = (chrono::Utc::now() - chrono::Duration::minutes(5)).timestamp();
    let says = |id: &str, status: &str, more: Value| {
        let mut refund = json!({"id": id, "object": "refund", "amount": 12_900, "currency": "czk",
                                "payment_intent": paid["provider_ref"], "status": status});
        let fields = refund.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        refund
    };
    let one = json!([{"order_line_id": line_id(&order, 1), "quantity": 1}]);
    let (_, body) = c.refund(id, json!({"lines": one})).await;
    let ours = body["refund"]["id"].clone();
    let failed = says(
        "re_ours",
        "failed",
        json!({"metadata": {"refund_id": ours}}),
    );
    c.stripe_says("refund.failed", failed).await;
    assert_eq!(c.owed(id).await, [("failed", true)].map(owned));
    let returned = says("re_dashboard", "succeeded", json!({"created": before}));
    c.stripe_says("refund.created", returned).await;
    assert_eq!(
        c.owed(id).await,
        [("succeeded", false), ("failed", true)].map(owned)
    );
    let ours = ours.as_str().unwrap().parse().unwrap();
    assert_eq!(c.retry(ours).await.0, StatusCode::OK);
    assert_eq!(c.paid_back(id).await, [25_800]);
}

fn owned((status, owed): (&str, bool)) -> (String, bool) {
    (status.to_owned(), owed)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_second_payout_marked_failed_at_the_same_moment_is_not_sent(db: PgPool) {
    let c = setup(db.clone()).await;
    let (id, order) = c.dearer_swap(40_000, 1).await;
    *c.stripe.refunds_of_intent_are.lock().unwrap() = Some(("pi_2", ""));
    c.change_paid(id, without(&order, 1)).await;
    let second = c.refund_ids(id).await[1];
    let lock = "LOCK TABLE refunds IN ACCESS EXCLUSIVE MODE";
    let mut busy = c.tx().await;
    sqlx::query(lock).execute(&mut *busy).await.unwrap();
    let (pay, tenant) = (&c.pay, c.pay.shop.tenant);
    let sends =
        commerce::payments::retry_refund(&pay.runtime, &pay.s.checkout.payments, tenant, second);
    let first_is_refused = async {
        waiting(&db, 1).await;
        let mut tx = c.tx().await;
        let refused = async {
            sqlx::query(lock).execute(&mut *tx).await.unwrap();
            let refuse = "UPDATE refunds SET status = 'failed', finalized_at = now()
                 WHERE order_id = $1";
            sqlx::query(refuse)
                .bind(id)
                .execute(&mut *tx)
                .await
                .unwrap();
            waiting(&db, 1).await;
        };
        let release = async {
            waiting(&db, 2).await;
            busy.rollback().await.unwrap();
        };
        tokio::join!(refused, release);
        tx.commit().await.unwrap();
    };
    let (sent, ()) = tokio::join!(sends, first_is_refused);
    assert_eq!(
        sent.unwrap().status,
        commerce::payments::RefundStatus::Failed
    );
    assert!(c.stripe.refunds.lock().unwrap().is_empty());
    for refund in c.refund_ids(id).await {
        *c.stripe.refunds_of_intent_are.lock().unwrap() = None;
        assert_eq!(c.retry(refund).await.0, StatusCode::OK);
    }
    assert_eq!(c.paid_back(id).await, [14_900, 25_100]);
    assert_eq!(c.stripe.refunds.lock().unwrap().len(), 2);
}
