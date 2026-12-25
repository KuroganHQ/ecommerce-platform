use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::checkout::Settings;
use commerce::modules::{ModuleKind, accounts};
use commerce::payments::Payments;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::gopay_stand_in::{NOTIFY, PAYMENT_SECRET, SECRET};
use crate::order_edits::{Ctx, Placed, last_attempt};
use crate::payment_providers::{StandIn, payment};

const PAID: [&str; 2] = ["confirmed", "paid"];

fn account(client_id: &str) -> BTreeMap<String, String> {
    [
        ("goid", "8123456789"),
        ("client_id", client_id),
        ("client_secret", SECRET),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into()
}

impl Ctx {
    pub(crate) async fn has_gopay(&mut self) {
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
                gopay: Some(self.gopay.client().await),
                secrets: Some(secrets),
                ..self.pay.s.checkout.payments.clone()
            },
            packeta: None,
        });
        self.saves_gopay("1000000001").await.unwrap();
        let mut tx = self.tx().await;
        let on = "INSERT INTO enabled_carriers (tenant_id, carrier)
                  SELECT tenant_id, carrier FROM carrier_accounts";
        sqlx::query(on).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn saves_gopay(&self, client_id: &str) -> Result<(), platform::Error> {
        let mut tx = self.tx().await;
        let (carriers, kind) = (self.pay.s.carriers.as_ref().unwrap(), ModuleKind::Gopay);
        let account = account(client_id);
        accounts::configure(&mut tx, carriers, "t", kind, None, account).await?;
        tx.commit().await?;
        let (db, payments) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        accounts::check(db, carriers, payments, self.pay.shop.tenant, kind).await?;
        Ok(())
    }

    async fn gopay_says(&self, attempt: Uuid, id: &str, state: &str) -> [Value; 2] {
        self.gopay.becomes(id, state);
        self.bank_is_asked(attempt).await;
        self.pay.process_events().await;
        self.gopay_order(attempt).await
    }

    async fn gopay_order(&self, attempt: Uuid) -> [Value; 2] {
        let mut tx = self.tx().await;
        let order = "SELECT order_id FROM payment_attempts WHERE id = $1";
        let order = sqlx::query_scalar::<_, Uuid>(order).bind(attempt);
        let order = order.fetch_one(&mut *tx).await.unwrap();
        let order = self.order(order).await["order"].clone();
        [order["status"].clone(), order["payment"]["status"].clone()]
    }

    async fn gopay_page(&self, placed: &Placed) -> Value {
        let call = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
        self.pay.sf(call).await.1["payment"].clone()
    }

    async fn gopay_sends(&self, query: &str) -> (StatusCode, Option<String>, String) {
        let url = format!("/webhooks/gopay{query}");
        let (status, body, res) = Call::get(&url).send_text(&self.pay.s).await;
        let to = res.headers().get("location");
        (status, to.map(|to| to.to_str().unwrap().to_owned()), body)
    }

    async fn questions_queued(&self, db: &PgPool) -> i64 {
        let jobs = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.ask'";
        sqlx::query_scalar(jobs).fetch_one(db).await.unwrap()
    }
}

async fn shop(db: &PgPool) -> Ctx {
    StandIn::Gopay.shop(db, "gopay").await
}

pub(crate) async fn started(c: &Ctx) -> (Placed, Uuid, String) {
    let placed = c.place("gopay").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    (placed, last_attempt(&order), id)
}

const BEGAN: &str =
    "UPDATE payment_attempts SET asked_since = now() - make_interval(mins => $2) WHERE id = $1";
const CHOSE: &str =
    "UPDATE payment_attempts SET chosen_at = now() - make_interval(mins => $2) WHERE id = $1";

