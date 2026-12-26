use std::collections::BTreeMap;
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
use crate::order_edits::{Ctx, Placed, Trouble, last_attempt};
use crate::payment_providers::{StandIn, payment};
use crate::tatrapay_stand_in::PAYING;

fn account(client_id: &str) -> BTreeMap<String, String> {
    [("client_id", client_id), ("client_secret", "good")]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into()
}

impl Ctx {
    pub(crate) async fn has_tatrapay(&mut self) {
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
        let mut tx = self.tx().await;
        let kind = ModuleKind::Tatrapay;
        accounts::configure(&mut tx, &carriers, "t", kind, None, account("l7demo"))
            .await
            .unwrap();
        for sql in [
            "UPDATE carrier_accounts SET check_result = 'passed', checked_at = now(),
                 check_banks = '{Tatra banka,VÚB banka}'",
            "INSERT INTO enabled_carriers (tenant_id, carrier)
             SELECT tenant_id, carrier FROM carrier_accounts",
            "INSERT INTO platform.exchange_rates (currency, fixing_date, amount, rate_milli)
             VALUES ('EUR', (now() AT TIME ZONE 'Europe/Prague')::date, 1, 25000)
             ON CONFLICT DO NOTHING",
            "UPDATE bank_accounts SET currency = 'EUR'",
            "UPDATE markets SET price_list_id = NULL WHERE code = 'cz'",
            "UPDATE price_lists SET currency = 'EUR' WHERE code = 'czk'",
            "UPDATE markets SET currency = 'EUR', price_list_id =
                 (SELECT id FROM price_lists WHERE code = 'czk') WHERE code = 'cz'",
        ] {
            sqlx::query(sql).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        self.pay.s.carriers = Some(carriers);
        self.pay.s.checkout = Arc::new(Settings {
            payments: Payments {
                tatrapay: Some(self.tatra.client().await),
                secrets: Some(secrets),
                ..self.pay.s.checkout.payments.clone()
            },
            packeta: None,
        });
    }

    pub(crate) async fn bank_is_asked(&self, attempt: Uuid) {
        let due = "UPDATE payment_attempts SET ask_at = now() WHERE id = $1 AND ask_at IS NOT NULL";
        self.sql(due, attempt).await;
        let (db, cfg) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        questions::ask_now(db, cfg, self.pay.shop.tenant, attempt)
            .await
            .unwrap();
    }

    pub(crate) async fn bank_says(
        &self,
        attempt: Uuid,
        id: &str,
        answer: (&str, &str),
    ) -> [Value; 2] {
        self.tatra.becomes(id, answer);
        self.bank_is_asked(attempt).await;
        self.pay.process_events().await;
        let order: Uuid = {
            let mut tx = self.tx().await;
            payments::attempt(&mut tx, attempt).await.unwrap().order_id
        };
        let order = self.order(order).await["order"].clone();
        [order["status"].clone(), order["payment"]["status"].clone()]
    }

    async fn payment_page(&self, placed: &Placed) -> Value {
        let call = Call::get(&placed.page).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = self.pay.sf(call).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["payment"].clone()
    }

    async fn pays_again(&self, placed: &Placed) -> (StatusCode, Value) {
        let url = format!("{}/payment-attempts", placed.page);
        let call = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = self.pay.sf(call).await;
        (status, body)
    }

    async fn returns_with(&self, payment: &str) -> (StatusCode, Option<String>, String) {
        let url = format!("/webhooks/tatrapay/return?{payment}");
        let (status, body, res) = Call::get(&url).send_text(&self.pay.s).await;
        let to = res.headers().get("location");
        let to = to.map(|to| to.to_str().unwrap().to_owned());
        assert_eq!(res.headers()["cache-control"], "no-store");
        (status, to, body)
    }

    pub(crate) async fn expiry_runs(&self) -> usize {
        let (db, cfg) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        payments::expire_due(db, cfg, &PublicUrls::default(), 100)
            .await
            .unwrap()
    }
}

async fn shop(db: &PgPool) -> Ctx {
    StandIn::Tatrapay.shop(db, "tatrapay").await
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_checkout_names_the_banks_of_the_contract(db: PgPool) {
    let c = shop(&db).await;
    let cart = c.pay.sf(Call::post("/storefront/v1/cart", json!({}))).await;
    let token = cart.2.headers()["x-cart-token"]
        .to_str()
        .unwrap()
        .to_owned();
    let line = json!({"variant_id": c.pay.shop.variants[0], "quantity": 1});
    let line = Call::post("/storefront/v1/cart/lines", line);
    c.pay.sf(line.header("x-cart-token", token.clone())).await;
    let leave = Call::post("/storefront/v1/cart/handoff", json!({}));
    let (_, handed, _) = c.pay.sf(leave.header("x-cart-token", token)).await;
    let take = json!({"token": handed["token"]});
    let take = Call::post("/storefront/v1/checkout/handoff", take);
    let (_, taken, _) = c.pay.sf(take).await;
    let token = taken["cart_token"].as_str().unwrap().to_owned();
    let look = Call::get("/storefront/v1/checkout").header("x-cart-token", token);
    let (status, view, _) = c.pay.sf(look).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let offered = view["payment_methods"].as_array().unwrap();
    let ours = offered.iter().find(|p| p["kind"] == "tatrapay").unwrap();
    assert_eq!(ours["name"], "TatraPay");
    assert_eq!(ours["ways"], "Tatra banka, VÚB banka");
}

async fn questions_waiting(db: &PgPool) -> i64 {
    let sql = "SELECT count(*) FROM queue.jobs WHERE kind = 'payments.ask'";
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

pub(crate) async fn started(c: &Ctx) -> (Placed, Uuid, String) {
    let placed = c.place("tatrapay").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    (placed, last_attempt(&order), id)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_pays_at_the_bank_and_comes_back_to_the_shop(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let order = c.order(placed.id).await;
    let sent = c.tatra.started.lock().unwrap()[0].clone();
    let base = &sent["basePayment"];
    assert_eq!(
        base["instructedAmount"],
        json!({"amountValue": 208.0, "currency": "EUR"})
    );
    assert_eq!(base["endToEnd"]["variableSymbol"], order["order"]["number"]);
    assert_eq!(
        (&sent["bankTransfer"], &sent["language"]),
        (&json!({}), &json!("cz"))
    );
    assert!(
        !sent.to_string().contains('@'),
        "the bank gets no e-mail: {sent}"
    );

    let (status, to, _) = c
        .returns_with(&format!("paymentId={id}&paymentMethod=X"))
        .await;
    let back = to.unwrap();
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(
        back.ends_with(&format!("/payment-return?paymentId={id}")),
        "{back}"
    );
    assert!(
        back.starts_with("http://checkout.tatrapay.localhost"),
        "{back}"
    );
    assert!(!back.contains(&placed.page.replace("/storefront/v1/orders/", "/o/")));
    assert_eq!(
        c.payment_page(&placed).await["status"],
        "unpaid",
        "coming back proves nothing"
    );
    assert_eq!(questions_waiting(&db).await, 1);
    c.returns_with(&format!("paymentId={id}")).await;

    let paid = c.bank_says(attempt, &id, ("AUTH_DONE", "ACCC")).await;
    assert_eq!(paid, [json!("confirmed"), json!("paid")]);
    let asked = *c.tatra.unexpected_reads.lock().unwrap();
    c.bank_is_asked(attempt).await;
    assert_eq!(
        *c.tatra.unexpected_reads.lock().unwrap(),
        asked,
        "the answer was final"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn whatever_is_not_a_payment_of_ours_gets_the_same_plain_page(db: PgPool) {
    let c = shop(&db).await;
    started(&c).await;
    let nobodys = c
        .returns_with(&format!("paymentId={}", Uuid::new_v4()))
        .await;
    assert_eq!((nobodys.0, &nobodys.1), (StatusCode::OK, &None));
    for other in [
        "",
        "paymentId=",
        "paymentId=x",
        "paymentId=https://evil.test/",
        "error=FAILED",
    ] {
        assert_eq!(c.returns_with(other).await, nobodys, "{other}");
    }
    assert_eq!(questions_waiting(&db).await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn coming_back_again_and_again_asks_the_bank_once(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    c.returns_with(&format!("paymentId={id}")).await;
    c.bank_is_asked(attempt).await;
    let after = questions_waiting(&db).await;
    for _ in 0..3 {
        c.returns_with(&format!("paymentId={id}")).await;
    }
    assert_eq!(
        questions_waiting(&db).await,
        after,
        "asked less than 20 seconds ago"
    );
    let soon = "SELECT ask_at - asked_at <= interval '20 seconds' FROM payment_attempts";
    let soon: bool = sqlx::query_scalar(soon).fetch_one(&db).await.unwrap();
    assert!(soon, "but asked as soon as the 20 seconds are over");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_leads_to_the_bank_only_while_nothing_is_chosen(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let (status, again) = c.open_form(&placed, attempt).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert!(again["action"]["url"].as_str().unwrap().contains(&id));
    assert_eq!(c.payment_page(&placed).await["at_bank"], Value::Null);

    c.tatra.becomes(&id, PAYING);
    let (status, used) = c.open_form(&placed, attempt).await;
    assert_eq!(
        (status, &used["code"]),
        (StatusCode::CONFLICT, &json!("payment_at_bank"))
    );
    let page = c.payment_page(&placed).await;
    assert_eq!(page["at_bank"]["accepted"], false);
    assert!(page["at_bank"]["again_from"].is_string(), "{page}");
    assert_eq!(page["can_retry"], false, "not in the first 15 minutes");

    let state = c
        .bank_says(attempt, &id, ("PAY_METHOD_SELECTED", "PDNG"))
        .await;
    assert_eq!(state, [json!("pending"), json!("authorized")]);
    let page = c.payment_page(&placed).await;
    assert_eq!(
        (&page["at_bank"]["accepted"], &page["at_bank"]["again_from"]),
        (&json!(true), &Value::Null)
    );
    let state = c.bank_says(attempt, &id, ("AUTH_DONE", "RJCT")).await;
    assert_eq!(state, [json!("pending"), json!("failed")]);
    assert_eq!(c.payment_page(&placed).await["can_retry"], true);
}

const LEFT: &str = "UPDATE payment_attempts SET chosen_at = now() - interval '16 minutes'
     WHERE order_id = $1 AND chosen_at IS NOT NULL";

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_who_left_the_bank_pays_anew_after_15_minutes(db: PgPool) {
    let c = shop(&db).await;
    let (placed, first, first_id) = started(&c).await;
    let early = c.pays_again(&placed).await;
    assert_eq!(
        (early.0, &early.1["code"]),
        (StatusCode::CONFLICT, &json!("payment_at_bank"))
    );
    c.bank_says(first, &first_id, PAYING).await;
    c.sql(LEFT, placed.id).await;
    assert_eq!(c.payment_page(&placed).await["can_retry"], true);

    c.tatra.becomes(&first_id, ("PAY_METHOD_SELECTED", "ACWP"));
    let stopped = c.pays_again(&placed).await;
    assert_eq!(
        (stopped.0, &stopped.1["code"]),
        (StatusCode::CONFLICT, &json!("payment_at_bank"))
    );
    assert_eq!(
        c.tatra.started.lock().unwrap().len(),
        1,
        "the bank has the money by now"
    );
    let page = c.payment_page(&placed).await;
    assert_eq!(
        (&page["can_retry"], &page["at_bank"]["accepted"]),
        (&json!(false), &json!(true))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn of_two_payments_the_first_to_arrive_pays_and_the_other_is_a_duplicate(db: PgPool) {
    for first_arrives_first in [true, false] {
        let name = if first_arrives_first { "one" } else { "two" };
        let mut c = crate::order_edits::setup_shop(db.clone(), name, &format!("acct_{name}")).await;
        c.has_tatrapay().await;
        c.offers("tatrapay", true).await;
        let (placed, first, first_id) = started(&c).await;
        c.bank_says(first, &first_id, PAYING).await;
        c.sql(LEFT, placed.id).await;
        let (status, again) = c.pays_again(&placed).await;
        assert_eq!(status, StatusCode::CREATED, "{again}");
        let order = c.order(placed.id).await;
        let second = last_attempt(&order);
        let second_id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
        assert_ne!(first_id, second_id);
        let mut arrive = [(first, first_id), (second, second_id)];
        if !first_arrives_first {
            arrive.reverse();
        }
        let [(a, a_id), (b, b_id)] = arrive;
        let paid = c.bank_says(a, &a_id, ("AUTH_DONE", "ACCC")).await;
        assert_eq!(paid, [json!("confirmed"), json!("paid")], "{name}");
        assert_eq!(c.order(placed.id).await["order"]["exception"], Value::Null);
        c.bank_says(b, &b_id, ("AUTH_DONE", "ACSC")).await;
        let order = c.order(placed.id).await["order"].clone();
        assert_eq!(order["exception"], "duplicate_payment", "{name}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_on_its_way_holds_the_order_for_7_days_from_when_we_first_saw_it(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    let two_days_late =
        "UPDATE orders SET payment_expires_at = now() - interval '2 days' WHERE id = $1";
    c.bank_says(attempt, &id, ("PAY_METHOD_SELECTED", "PDNG"))
        .await;
    c.sql(two_days_late, placed.id).await;
    assert_eq!(
        c.expiry_runs().await,
        0,
        "24 hours are over, the money is on its way"
    );
    let until = c.payment_page(&placed).await["checking_until"].clone();
    c.bank_says(attempt, &id, ("AUTH_DONE", "ACSP")).await;
    assert_eq!(
        c.payment_page(&placed).await["checking_until"],
        until,
        "the next status starts nothing"
    );

    let a_week_ago = "UPDATE payment_attempts SET authorized_at = now() - interval '8 days'
         WHERE order_id = $1";
    c.sql(a_week_ago, placed.id).await;
    c.sql(
        "UPDATE orders SET expiry_next_at = NULL WHERE id = $1",
        placed.id,
    )
    .await;
    assert_eq!(c.expiry_runs().await, 1);
    assert_eq!(c.order(placed.id).await["order"]["status"], "cancelled");

    let late = c.bank_says(attempt, &id, ("AUTH_DONE", "ACCC")).await;
    assert_eq!(late[0], "cancelled");
    let order = c.order(placed.id).await["order"].clone();
    assert_eq!(
        order["exception"], "late_payment",
        "staff see money that came too late"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_frees_the_order_at_once_and_a_chosen_bank_holds_it_24_hours(db: PgPool) {
    let c = shop(&db).await;
    let (refused, attempt, id) = started(&c).await;
    c.bank_says(attempt, &id, ("PAY_METHOD_SELECTED", "PDNG"))
        .await;
    let late = "UPDATE orders SET payment_expires_at = now() - interval '1 hour' WHERE id = $1";
    c.sql(late, refused.id).await;
    c.bank_says(attempt, &id, ("AUTH_DONE", "RJCT")).await;
    assert_eq!(c.expiry_runs().await, 1);

    let (chosen, attempt, id) = started(&c).await;
    c.bank_says(attempt, &id, PAYING).await;
    c.sql(late, chosen.id).await;
    assert_eq!(c.expiry_runs().await, 0);
    let later = "UPDATE orders SET payment_expires_at = now() - interval '25 hours',
         expiry_next_at = NULL WHERE id = $1";
    c.sql(later, chosen.id).await;
    assert_eq!(c.expiry_runs().await, 1);
    assert!(
        c.tatra.cancels.lock().unwrap().is_empty(),
        "the bank cancels neither"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_token_is_replaced_and_fails_no_payment(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    *c.tatra.token.lock().unwrap() += 1;
    let paid = c.bank_says(attempt, &id, ("AUTH_DONE", "ACCC")).await;
    assert_eq!(paid, [json!("confirmed"), json!("paid")]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_account_stays_while_somebody_pays(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, id) = started(&c).await;
    let put = |client: &str, secret: &str| {
        let settings = json!({"client_id": client, "client_secret": secret});
        json!({ "settings": settings })
    };
    let path = "/admin/v1/modules/tatrapay/account";
    let paying = (StatusCode::CONFLICT, json!("tatrapay_open_payments"));
    let (status, body) = c
        .pay
        .admin(Call::put(path, put("other", "x")), &c.pay.owner)
        .await;
    assert_eq!((status, body["code"].clone()), paying);
    let (status, body) = c.pay.admin(Call::delete(path), &c.pay.owner).await;
    assert_eq!((status, body["code"].clone()), paying);
    let (status, body) = c
        .pay
        .admin(Call::put(path, put("l7demo", "new")), &c.pay.owner)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a new secret for the same client: {body}"
    );
    assert_eq!(body["return_url"], crate::tatrapay_stand_in::RETURN);
    c.bank_says(attempt, &id, ("AUTH_DONE", "ACCC")).await;
    let (status, body) = c.pay.admin(Call::delete(path), &c.pay.owner).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn it_is_offered_for_euros_only_and_while_it_is_on(db: PgPool) {
    let c = shop(&db).await;
    let url = format!("/admin/v1/markets/{}/payment-methods", c.pay.shop.cz);
    let reason = async || {
        let (status, body) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let methods = body["items"].as_array().unwrap().clone();
        let ours = methods.into_iter().find(|m| m["kind"] == "tatrapay");
        ours.unwrap()["unavailable_reason"].clone()
    };
    assert_eq!(reason().await, Value::Null);
    for (sql, why) in [
        (
            "UPDATE markets SET currency = 'CZK', price_list_id = NULL WHERE id = $1",
            "tatrapay_currency",
        ),
        (
            "DELETE FROM enabled_carriers WHERE $1::uuid IS NOT NULL",
            "tatrapay_off",
        ),
    ] {
        c.sql(sql, c.pay.shop.cz).await;
        assert_eq!(reason().await, why);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_account_stays_until_the_bank_has_said_its_last_word(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    c.bank_says(attempt, &id, PAYING).await;
    let given_up =
        "UPDATE orders SET payment_expires_at = now() - interval '25 hours' WHERE id = $1";
    c.sql(given_up, placed.id).await;
    assert_eq!(c.expiry_runs().await, 1);
    let account = || Call::delete("/admin/v1/modules/tatrapay/account");
    let (status, body) = c.pay.admin(account(), &c.pay.owner).await;
    let on_its_way = (StatusCode::CONFLICT, &json!("tatrapay_open_payments"));
    assert_eq!((status, &body["code"]), on_its_way);

    c.bank_says(attempt, &id, ("AUTH_DONE", "ACCC")).await;
    let order = c.order(placed.id).await["order"].clone();
    assert_eq!(order["exception"], "late_payment", "{order}");
    let (status, body) = c.pay.admin(account(), &c.pay.owner).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cancelled_payment_frees_the_account_at_once(db: PgPool) {
    let c = shop(&db).await;
    let (placed, _, id) = started(&c).await;
    assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
    assert_eq!(c.tatra.authorisation(&id), "CANCELLED_BY_TPP");
    let account = Call::delete("/admin/v1/modules/tatrapay/account");
    let (status, body) = c.pay.admin(account, &c.pay.owner).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_return_address_keeps_nothing_of_invented_payments_and_one_question_of_a_real_one(
    db: PgPool,
) {
    let c = shop(&db).await;
    let (_, _, real) = started(&c).await;
    let kept = async || {
        let sql = "SELECT (SELECT count(*) FROM platform.provider_events)
                        + (SELECT count(*) FROM queue.jobs)";
        sqlx::query_scalar::<_, i64>(sql).fetch_one(&db).await
    };
    let before = kept().await.unwrap();
    for _ in 0..100 {
        let invented = format!("paymentId={}", Uuid::new_v4());
        assert_eq!(c.returns_with(&invented).await.1, None);
    }
    assert_eq!(kept().await.unwrap(), before);
    for _ in 0..100 {
        c.returns_with(&format!("paymentId={real}")).await;
    }
    assert_eq!(kept().await.unwrap(), before + 1);
    assert_eq!(*c.tatra.unexpected_reads.lock().unwrap(), 0);
}

const ACCEPTED: (&str, &str) = ("AUTH_DONE", "ACSP");
const REFUSED: (&str, &str) = ("AUTH_DONE", "RJCT");

impl Ctx {
    async fn paid_anew_after_leaving(&self) -> (Placed, [(Uuid, String); 2]) {
        let (placed, first, first_id) = started(self).await;
        self.bank_says(first, &first_id, PAYING).await;
        self.sql(LEFT, placed.id).await;
        assert_eq!(self.pays_again(&placed).await.0, StatusCode::CREATED);
        let order = self.order(placed.id).await;
        let second_id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
        let second = (last_attempt(&order), second_id);
        (placed, [(first, first_id), second])
    }

    async fn deadline_was(&self, ago: &str, placed: &Placed) {
        let mut tx = self.tx().await;
        sqlx::query(
            "UPDATE orders SET payment_expires_at = now() - $2::text::interval,
                 expiry_next_at = NULL WHERE id = $1",
        )
        .bind(placed.id)
        .bind(ago)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_of_a_payment_we_gave_up_holds_the_order_too(db: PgPool) {
    let c = shop(&db).await;
    for second_is_refused_first in [true, false] {
        let (placed, [(first, first_id), (second, second_id)]) = c.paid_anew_after_leaving().await;
        if second_is_refused_first {
            c.bank_says(second, &second_id, REFUSED).await;
            assert_eq!(c.payment_page(&placed).await["can_retry"], true);
        }
        c.bank_says(first, &first_id, ACCEPTED).await;
        assert_eq!(c.payment_page(&placed).await["at_bank"]["accepted"], true);
        if !second_is_refused_first {
            c.bank_says(second, &second_id, REFUSED).await;
        }
        let page = c.payment_page(&placed).await;
        assert_eq!(
            [
                &page["status"],
                &page["at_bank"]["accepted"],
                &page["can_retry"]
            ],
            [&json!("authorized"), &json!(true), &json!(false)],
            "{second_is_refused_first}: {page}"
        );
        let again = c.pays_again(&placed).await;
        assert_eq!(
            (again.0, &again.1["code"]),
            (StatusCode::CONFLICT, &json!("payment_at_bank"))
        );
        c.deadline_was("25 hours", &placed).await;
        assert_eq!(c.expiry_runs().await, 0);
        let paid = c.bank_says(first, &first_id, ("AUTH_DONE", "ACCC")).await;
        assert_eq!(paid, [json!("confirmed"), json!("paid")]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_order_is_payable_again_once_the_bank_refuses_its_last_money(db: PgPool) {
    let c = shop(&db).await;
    let (placed, [(first, first_id), (second, second_id)]) = c.paid_anew_after_leaving().await;
    c.bank_says(second, &second_id, REFUSED).await;
    c.bank_says(first, &first_id, ACCEPTED).await;
    let refused = c.bank_says(first, &first_id, REFUSED).await;
    assert_eq!(refused, [json!("pending"), json!("failed")]);
    let page = c.payment_page(&placed).await;
    assert_eq!(
        [&page["at_bank"], &page["can_retry"]],
        [&Value::Null, &json!(true)]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_expiry_remembers_that_the_bank_accepted_and_does_not_ask_again(db: PgPool) {
    let c = shop(&db).await;
    let (placed, attempt, id) = started(&c).await;
    c.bank_says(attempt, &id, PAYING).await;
    c.deadline_was("23 hours 57 minutes", &placed).await;
    c.tatra.becomes(&id, ACCEPTED);
    assert_eq!(c.expiry_runs().await, 0);
    let page = c.payment_page(&placed).await;
    assert_eq!(page["at_bank"]["accepted"], true, "{page}");

    let asked = *c.tatra.unexpected_reads.lock().unwrap();
    for ago in ["24 hours 2 minutes", "2 days", "6 days"] {
        c.deadline_was(ago, &placed).await;
        assert_eq!(c.expiry_runs().await, 0, "{ago}");
    }
    assert_eq!(*c.tatra.unexpected_reads.lock().unwrap(), asked);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_after_staff_cancelled_is_the_last_word_and_money_is_late(db: PgPool) {
    let c = shop(&db).await;
    for (says, status, exception) in [
        (REFUSED, "failed", Value::Null),
        (("AUTH_DONE", "ACCC"), "paid", json!("late_payment")),
    ] {
        let (placed, attempt, id) = started(&c).await;
        c.bank_says(attempt, &id, ACCEPTED).await;
        assert_eq!(c.cancel(placed.id).await.0, StatusCode::OK);
        assert_eq!(c.payment_page(&placed).await["at_bank"], Value::Null);
        let after = c.bank_says(attempt, &id, says).await;
        assert_eq!(after, [json!("cancelled"), json!(status)]);
        assert_eq!(c.order(placed.id).await["order"]["exception"], exception);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_open_payment_can_be_continued_after_the_bank_refuses_an_older_one(db: PgPool) {
    let c = shop(&db).await;
    let (placed, [(first, first_id), (second, second_id)]) = c.paid_anew_after_leaving().await;
    c.bank_says(first, &first_id, ACCEPTED).await;
    let refused = c.bank_says(first, &first_id, REFUSED).await;
    assert_eq!(refused, [json!("pending"), json!("unpaid")]);
    let page = c.payment_page(&placed).await;
    assert_eq!(
        [
            &page["attempt"]["id"],
            &page["attempt"]["status"],
            &page["at_bank"]
        ],
        [&json!(second), &json!("pending"), &Value::Null],
        "{page}"
    );
    let (status, again) = c.open_form(&placed, second).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert!(
        again["action"]["url"]
            .as_str()
            .unwrap()
            .contains(&second_id)
    );

    let refused = c.bank_says(second, &second_id, REFUSED).await;
    assert_eq!(refused, [json!("pending"), json!("failed")]);
    assert_eq!(c.payment_page(&placed).await["can_retry"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_question_that_fails_follows_the_plan_and_ends_with_it(db: PgPool) {
    let c = shop(&db).await;
    let (_, attempt, _) = started(&c).await;
    let account = || Call::delete("/admin/v1/modules/tatrapay/account");
    let next_after = async |age: &str| -> Option<f64> {
        let mut tx = c.tx().await;
        let sql = "UPDATE payment_attempts SET asked_since = now() - $1::text::interval,
                       ask_at = now()";
        sqlx::query(sql).bind(age).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        let (db, cfg) = (&c.pay.runtime, &c.pay.s.checkout.payments);
        let _ = questions::ask_now(db, cfg, c.pay.shop.tenant, attempt).await;
        let sql = "SELECT (extract(epoch FROM ask_at - now()) / 60)::float8 FROM payment_attempts";
        sqlx::query_scalar(sql)
            .fetch_one(&mut *c.tx().await)
            .await
            .unwrap()
    };
    *c.tatra.trouble.lock().unwrap() = Some(Trouble::Down);
    for account_is_there in [true, false] {
        for (age, minutes) in [("10 minutes", 5.0), ("2 hours", 60.0), ("2 days", 288.0)] {
            let next = next_after(age).await.unwrap();
            assert!((next - minutes).abs() < 1.0, "{age}: {next} minutes");
        }
        if account_is_there {
            let (status, _) = c.pay.admin(account(), &c.pay.owner).await;
            assert_eq!(status, StatusCode::CONFLICT);
        }
        assert_eq!(next_after("8 days 1 minute").await, None);
        if account_is_there {
            let (status, body) = c.pay.admin(account(), &c.pay.owner).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        }
    }
}
