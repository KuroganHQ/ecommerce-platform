use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use commerce::withdrawals;
use serde_json::json;
use sqlx::PgPool;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt};
use crate::paid_order_edits::{IBAN, without};
use crate::payment_providers::StandIn;
use crate::tatrapay_payments::started;

async fn shop(db: &PgPool) -> Ctx {
    StandIn::Tatrapay.shop(db, "tatrapay").await
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_return_the_money_by_hand_and_the_bank_is_not_asked(db: PgPool) {
    let c = shop(&db).await;
    let id = c.sell("tatrapay").await;
    let asked = *c.tatra.unexpected_reads.lock().unwrap();
    let (status, body) = c.refund(id, json!({"shipping": true, "iban": IBAN})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.refunds(id).await, [(7_900, "succeeded".into())]);
    let order = c.order(id).await;
    assert_eq!(order["refunds"][0]["iban"], IBAN);
    assert_eq!(order["order"]["payment"]["status"], "partially_refunded");
    let mail = c.told_about_refunds().await.pop().unwrap();
    assert!(mail.contains(IBAN), "{mail}");

    let (status, body) = c.refund(id, json!({"shipping": true})).await;
    assert_eq!(body["code"], "invalid_refund", "{status} {body}");
    assert_eq!(c.cancel(id).await.0, StatusCode::OK);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
    let papers = c.documents(id).await;
    assert_eq!(papers.len(), 3, "an invoice and two credit notes");
    assert_eq!(papers.iter().map(|d| d.totals.gross_minor).sum::<i64>(), 0);
    assert_eq!(*c.tatra.unexpected_reads.lock().unwrap(), asked);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_item_taken_off_and_a_withdrawal_ask_for_the_account(db: PgPool) {
    let c = shop(&db).await;
    let id = c.sell("tatrapay").await;
    let cheaper = without(&c.order(id).await, 1);
    let (_, shown) = c.preview(id, &cheaper).await;
    assert_eq!(shown["needs_iban"], true, "{shown}");
    let changes = json!({"changes": cheaper, "confirmation": shown["confirmation"]});
    let url = format!("/admin/v1/orders/{id}/edits");
    let call = Call::post(&url, changes).key("k");
    let (status, body) = c.pay.admin(call, &c.pay.owner).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "iban_required");
    c.change_paid(id, cheaper).await;
    assert_eq!(c.refunds(id).await, [(14_900, "succeeded".into())]);

    let mut tx = c.tx().await;
    let form = withdrawals::form(&mut tx, id).await.unwrap();
    assert!(form.needs_iban);
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_that_came_too_late_is_returned_by_hand(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, reference) = started(&c).await;
    let over = "UPDATE orders SET payment_expires_at = now() - interval '25 hours' WHERE id = $1";
    c.bank_says(attempt, &reference, crate::tatrapay_stand_in::PAYING)
        .await;
    c.sql(over, placed.id).await;
    assert_eq!(c.expiry_runs().await, 1);
    c.bank_says(attempt, &reference, ("AUTH_DONE", "ACCC"))
        .await;
    let late = c.order(placed.id).await;
    assert_eq!(late["order"]["exception"], "late_payment");

    let url = format!("/admin/v1/orders/{}/exception/refund", placed.id);
    let (status, body) = c.as_owner(&url, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.refunds(placed.id).await, [(20_800, "succeeded".into())]);
    let settled = "SELECT exception_resolved_at IS NOT NULL FROM orders WHERE id = $1";
    let settled = sqlx::query_scalar::<_, bool>(settled).bind(placed.id);
    assert!(settled.fetch_one(&mut *c.tx().await).await.unwrap());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_order_says_until_when_it_waits_for_accepted_money(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, reference) = started(&c).await;
    let expected = async || {
        let order = c.order(placed.id).await;
        let at_bank = order["order"]["payment"]["at_bank"].clone();
        let until = at_bank["expected_until"].as_str();
        until.map(|t| t.parse::<DateTime<Utc>>().unwrap() - Utc::now())
    };
    assert_eq!(expected().await, None);
    c.bank_says(attempt, &reference, crate::tatrapay_stand_in::PAYING)
        .await;
    assert_eq!(expected().await, None, "chosen, not accepted");
    c.bank_says(attempt, &reference, ("AUTH_DONE", "ACSP"))
        .await;
    let changes = without(&c.order(placed.id).await, 0);
    c.refused(
        placed.id,
        &changes,
        StatusCode::CONFLICT,
        "payment_on_its_way",
    )
    .await;
    let week = Duration::days(7) - Duration::minutes(5)..=Duration::days(7);
    assert!(week.contains(&expected().await.unwrap()));
    let over = "UPDATE orders SET payment_expires_at = now() - interval '2 days' WHERE id = $1";
    c.sql(over, placed.id).await;
    assert!(
        week.contains(&expected().await.unwrap()),
        "also past the deadline"
    );
    assert_eq!(last_attempt(&c.order(placed.id).await), attempt);
}