async fn minutes_ago(c: &Ctx, what: &'static str, attempt: Uuid, minutes: i32) {
    let mut tx = c.tx().await;
    let moved = sqlx::query(what).bind(attempt).bind(minutes);
    moved.execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

const DEADLINE: &str = "UPDATE orders SET payment_expires_at = now() - interval '1 minute',
    expiry_next_at = NULL WHERE id = $1";

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_pays_on_gopays_page_and_comes_back_to_the_shop(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let order = c.order(placed.id).await;
    let number = order["order"]["number"].to_string();
    let sent = c.gopay.started.lock().unwrap()[0].clone();
    assert_eq!(
        sent,
        json!({
            "amount": 20_800,
            "currency": "CZK",
            "order_number": number.trim_matches('"'),
            "customer": {"email": order["order"]["email"]},
            "callback": {"return_url": format!("{NOTIFY}/return"), "notification_url": NOTIFY},
        }),
        "nothing else about the customer"
    );
    let link = &payment(&order)["provider_ref"];
    assert_eq!(link, &json!(id));

    let (status, to, _) = c.gopay_sends(&format!("/return?id={id}")).await;
    let to = to.unwrap();
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(to.starts_with("http://checkout.gopay.localhost"), "{to}");
    let page = format!("/payment-return?paymentId={id}");
    assert!(to.ends_with(&page), "{to}");
    let unpaid = c.gopay_page(&placed).await["status"].clone();
    assert_eq!(unpaid, "unpaid", "coming back proves nothing");

    assert_eq!(c.gopay_says(attempt, &id, "PAID").await, PAID);
    assert_eq!(c.invoices_mailed(placed.id).await, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_link_of_gopay_opens_again_also_while_a_qr_code_is_out(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    for minutes in [5, 600] {
        minutes_ago(&c, BEGAN, attempt, minutes).await;
        let order = c.order(placed.id).await;
        c.gopay
            .expects_the_question_of_an_opened_link(payment(&order));
        let (status, body) = c.open_form(&placed, attempt).await;
        assert_eq!(status, StatusCode::OK, "{minutes}: {body}");
        let link = format!("https://gate.test/gw/{id}#paymentId={id}");
        assert_eq!(body["action"]["url"], link, "{minutes}");
    }
    assert_eq!(c.gopay.started.lock().unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_right_amount_in_the_right_currency_pays_at_gopay(db: PgPool) {
    let c = shop(&db).await;
    for (field, wrong) in [("amount", json!(20_799)), ("currency", json!("EUR"))] {
        let (_, attempt, id) = started(&c).await;
        c.gopay.change(&id, field, wrong);
        let after = c.gopay_says(attempt, &id, "PAID").await;
        assert_eq!(after, ["pending", "unpaid"], "{field}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_of_gopay_only_makes_us_ask_and_tells_nothing(db: PgPool) {
    let c = shop(&db).await;
    let (_, _, id) = started(&c).await;
    let mut answers = Vec::new();
    for query in ["", "?id=", "?id=x", "?id=3999999999", "?id=1%27--"] {
        answers.push(c.gopay_sends(query).await);
    }
    assert_eq!(c.questions_queued(&db).await, 0);
    for _ in 0..20 {
        answers.push(c.gopay_sends(&format!("?id={id}")).await);
    }
    let silent = (StatusCode::OK, None, String::new());
    assert!(answers.iter().all(|a| *a == silent), "{answers:?}");
    let one = c.questions_queued(&db).await;
    assert_eq!(one, 1, "many messages about one payment are one question");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_deadline_asks_gopay_and_never_ends_a_payment(db: PgPool) {
    let c = shop(&db).await;
    *c.gopay.stays_open.lock().unwrap() = true;
    for minutes in [30, 90] {
        let (placed, attempt, id) = started(&c).await;
        minutes_ago(&c, BEGAN, attempt, minutes).await;
        c.sql(DEADLINE, placed.id).await;
        assert_eq!(c.expiry_runs().await, 0, "{minutes}: a QR code may be out");
        assert_eq!(c.gopay_order(attempt).await, ["pending", "unpaid"]);

        let last_call = "UPDATE orders SET payment_expires_at = now() - interval '25 hours',
                         expiry_next_at = NULL WHERE id = $1";
        c.sql(last_call, placed.id).await;
        assert_eq!(c.expiry_runs().await, 1, "{minutes}");
        assert_eq!(c.gopay.state(&id), "CREATED");
        let late = c.gopay_says(attempt, &id, "PAID").await;
        assert_eq!(late, ["cancelled", "paid"], "{minutes}");
        let exception = c.order(placed.id).await["order"]["exception"].clone();
        assert_eq!(exception, "late_payment", "{minutes}");
    }
    assert_eq!(*c.gopay.deletes.lock().unwrap(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_gopay_lets_run_out_closes_the_order_at_its_deadline(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, _) = started(&c).await;
    c.sql(DEADLINE, placed.id).await;
    assert_eq!(c.expiry_runs().await, 1);
    assert_eq!(c.gopay_order(attempt).await[0], "cancelled");
    assert_eq!(*c.gopay.deletes.lock().unwrap(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_end_an_untouched_payment_but_none_with_a_qr_code_out(db: PgPool) {
    let c = shop(&db).await;
    *c.gopay.stays_open.lock().unwrap() = true;
    for (minutes, begun, ends) in [
        (30, "CREATED", true),
        (90, "CREATED", false),
        (30, "PAYMENT_METHOD_CHOSEN", false),
    ] {
        let (placed, attempt, id) = started(&c).await;
        minutes_ago(&c, BEGAN, attempt, minutes).await;
        c.gopay.becomes(&id, begun);
        assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
        let state = c.gopay.state(&id);
        assert_eq!(state == "CANCELED", ends, "{minutes} {begun}");

        c.gopay.becomes(&id, "PAID");
        c.gopay_sends(&format!("?id={id}")).await;
        c.bank_is_asked(attempt).await;
        c.pay.process_events().await;
        let order = c.order(placed.id).await["order"].clone();
        assert_eq!(
            (&order["status"], &order["exception"]),
            (&json!("cancelled"), &json!("late_payment")),
            "{minutes} {begun}: money that still comes is seen"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_a_final_payment_is_one_question_and_no_more(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    assert_eq!(c.gopay_says(attempt, &id, "PAID").await, PAID);
    let asked = *c.gopay.unexpected_reads.lock().unwrap();
    let long_ago = "UPDATE payment_attempts SET asked_at = now() - interval '1 day' WHERE id = $1";
    c.sql(long_ago, attempt).await;
    c.gopay_sends(&format!("?id={id}")).await;
    for _ in 0..2 {
        c.bank_is_asked(attempt).await;
    }
    assert_eq!(*c.gopay.unexpected_reads.lock().unwrap(), asked + 1);
    c.saves_gopay("999").await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn paying_for_longer_than_a_card_takes_is_money_on_its_way(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    minutes_ago(&c, BEGAN, attempt, 55).await;
    let busy = c.gopay_says(attempt, &id, "PAYMENT_METHOD_CHOSEN").await;
    assert_eq!(busy, ["pending", "unpaid"], "a card begun late");
    minutes_ago(&c, CHOSE, attempt, 59).await;
    let busy = c.gopay_says(attempt, &id, "PAYMENT_METHOD_CHOSEN").await;
    assert_eq!(busy, ["pending", "unpaid"]);
    minutes_ago(&c, CHOSE, attempt, 61).await;
    let on_its_way = c.gopay_says(attempt, &id, "PAYMENT_METHOD_CHOSEN").await;
    assert_eq!(on_its_way, ["pending", "authorized"]);
    let again = c.starts_again(&placed).await;
    assert_eq!(
        (again.0, &again.1["code"]),
        (StatusCode::CONFLICT, &json!("payment_at_bank"))
    );
    let long_after =
        "UPDATE orders SET payment_expires_at = now() - interval '2 days' WHERE id = $1";
    c.sql(long_after, placed.id).await;
    assert_eq!(c.expiry_runs().await, 0, "goods are held for 7 days");
    assert_eq!(c.gopay_says(attempt, &id, "PAID").await, PAID);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_declined_or_abandoned_payment_makes_room_for_another(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let declined = c.gopay_says(attempt, &id, "CANCELED").await;
    assert_eq!(declined, ["pending", "failed"]);
    let (status, body) = c.starts_again(&placed).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let attempt = last_attempt(&c.order(placed.id).await);
    let second = payment(&c.order(placed.id).await)["provider_ref"].clone();
    let second = second.as_str().unwrap();
    c.gopay_says(attempt, second, "PAYMENT_METHOD_CHOSEN").await;
    assert_eq!(c.starts_again(&placed).await.0, StatusCode::CONFLICT);
    minutes_ago(&c, CHOSE, attempt, 16).await;
    let (status, body) = c.starts_again(&placed).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(c.gopay.started.lock().unwrap().len(), 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_account_of_gopay_stays_while_a_payment_is_open(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    let other = c.saves_gopay("999").await.unwrap_err();
    assert_eq!(other.code(), "gopay_open_payments");
    c.saves_gopay("1000000001").await.unwrap();
    let gone = Call::delete("/admin/v1/modules/gopay/account");
    let (status, body) = c.pay.admin(gone, &c.pay.owner).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("gopay_open_payments"))
    );
    c.gopay_says(attempt, &id, "PAID").await;
    c.saves_gopay("999").await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_market_offers_gopay_while_it_is_on_and_takes_the_currency(db: PgPool) {
    let c = shop(&db).await;
    let url = format!("/admin/v1/markets/{}/payment-methods", c.pay.shop.cz);
    let offered = async || {
        let (_, body) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        let list = body["items"].as_array().unwrap().clone();
        let ours = list.into_iter().find(|m| m["kind"] == "gopay").unwrap();
        ours["unavailable_reason"].clone()
    };
    assert_eq!(offered().await, Value::Null);
    let off = json!({"enabled": false});
    let off = Call::put("/admin/v1/modules/gopay/enabled", off);
    c.pay.admin(off, &c.pay.owner).await;
    assert_eq!(offered().await, "gopay_off");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_token_replaces_an_old_one_and_no_secret_is_kept(db: PgPool) {
    let c = shop(&db).await;
    started(&c).await;
    *c.gopay.token.lock().unwrap() += 1;
    let (_, attempt, id) = started(&c).await;
    assert_eq!(c.gopay_says(attempt, &id, "PAID").await, PAID);
    let kept = "SELECT coalesce(string_agg(a::text, ' '), '') FROM payment_attempts a";
    let events = "SELECT coalesce(string_agg(e::text, ' '), '') FROM platform.provider_events e";
    for sql in [kept, events] {
        let all: String = sqlx::query_scalar(sql).fetch_one(&db).await.unwrap();
        assert!(all.contains(&id));
        assert!(!all.contains(PAYMENT_SECRET), "{all}");
        assert!(!all.contains(SECRET), "{all}");
    }
}
