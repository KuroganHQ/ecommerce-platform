use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::StatusCode;
use commerce::carriers::Carriers;
use commerce::checkout::Settings;
use commerce::invoicing::{self, Issued};
use commerce::modules::{ModuleKind, accounts};
use commerce::payments::payu::PayU;
use commerce::payments::{Payments, events};
use md5::{Digest, Md5};
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt, setup_shop};
use crate::payment_providers::{News, StandIn, payment};

const SECRET: &str = "0123456789abcdef0123456789abcdef";
pub(crate) const KEY: &str = "fedcba9876543210fedcba9876543210";

pub(crate) fn account(currencies: &[&str]) -> BTreeMap<String, String> {
    let fields = |c: &&str| {
        [
            (format!("{c}_pos_id"), "145227".to_owned()),
            (format!("{c}_client_secret"), SECRET.to_owned()),
            (format!("{c}_second_key"), KEY.to_owned()),
        ]
    };
    currencies.iter().flat_map(fields).collect()
}

impl Ctx {
    pub(crate) async fn has_payu(&mut self, currencies: &[&str]) {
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
        let kind = ModuleKind::Payu;
        accounts::configure(&mut tx, &carriers, "t", kind, None, account(currencies))
            .await
            .unwrap();
        for sql in [
            "UPDATE carrier_accounts SET check_result = 'passed', checked_at = now()",
            "INSERT INTO enabled_carriers (tenant_id, carrier)
             SELECT tenant_id, carrier FROM carrier_accounts",
        ] {
            sqlx::query(sql).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        self.pay.s.carriers = Some(carriers);
        self.pay.s.checkout = Arc::new(Settings {
            payments: Payments {
                payu: Some(self.payu.client().await),
                secrets: Some(secrets),
                ..self.pay.s.checkout.payments.clone()
            },
            packeta: None,
        });
    }

    async fn sends(&self, to: &str, id: &str, status: &str, key: &str) -> (StatusCode, Value) {
        let body = json!({"order": {"orderId": id, "status": status, "buyer": {"email": "x"}}});
        self.sends_signed(to, &body, key).await
    }

    pub(crate) async fn sends_signed(
        &self,
        to: &str,
        body: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let body = body.to_string();
        let signature = hex::encode(Md5::new().chain_update(&body).chain_update(key).finalize());
        let header =
            format!("sender=checkout;signature={signature};algorithm=MD5;content=DOCUMENT");
        let url = format!("/webhooks/payu/{to}");
        let call = Call::post_raw(&url, body, "application/json");
        let (status, body, _) = call
            .header("openpayu-signature", header)
            .send(&self.pay.s)
            .await;
        (status, body)
    }

    pub(crate) async fn payu_says(&self, id: &str, status: &str, key: &str) -> Value {
        let to = format!("{}/CZK", self.pay.shop.tenant);
        let (code, body) = self.sends(&to, id, status, key).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body
    }

    pub(crate) async fn payu_says_of_refund(
        &self,
        payment: &str,
        refund: &Value,
        status: &str,
        key: &str,
    ) -> Value {
        let to = format!("{}/CZK", self.pay.shop.tenant);
        let body = json!({"orderId": payment, "refund": {"refundId": "5000", "status": status,
                          "extRefundId": refund, "amount": "1", "currencyCode": "CZK"}});
        let (code, body) = self.sends_signed(&to, &body, key).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body
    }

    async fn payu_methods(&self) -> Option<Value> {
        let url = format!("/admin/v1/markets/{}/payment-methods", self.pay.shop.cz);
        let (status, body) = self.pay.admin(Call::get(&url), &self.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap().clone();
        items.into_iter().find(|m| m["kind"] == "payu")
    }

    async fn switches_payu_off(&self) {
        let mut tx = self.tx().await;
        let off = accounts::set_enabled(&mut tx, "t", ModuleKind::Payu, false);
        off.await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn status_of(&self, id: Uuid) -> [Value; 2] {
        let order = self.order(id).await["order"].clone();
        [order["status"].clone(), order["payment"]["status"].clone()]
    }
}

async fn shop(db: &PgPool) -> Ctx {
    StandIn::Payu.shop(db, "payu").await
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_pays_at_payu_and_comes_back_to_a_paid_order(db: PgPool) {
    let c = shop(&db).await;
    let placed = c.place("payu").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    let sent = c.payu.orders.lock().unwrap()[&id].clone();
    let page = placed.page.replace("/storefront/v1/orders/", "/o/");
    let back = sent["continueUrl"].as_str().unwrap();
    assert!(back.starts_with("http") && back.ends_with(&page), "{back}");
    let notify = format!("{}/{}/CZK", crate::payu_stand_in::NOTIFY, c.pay.shop.tenant);
    assert_eq!(sent["notifyUrl"], json!(notify));
    assert_eq!(sent["totalAmount"], "20800");
    assert_eq!(sent["currencyCode"], "CZK");
    let valid: i64 = sent["validityTime"].as_str().unwrap().parse().unwrap();
    assert!((3_500..=3_600).contains(&valid), "{valid}");
    let (status, again) = c.open_form(&placed, last_attempt(&order)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        again["action"],
        json!({"type": "redirect", "url": format!("https://payu.test/pay/{id}")})
    );

    c.payu.becomes(&id, "WAITING_FOR_CONFIRMATION");
    c.payu_says(&id, "WAITING_FOR_CONFIRMATION", KEY).await;
    c.pay.process_events().await;
    assert_eq!(*c.payu.received.lock().unwrap(), 1);
    assert_eq!(c.status_of(placed.id).await, ["confirmed", "paid"]);
    let stored: Value = sqlx::query_scalar("SELECT payload FROM platform.provider_events")
        .fetch_one(&c.pay.runtime)
        .await
        .unwrap();
    assert_eq!(stored, json!({"orderId": id}), "nothing about the customer");
}

impl Ctx {
    pub(crate) async fn invoices_mailed(&self, order: Uuid) -> i64 {
        let (s, tenant) = (&self.pay.s, self.pay.shop.tenant);
        let typst = commerce::documents::Typst::default();
        let Issued::New(id) = self.issue(order).await else {
            panic!("no invoice is due");
        };
        invoicing::render(
            &self.pay.runtime,
            &s.storage,
            &typst,
            &s.public_urls,
            tenant,
            id,
        )
        .await
        .unwrap();
        let mail = "SELECT count(*) FROM email_messages WHERE template = 'invoice'
                    AND attachments::text LIKE '%' || $1 || '%'";
        sqlx::query_scalar(mail)
            .bind(id.to_string())
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_payu_order_gets_its_invoice(db: PgPool) {
    let c = shop(&db).await;
    for in_its_language in [
        "UPDATE orders SET locale = 'cs-CZ' WHERE id = $1",
        "UPDATE orders SET locale = 'sk-SK' WHERE id = $1",
        "UPDATE orders SET locale = 'en' WHERE id = $1",
    ] {
        let placed = c.place("payu").await;
        c.sql(in_its_language, placed.id).await;
        let order = c.order(placed.id).await;
        StandIn::Payu
            .says(&c, "", payment(&order), News::Paid)
            .await;
        c.pay.process_events().await;
        assert_eq!(c.invoices_mailed(placed.id).await, 1, "{in_its_language}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_start_whose_answer_is_lost_is_made_again_with_one_link(db: PgPool) {
    let c = shop(&db).await;
    *c.payu.loses_starts.lock().unwrap() = true;
    let placed = c.place("payu").await;
    let order = c.order(placed.id).await;
    assert_eq!(payment(&order)["provider_ref"], Value::Null);
    let attempt = last_attempt(&order);
    let first = c.open_form(&placed, attempt).await;
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first.1["action"]["url"], "https://payu.test/pay/PAYU2");
    assert_eq!(c.open_form(&placed, attempt).await, first);
    assert_eq!(c.payu.orders.lock().unwrap().len(), 2);

    let url = format!("{}/payment-attempts", placed.page);
    let pay_again = async || {
        let call = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
        let (status, body, _) = c.pay.sf(call).await;
        (status, body)
    };
    c.payu.becomes("PAYU2", "PENDING");
    let (status, body) = pay_again().await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "retry_not_allowed");
    assert_eq!(c.payu.status("PAYU2"), "PENDING");

    c.says_declined(&placed.id).await;
    let (status, body) = pay_again().await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["action"]["url"], "https://payu.test/pay/PAYU3");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_is_only_a_hint(db: PgPool) {
    let c = shop(&db).await;
    let placed = c.place("payu").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    let ours = c.pay.shop.tenant;
    for (to, key, code) in [
        (format!("{ours}/CZK"), SECRET, 401),
        (format!("{ours}/EUR"), KEY, 404),
        (format!("{}/CZK", Uuid::now_v7()), KEY, 404),
    ] {
        assert_eq!(c.sends(&to, &id, "COMPLETED", key).await.0, code, "{to}");
    }
    assert_eq!(c.payu_says(&id, "COMPLETED", KEY).await["new"], true);
    let events: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM platform.provider_events")
        .fetch_all(&c.pay.runtime)
        .await
        .unwrap();
    for event in &events {
        let cfg = &c.pay.s.checkout.payments;
        let early = events::process_event(&c.pay.runtime, cfg, *event).await;
        assert!(early.is_err(), "PayU shows no payment yet: {early:?}");
    }
    assert_eq!(c.status_of(placed.id).await, ["pending", "unpaid"]);

    c.payu.becomes(&id, "COMPLETED");
    c.pay.process_events().await;
    assert_eq!(c.status_of(placed.id).await, ["confirmed", "paid"]);
    c.payu_says(&id, "CANCELED", KEY).await;
    c.pay.process_events().await;
    assert_eq!(c.status_of(placed.id).await, ["confirmed", "paid"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_about_no_payment_of_the_shop_is_not_kept(db: PgPool) {
    let mut c = setup_shop(db.clone(), "payu", "acct_1").await;
    c.has_payu(&["czk", "eur"]).await;
    c.offers("payu", true).await;
    let mut other = setup_shop(db.clone(), "other", "acct_2").await;
    other.has_payu(&["czk"]).await;
    let placed = c.place("payu").await;
    let order = c.order(placed.id).await;
    let id = payment(&order)["provider_ref"].as_str().unwrap().to_owned();
    let kept = async || -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM platform.provider_events),
                    (SELECT count(*) FROM queue.jobs WHERE kind = 'payments.provider_event')",
        )
        .fetch_one(&db)
        .await
        .unwrap()
    };

    let [ours, theirs] = [&c, &other].map(|shop| shop.pay.shop.tenant);
    let mut wrong: Vec<_> = (0..100)
        .map(|n| (format!("{ours}/CZK"), format!("INVENTED{n}"), "COMPLETED"))
        .collect();
    wrong.extend([
        (format!("{ours}/CZK"), id.clone(), "INVENTED"),
        (format!("{ours}/EUR"), id.clone(), "COMPLETED"),
        (format!("{ours}/czk"), id.clone(), "COMPLETED"),
        (format!("{theirs}/CZK"), id.clone(), "COMPLETED"),
    ]);
    let mut taken = Vec::new();
    for (to, id, status) in &wrong {
        let (code, body) = c.sends(to, id, status, KEY).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        if body["new"] != false {
            taken.push(format!("{to} {id} {status}"));
        }
    }
    assert!(taken.is_empty(), "{}", taken.join("\n"));
    assert_eq!(kept().await, (0, 0));

    c.payu.becomes(&id, "COMPLETED");
    for new in [true, false] {
        assert_eq!(c.payu_says(&id, "COMPLETED", KEY).await["new"], new);
        c.pay.process_events().await;
        assert_eq!(c.status_of(placed.id).await, ["confirmed", "paid"]);
    }
    assert_eq!(kept().await, (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn payu_is_offered_only_where_the_shop_can_take_it(db: PgPool) {
    let mut c = crate::order_edits::setup_shop(db.clone(), "payu", "acct_1").await;
    c.has_payu(&["eur"]).await;
    let reason = |m: Option<Value>| m.unwrap()["unavailable_reason"].clone();
    assert_eq!(c.payu_methods().await.unwrap()["enabled"], false);
    assert_eq!(reason(c.payu_methods().await), "payu_currency");
    c.switches_payu_off().await;
    assert_eq!(reason(c.payu_methods().await), "payu_off");

    let off = Payments {
        payu: Some(PayU::new("http://127.0.0.1:1", None).unwrap()),
        ..c.pay.s.checkout.payments.clone()
    };
    c.pay.s.checkout = Arc::new(Settings {
        payments: off,
        packeta: None,
    });
    assert_eq!(c.payu_methods().await, None);
    let url = format!("/admin/v1/markets/{}/payment-methods/payu", c.pay.shop.cz);
    let switch = Call::put(&url, json!({"enabled": true}));
    let (status, _) = c.pay.admin(switch, &c.pay.owner).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_account_stays_while_somebody_pays_with_it(db: PgPool) {
    let c = shop(&db).await;
    let placed = c.place("payu").await;
    let url = "/admin/v1/modules/payu/account";
    let changed = json!({"settings": {"czk_pos_id": "9", "czk_client_secret": SECRET,
                                      "czk_second_key": KEY}});
    let removed = json!({"settings": {"czk_pos_id": ""}});
    let with_eur = json!({"settings": account(&["eur"])});
    let save = async |settings: &Value| {
        let call = Call::put(url, settings.clone());
        let (status, body) = c.pay.admin(call, &c.pay.owner).await;
        (
            status.as_u16(),
            body["code"].as_str().unwrap_or("").to_owned(),
        )
    };
    let refused = (409, "payu_open_payments".to_owned());
    assert_eq!(save(&changed).await, refused);
    assert_eq!(save(&with_eur).await.0, 200);
    assert_eq!(save(&removed).await, refused);
    let (status, _) = c.pay.admin(Call::delete(url), &c.pay.owner).await;
    assert_eq!(status, StatusCode::CONFLICT);

    c.switches_payu_off().await;
    let order = c.order(placed.id).await;
    StandIn::Payu
        .says(&c, "", payment(&order), News::Paid)
        .await;
    c.pay.process_events().await;
    assert_eq!(c.status_of(placed.id).await, ["confirmed", "paid"]);
    assert_eq!(save(&removed).await.0, 200);
}

impl Ctx {
    async fn says_declined(&self, id: &Uuid) {
        let order = self.order(*id).await;
        StandIn::Payu
            .says(self, "", payment(&order), News::Declined)
            .await;
        self.pay.process_events().await;
        assert_eq!(self.status_of(*id).await, ["pending", "failed"]);
    }
}
