use std::sync::Arc;

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::tatrapay::TatraPay;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::carrier_modules::{Ctx, code, setup};
use crate::common::*;

const SECRET: &str = "0123456789abcdef0123456789abcdef";
const REFUSED: &str = "ffffffffffffffffffffffffffffffff";
const CARDS_ONLY: &str = "l7cardsonly";

async fn stand_in() -> String {
    let token = async |body: String| {
        let form = "grant_type=client_credentials&scope=TATRAPAYPLUS";
        if !body.starts_with(form) || body.contains(REFUSED) {
            let refused = json!({"error": "invalid_client"});
            return (StatusCode::UNAUTHORIZED, Json(refused)).into_response();
        }
        let id = body.split("client_id=").nth(1).unwrap();
        let id = id.split('&').next().unwrap();
        Json(json!({"access_token": id, "token_type": "Bearer", "expires_in": 86400}))
            .into_response()
    };
    let methods = async |headers: HeaderMap| {
        let id = headers["x-request-id"].to_str().unwrap();
        assert!(id.parse::<uuid::Uuid>().is_ok(), "mandatory at the bank");
        let cards = json!({"paymentMethod": "CARD_PAY", "supportedCurrency": ["EUR", "USD"]});
        if headers["authorization"] == format!("Bearer {CARDS_ONLY}") {
            return Json(json!({ "paymentMethods": [cards] }));
        }
        let banks = [("SLSP", "Slovenská sporiteľňa"), ("TBSK", "Tatra banka")];
        let banks = banks.map(|(code, name)| {
            json!({"providerCode": code, "providerName": name, "countryCode": "SK",
                   "swiftCode": "XXXXSKBX"})
        });
        let transfer = json!({"paymentMethod": "BANK_TRANSFER", "supportedCurrency": ["EUR"],
                              "allowedBankProviders": banks});
        Json(json!({ "paymentMethods": [cards, transfer] }))
    };
    let router = axum::Router::new()
        .route("/auth/oauth/v2/token", axum::routing::post(token))
        .route("/v1/payments/methods", axum::routing::get(methods));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn bank_at(c: &mut Ctx, url: &str) {
    c.s.checkout = Arc::new(Settings {
        payments: Payments {
            tatrapay: Some(TatraPay::new(url, None).unwrap()),
            ..c.s.checkout.payments.clone()
        },
        packeta: None,
    });
}

async fn tatrapay_setup(db: PgPool) -> Ctx {
    let mut c = setup(db).await;
    bank_at(&mut c, &stand_in().await);
    c
}

fn account(id: &str, secret: &str) -> Value {
    json!({"client_id": id, "client_secret": secret})
}

#[sqlx::test(migrations = "../../migrations")]
async fn tatrapay_is_set_up_checked_switched_on_and_disconnected(db: PgPool) {
    let mut c = tatrapay_setup(db).await;
    let before = c.module("tatrapay").await;
    assert_eq!(
        (
            &before["group"],
            &before["countries"],
            &before["currencies"]
        ),
        (&json!("payment"), &json!(["SK"]), &json!(["EUR"]))
    );
    let (status, saved) = c.save("tatrapay", account("l7demo", REFUSED)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "l7demo"}));
    let not_checked = (409, "carrier_not_checked");
    assert_eq!(code(&c.switch("tatrapay", true).await), not_checked);
    let refused = c.check("tatrapay").await;
    assert_eq!(
        (&refused["result"], &refused["part"], &refused["banks"]),
        (&json!("refused"), &Value::Null, &json!([]))
    );
    assert_eq!(code(&c.switch("tatrapay", true).await), not_checked);

    c.save("tatrapay", account("l7demo", SECRET)).await;
    let passed = c.check("tatrapay").await;
    assert_eq!(passed["result"], "passed");
    assert_eq!(
        passed["banks"],
        json!(["Slovenská sporiteľňa", "Tatra banka"]),
        "the banks of the contract, by the names the bank gives"
    );
    let (status, on) = c.switch("tatrapay", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));

    bank_at(&mut c, "http://127.0.0.1:1");
    let silent = c.check("tatrapay").await;
    assert_eq!(silent["result"], "unreachable");
    assert_eq!(
        silent["banks"], passed["banks"],
        "a silent bank takes no bank off the contract"
    );
    assert_eq!(c.module("tatrapay").await["enabled"], true);

    let gone = Call::delete("/admin/v1/modules/tatrapay/account");
    assert_eq!(c.admin(gone).await.0, StatusCode::NO_CONTENT);
    let after = c.module("tatrapay").await;
    assert_eq!(
        (&after["set_up"], &after["enabled"], &after["check"]),
        (&json!(false), &json!(false), &Value::Null)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_contract_without_transfers_cannot_be_switched_on(db: PgPool) {
    let c = tatrapay_setup(db).await;
    c.save("tatrapay", account(CARDS_ONLY, SECRET)).await;
    let check = c.check("tatrapay").await;
    assert_eq!(
        (&check["result"], &check["part"]),
        (&json!("refused"), &json!("BANK_TRANSFER"))
    );
    assert_eq!(
        code(&c.switch("tatrapay", true).await),
        (409, "carrier_not_checked")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_client_secret_is_sealed_and_never_shown(db: PgPool) {
    let c = tatrapay_setup(db).await;
    let (_, saved) = c.save("tatrapay", account("l7demo", SECRET)).await;
    let mut seen = vec![saved.to_string()];
    seen.push(c.check("tatrapay").await.to_string());
    let (status, kept) = c.save("tatrapay", json!({"client_id": "l7demo"})).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(
        kept["check"],
        Value::Null,
        "a saved account is checked anew"
    );
    assert_eq!(
        c.check("tatrapay").await["result"],
        "passed",
        "the secret stayed"
    );
    let wrong = c.save("tatrapay", account("two words", SECRET)).await;
    assert_eq!(code(&wrong), (422, "invalid_carrier_account"));
    assert_eq!(wrong.1["field"], "client_id");
    seen.push(wrong.1.to_string());
    for path in ["/admin/v1/modules", "/admin/v1/audit-log"] {
        seen.push(c.admin(Call::get(path)).await.1.to_string());
    }
    for body in seen {
        assert!(!body.contains(SECRET), "{body}");
    }
    let mut tx = platform::db::tenant_tx(&c.s.db, c.shop.tenant)
        .await
        .unwrap();
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT credentials FROM carrier_accounts")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let aad = format!("carrier:{}:tatrapay", c.shop.tenant);
    let opened = SecretBox::new(&[5; 32]).open(&sealed, aad.as_bytes());
    let opened: Value = serde_json::from_slice(&opened.unwrap()).unwrap();
    assert_eq!(opened, json!({"Tatrapay": account("l7demo", SECRET)}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_customer_can_choose_tatrapay_yet(db: PgPool) {
    let c = tatrapay_setup(db).await;
    c.save("tatrapay", account("l7demo", SECRET)).await;
    c.check("tatrapay").await;
    let (_, on) = c.switch("tatrapay", true).await;
    assert_eq!(on["open_to_customers"], false, "{on}");
    let methods = format!("/admin/v1/markets/{}/payment-methods", c.shop.cz);
    let (status, offered) = c.admin(Call::get(&methods)).await;
    assert_eq!(status, StatusCode::OK, "{offered}");
    assert!(!offered.to_string().contains("tatrapay"), "{offered}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_enters_its_access_to_tatrapay(db: PgPool) {
    let c = setup(db).await;
    let account = json!({"client_id": "l7demo", "client_secret": "not-shown-again"});
    let (status, saved) = c.save("tatrapay", account).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "l7demo"}));
    assert_eq!(saved["set_up"], true);
}
