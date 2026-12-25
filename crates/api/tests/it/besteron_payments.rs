use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::checkout::Settings;
use commerce::modules::{ModuleKind, accounts};
use commerce::payments::{MethodKind, Payments};
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Placed, last_attempt};
use crate::payment_providers::{StandIn, payment};

const IBAN: &str = "SK3112000000198742637541";
const BANK: &str = "GIBACZPX";

fn account(client_id: &str, methods: &str) -> BTreeMap<String, String> {
    [
        ("client_id", client_id),
        ("payment_key", "pay-key"),
        ("api_key", "api-key"),
        ("methods", methods),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into()
}

impl Ctx {
    pub(crate) async fn has_besteron(&mut self) {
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
        );
        self.pay.s.carriers = Some(carriers.unwrap());
        self.pay.s.checkout = Arc::new(Settings {
            payments: Payments {
                besteron: Some(self.besteron.client().await),
                secrets: Some(secrets),
                ..self.pay.s.checkout.payments.clone()
            },
            packeta: None,
        });
        self.saves_besteron("1234567890", "TATRSKBX,GIBACZPX,CARD")
            .await
            .unwrap();
        let mut tx = self.tx().await;
        let on = "INSERT INTO enabled_carriers (tenant_id, carrier)
                  SELECT tenant_id, carrier FROM carrier_accounts";
        sqlx::query(on).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn saves_besteron(&self, id: &str, methods: &str) -> Result<(), platform::Error> {
        let mut tx = self.tx().await;
        let (carriers, kind) = (self.pay.s.carriers.as_ref().unwrap(), ModuleKind::Besteron);
        let account = account(id, methods);
        accounts::configure(&mut tx, carriers, "t", kind, None, account).await?;
        tx.commit().await?;
        let (db, payments) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        accounts::check(db, carriers, payments, self.pay.shop.tenant, kind).await?;
        Ok(())
    }

    async fn besteron_says(
        &self,
        attempt: Uuid,
        id: &str,
        status: &str,
        method: &str,
    ) -> [Value; 2] {
        self.besteron.becomes(id, status, json!(method));
        self.bank_is_asked(attempt).await;
        self.pay.process_events().await;
        self.states(attempt).await
    }

    async fn states(&self, attempt: Uuid) -> [Value; 2] {
        let mut tx = self.tx().await;
        let order = "SELECT order_id FROM payment_attempts WHERE id = $1";
        let order = sqlx::query_scalar::<_, Uuid>(order).bind(attempt);
        let order = order.fetch_one(&mut *tx).await.unwrap();
        let order = self.order(order).await["order"].clone();
        [order["status"].clone(), order["payment"]["status"].clone()]
    }

    async fn page_of(&self, placed: &Placed) -> Value {
        let call = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
        self.pay.sf(call).await.1["payment"].clone()
    }

    async fn gets(&self, url: &str) -> (StatusCode, Option<String>, String) {
        let (status, body, res) = Call::get(url).send_text(&self.pay.s).await;
        let to = res.headers().get("location");
        (status, to.map(|to| to.to_str().unwrap().to_owned()), body)
    }

    async fn asks_at(&self, attempt: Uuid) -> Option<i64> {
        let mut tx = self.tx().await;
        let hours = "SELECT round(extract(epoch FROM ask_at - now()) / 3600)::bigint
                     FROM payment_attempts WHERE id = $1";
        let hours = sqlx::query_scalar(hours).bind(attempt);
        hours.fetch_one(&mut *tx).await.unwrap()
    }
}

async fn shop(db: &PgPool) -> Ctx {
    StandIn::Besteron.shop(db, "besteron").await
}

async fn started(c: &Ctx) -> (Placed, Uuid, String) {
    let placed = c.place("besteron").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    (placed, last_attempt(&order), id)
}

const PAID: [&str; 2] = ["confirmed", "paid"];

async fn ran_out_a_day_ago(db: &PgPool, id: &str) {
    let heard = "UPDATE platform.provider_events SET received_at = now() - interval '25 hours'
                 WHERE provider = 'besteron' AND event_id = $1 || ':Timeouted'";
    let heard = sqlx::query(heard).bind(id).execute(db).await.unwrap();
    assert_eq!(heard.rows_affected(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_pays_on_besterons_page_and_comes_back_to_the_shop(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let order = c.order(placed.id).await;
    let sent = c.besteron.started.lock().unwrap()[0].clone();
    let number = order["order"]["number"].to_string();
    for (field, expected) in [
        ("transactionType", json!("SALE")),
        ("totalAmount", json!(20_800)),
        ("currencyCode", json!("CZK")),
        ("orderNumber", json!(number.trim_matches('"'))),
        ("language", json!("CS")),
        ("paymentMethods", json!([BANK, "CARD"])),
        ("setting", json!({"hideRepeat": true})),
        (
            "callback",
            json!({"returnUrl": "http://api.test/webhooks/besteron/return",
                            "notificationUrl": "http://api.test/webhooks/besteron"}),
        ),
    ] {
        assert_eq!(sent[field], expected, "{field}");
    }
    let buyer = sent["buyer"].as_object().unwrap();
    assert_eq!(buyer.keys().collect::<Vec<_>>(), ["email"]);
    let items = sent["items"].as_array().unwrap();
    assert_eq!((items.len(), &items[0]["amount"]), (1, &json!(20_800)));
    let lives = sent["validityTime"].as_i64().unwrap();
    assert!((850..=900).contains(&lives), "{lives}");

    let back = format!("/webhooks/besteron/return?transactionId={id}");
    let (status, to, _) = c.gets(&back).await;
    let to = to.unwrap();
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(to.starts_with("http://checkout.besteron.localhost"), "{to}");
    assert!(
        to.ends_with(&format!("/payment-return?paymentId={id}")),
        "{to}"
    );
    assert_eq!(
        c.page_of(&placed).await["status"],
        "unpaid",
        "coming back proves nothing"
    );

    let paid = c.besteron_says(attempt, &id, "Completed", BANK).await;
    assert_eq!(paid, PAID);
    let asked = *c.besteron.unexpected_reads.lock().unwrap();
    c.bank_is_asked(attempt).await;
    assert_eq!(
        *c.besteron.unexpected_reads.lock().unwrap(),
        asked,
        "the answer was final"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_link_carries_our_note_behind_a_hash_and_opens_again(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    c.besteron
        .expects_the_question_of_an_opened_link(payment(&c.order(placed.id).await));
    let url = format!("{}/payment-attempts/{attempt}/init", placed.page);
    let call = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
    let (status, body, _) = c.pay.sf(call).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let link = format!("https://gate.test/widget?sh=hash-{id}#paymentId={id}");
    assert_eq!(body["action"]["url"], link, "{body}");
    assert_eq!(c.besteron.started.lock().unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_right_amount_in_the_right_currency_pays(db: PgPool) {
    let c = shop(&db).await;
    for (field, wrong) in [
        ("totalAmount", json!(20_799)),
        ("currencyCode", json!("EUR")),
    ] {
        let (_, attempt, id) = started(&c).await;
        let intent = {
            let payments = c.besteron.payments.lock().unwrap();
            let mut intent = payments[&id]["paymentIntent"].clone();
            intent[field] = wrong;
            intent
        };
        c.besteron.change(&id, "paymentIntent", intent);
        let after = c.besteron_says(attempt, &id, "Completed", BANK).await;
        assert_eq!(after, ["pending", "unpaid"], "{field}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_only_makes_us_ask_and_tells_nobody_whether_it_was_right(db: PgPool) {
    let c = shop(&db).await;
    let (_, _, id) = started(&c).await;
    let waiting = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.ask'";
    let unknown = Uuid::new_v4();
    let mut answers = Vec::new();
    for query in [
        "",
        "?transactionId=",
        "?transactionId=x",
        "?paymentId=1&eventType=REFUND",
    ] {
        answers.push(c.gets(&format!("/webhooks/besteron{query}")).await);
    }
    answers.push(
        c.gets(&format!("/webhooks/besteron?transactionId={unknown}"))
            .await,
    );
    let none: i64 = sqlx::query_scalar(waiting).fetch_one(&db).await.unwrap();
    assert_eq!(none, 0);
    for _ in 0..20 {
        answers.push(
            c.gets(&format!("/webhooks/besteron?transactionId={id}"))
                .await,
        );
    }
    assert!(
        answers
            .iter()
            .all(|a| *a == (StatusCode::OK, None, String::new())),
        "{answers:?}"
    );
    let one: i64 = sqlx::query_scalar(waiting).fetch_one(&db).await.unwrap();
    assert_eq!(one, 1, "many messages about one payment are one question");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_that_ran_out_frees_the_order_and_is_asked_about_once_more(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    c.besteron_says(attempt, &id, "Timeouted", "").await;
    assert_eq!(c.page_of(&placed).await["can_retry"], true);
    assert_eq!(c.asks_at(attempt).await, Some(24));
    let other = c.saves_besteron("999", BANK).await.unwrap_err();
    assert_eq!(other.code(), "besteron_open_payments");
    c.saves_besteron("1234567890", BANK).await.unwrap();

    for repeats in ["besteron", "besteron/return"] {
        c.gets(&format!("/webhooks/{repeats}?transactionId={id}"))
            .await;
        c.bank_is_asked(attempt).await;
        assert_eq!(c.asks_at(attempt).await, Some(24), "{repeats}");
    }
    ran_out_a_day_ago(&db, &id).await;
    c.bank_is_asked(attempt).await;
    assert_eq!(
        c.asks_at(attempt).await,
        None,
        "the same word a day later is the last one"
    );
    c.saves_besteron("999", BANK).await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_after_the_payment_ran_out_pays_the_order_or_is_late(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    c.besteron_says(attempt, &id, "Timeouted", "").await;
    let paid = c.besteron_says(attempt, &id, "Completed", BANK).await;
    assert_eq!(paid, PAID, "the order still waited");

    let (placed, attempt, id) = started(&c).await;
    c.besteron_says(attempt, &id, "Timeouted", "").await;
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    c.besteron_says(attempt, &id, "Completed", BANK).await;
    assert_eq!(
        c.order(placed.id).await["order"]["exception"],
        "late_payment"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_transfer_on_its_way_that_runs_out_holds_nothing_and_is_asked_about_once_more(
    db: PgPool,
) {
    let c = shop(&db).await;
    let on_its_way = [json!("pending"), json!("authorized")];
    let to_be_paid = [json!("pending"), json!("failed")];
    for expired in [false, true] {
        let (placed, attempt, id) = started(&c).await;
        let old =
            "UPDATE payment_attempts SET created_at = now() - interval '3 days' WHERE id = $1";
        c.sql(old, attempt).await;
        for time in ["first", "again"] {
            let waits = c
                .besteron_says(attempt, &id, "WaitingForConfirmation", BANK)
                .await;
            assert_eq!(waits, on_its_way, "{time}");
            let over = c.besteron_says(attempt, &id, "Timeouted", BANK).await;
            assert_eq!(over, to_be_paid, "{time}");
            assert_eq!(c.page_of(&placed).await["can_retry"], true, "{time}");
            assert_eq!(c.asks_at(attempt).await, Some(24), "{time}");
            if time == "first" {
                ran_out_a_day_ago(&db, &id).await;
            }
        }
        let other = c.saves_besteron("999", BANK).await.unwrap_err();
        assert_eq!(other.code(), "besteron_open_payments");
        if expired {
            let past =
                "UPDATE orders SET payment_expires_at = now() - interval '1 minute' WHERE id = $1";
            c.sql(past, placed.id).await;
            assert_eq!(c.expiry_runs().await, 1);
        }

        ran_out_a_day_ago(&db, &id).await;
        let paid = c.besteron_says(attempt, &id, "Completed", BANK).await;
        let exception = c.order(placed.id).await["order"]["exception"].clone();
        if expired {
            assert_eq!(paid, ["cancelled", "paid"]);
            assert_eq!(exception, "late_payment");
        } else {
            assert_eq!((paid, exception), (PAID.map(|s| json!(s)), Value::Null));
        }
        assert_eq!(c.asks_at(attempt).await, None);
    }
    c.saves_besteron("999", BANK).await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_transfer_on_its_way_holds_the_order_and_a_busy_card_does_not(db: PgPool) {
    let c = shop(&db).await;
    for (method, status) in [(BANK, "authorized"), ("CARD", "unpaid")] {
        let (_, attempt, id) = started(&c).await;
        let waiting = c
            .besteron_says(attempt, &id, "WaitingForConfirmation", method)
            .await;
        assert_eq!(waiting, ["pending", status], "{method}");
        let paid = c.besteron_says(attempt, &id, "Completed", method).await;
        assert_eq!(paid, PAID, "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_opened_a_day_after_the_change_has_its_whole_time(db: PgPool) {
    let c = shop(&db).await;
    let placed = c.place("besteron").await;
    let attempt = last_attempt(&c.change(placed.id, c.one_more()).await);
    let old = "UPDATE payment_attempts SET created_at = now() - interval '1 day' WHERE id = $1";
    c.sql(old, attempt).await;
    assert_eq!(c.open_form(&placed, attempt).await.0, StatusCode::OK);
    let id = "SELECT provider_ref FROM payment_attempts WHERE id = $1";
    let id = sqlx::query_scalar::<_, String>(id).bind(attempt);
    let id = &id.fetch_one(&db).await.unwrap();
    *c.besteron.stays_open.lock().unwrap() = true;
    c.bank_is_asked(attempt).await;
    assert_eq!(
        c.asks_at(attempt).await,
        Some(0),
        "every 5 minutes at first"
    );
    for _ in 0..2 {
        c.besteron_says(attempt, id, "Timeouted", "").await;
        assert_eq!(c.asks_at(attempt).await, Some(24));
    }
    assert_eq!(c.besteron_says(attempt, id, "Completed", BANK).await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_word_heard_twice_before_it_is_worked_through_frees_nothing(db: PgPool) {
    let c = shop(&db).await;
    let (first, attempt, id) = started(&c).await;
    c.besteron_says(attempt, &id, "Timeouted", BANK).await;
    c.besteron_says(attempt, &id, "WaitingForConfirmation", BANK)
        .await;
    c.besteron.becomes(&id, "Completed", json!(BANK));
    for _ in 0..2 {
        c.bank_is_asked(attempt).await;
        assert_eq!(c.states(attempt).await, ["pending", "authorized"]);
        assert_eq!(c.page_of(&first).await["can_retry"], false);
    }
    c.pay.process_events().await;
    assert_eq!(c.states(attempt).await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_payment_starts_only_after_besterons_word_or_its_time(db: PgPool) {
    let c = shop(&db).await;
    *c.besteron.stays_open.lock().unwrap() = true;
    let (placed, attempt, id) = started(&c).await;
    let early = c.starts_again(&placed).await;
    assert_eq!(
        (early.0, &early.1["code"]),
        (StatusCode::CONFLICT, &json!("payment_at_bank"))
    );
    let declined = c.besteron_says(attempt, &id, "Canceled", "CARD").await;
    assert_eq!(declined, ["pending", "failed"]);
    let (status, body) = c.starts_again(&placed).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.besteron.started.lock().unwrap().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_besteron_never_ends_is_over_by_its_own_time(db: PgPool) {
    let c = shop(&db).await;
    *c.besteron.stays_open.lock().unwrap() = true;
    for (minutes, over) in [(14, false), (17, true)] {
        let (placed, attempt, id) = started(&c).await;
        let start = chrono::Utc::now() - chrono::Duration::minutes(minutes);
        c.besteron
            .change(&id, "createdAt", json!(start.to_rfc3339()));
        let mut tx = c.tx().await;
        sqlx::query("UPDATE payment_attempts SET asked_since = $2 WHERE id = $1")
            .bind(attempt)
            .bind(start)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        c.bank_is_asked(attempt).await;
        assert_eq!(c.page_of(&placed).await["can_retry"], over, "{minutes}");
        let (status, body) = c.starts_again(&placed).await;
        let expected = if over {
            StatusCode::CREATED
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(status, expected, "{minutes}: {body}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_cancel_while_somebody_pays_and_the_money_is_late(db: PgPool) {
    let c = shop(&db).await;
    *c.besteron.stays_open.lock().unwrap() = true;
    let (placed, attempt, id) = started(&c).await;
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    let after = c.besteron_says(attempt, &id, "Completed", BANK).await;
    assert_eq!(after, ["cancelled", "paid"]);
    assert_eq!(
        c.order(placed.id).await["order"]["exception"],
        "late_payment"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_market_offers_it_for_a_currency_with_a_ticked_method(db: PgPool) {
    let c = shop(&db).await;
    let url = format!("/admin/v1/markets/{}/payment-methods", c.pay.shop.cz);
    let offered = async || {
        let (_, body) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        let list = body["items"].as_array().unwrap().clone();
        let ours = list.into_iter().find(|m| m["kind"] == "besteron").unwrap();
        (
            ours["available"].clone(),
            ours["unavailable_reason"].clone(),
        )
    };
    assert_eq!(offered().await, (json!(true), Value::Null));
    c.saves_besteron("1234567890", "TATRSKBX").await.unwrap();
    assert_eq!(offered().await, (json!(false), json!("besteron_currency")));
    let off = Call::put(
        "/admin/v1/modules/besteron/enabled",
        json!({"enabled": false}),
    );
    c.pay.admin(off, &c.pay.owner).await;
    assert_eq!(offered().await, (json!(false), json!("besteron_off")));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_token_is_replaced_and_fails_no_payment(db: PgPool) {
    let c = shop(&db).await;
    started(&c).await;
    *c.besteron.token.lock().unwrap() += 1;
    let (_, attempt, id) = started(&c).await;
    assert_eq!(c.besteron_says(attempt, &id, "Completed", BANK).await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_return_the_money_by_hand_and_besteron_is_not_asked(db: PgPool) {
    let c = shop(&db).await;
    let id = c.sell("besteron").await;
    let asked = *c.besteron.unexpected_reads.lock().unwrap();
    assert!(MethodKind::Besteron.needs_iban());
    let (status, body) = c.refund(id, json!({"shipping": true, "iban": IBAN})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.refunds(id).await, [(7_900, "succeeded".into())]);
    assert_eq!(*c.besteron.unexpected_reads.lock().unwrap(), asked);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_order_gets_its_invoice(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    assert_eq!(c.besteron_says(attempt, &id, "Completed", BANK).await, PAID);
    assert_eq!(c.invoices_mailed(placed.id).await, 1);
}
