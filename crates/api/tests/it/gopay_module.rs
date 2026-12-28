use std::sync::Arc;

use axum::Json;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::gopay::GoPay;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::carrier_modules::{Ctx, code, setup};
use crate::common::*;

const SECRET: &str = "cs_0123456789abcdef0123456789abcdef";
const REFUSED: &str = "cs_ffffffffffffffffffffffffffffffff";
const GOID: &str = "8123456789";
const OTHER_GOID: &str = "8000000000";
const NO_PAYMENTS: &str = "1000000403";
const NO_EVENTS: &str = "1000000404";

fn error(status: StatusCode) -> Response {
    let body = json!({"code": status.as_u16(), "error": "X", "message": "in English"});
    (status, Json(body)).into_response()
}

async fn stand_in() -> String {
    let token = async |headers: HeaderMap, body: String| {
        let basic = headers["authorization"].to_str().unwrap();
        let basic = STANDARD.decode(basic.strip_prefix("Basic ").unwrap());
        let basic = String::from_utf8(basic.unwrap()).unwrap();
        let (id, secret) = basic.split_once(':').unwrap();
        if secret == REFUSED {
            return error(StatusCode::UNAUTHORIZED);
        }
        let scope = body.strip_prefix("grant_type=client_credentials&scope=");
        let events = match scope.unwrap() {
            "payment%3Aread+payment%3Awrite" => false,
            "event%3Aread" => true,
            other => panic!("asked for {other}"),
        };
        if id == if events { NO_EVENTS } else { NO_PAYMENTS } {
            return error(StatusCode::FORBIDDEN);
        }
        let token = if events { "events" } else { "payments" };
        let answer = json!({"token_type": "bearer", "access_token": token, "expires_in": 900});
        Json(answer).into_response()
    };
    let events = async |Path(goid): Path<String>, headers: HeaderMap| {
        assert_eq!(headers["authorization"], "Bearer events");
        match goid.as_str() {
            GOID => Json(json!({"items": []})).into_response(),
            _ => error(StatusCode::NOT_FOUND),
        }
    };
    let router = axum::Router::new()
        .route("/oauth2/token", post(token))
        .route("/eshops/{goid}/events", get(events));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn gopay_at(c: &mut Ctx, url: &str) {
    c.s.checkout = Arc::new(Settings {
        payments: Payments {
            gopay: Some(GoPay::new(url, None).unwrap()),
            ..c.s.checkout.payments.clone()
        },
        packeta: None,
    });
}

async fn gopay_setup(db: PgPool) -> Ctx {
    let mut c = setup(db).await;
    gopay_at(&mut c, &stand_in().await);
    c
}

fn account(goid: &str, id: &str, secret: &str) -> Value {
    json!({"goid": goid, "client_id": id, "client_secret": secret})
}

#[sqlx::test(migrations = "../../migrations")]
async fn gopay_is_set_up_checked_switched_on_and_disconnected(db: PgPool) {
    let mut c = gopay_setup(db).await;
    let before = c.module("gopay").await;
    assert_eq!(
        (
            &before["group"],
            &before["countries"],
            &before["currencies"]
        ),
        (
            &json!("payment"),
            &json!(["CZ", "SK"]),
            &json!(["CZK", "EUR"])
        )
    );
    c.save("gopay", account(GOID, "1000000001", SECRET)).await;
    let not_checked = (409, "carrier_not_checked");
    assert_eq!(code(&c.switch("gopay", true).await), not_checked);
    let passed = c.check("gopay").await;
    assert_eq!(
        (&passed["result"], &passed["part"]),
        (&json!("passed"), &Value::Null)
    );
    let (status, on) = c.switch("gopay", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));
    assert_eq!(on["open_to_customers"], false, "no payment starts yet");

    gopay_at(&mut c, "http://127.0.0.1:1");
    assert_eq!(c.check("gopay").await["result"], "unreachable");
    assert_eq!(c.module("gopay").await["enabled"], true);

    let gone = Call::delete("/admin/v1/modules/gopay/account");
    assert_eq!(c.admin(gone).await.0, StatusCode::NO_CONTENT);
    let after = c.module("gopay").await;
    assert_eq!(
        (&after["set_up"], &after["enabled"], &after["check"]),
        (&json!(false), &json!(false), &Value::Null)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_check_says_which_part_of_the_access_is_wrong(db: PgPool) {
    let c = gopay_setup(db).await;
    for (goid, id, secret, result, part) in [
        (GOID, "1000000001", REFUSED, "refused", Value::Null),
        (GOID, NO_PAYMENTS, SECRET, "refused", json!("API_RIGHTS")),
        (OTHER_GOID, "1000000001", SECRET, "refused", json!("GOID")),
        (GOID, NO_EVENTS, SECRET, "passed", json!("GOID_NOT_PROVED")),
    ] {
        c.save("gopay", account(goid, id, secret)).await;
        let check = c.check("gopay").await;
        assert_eq!(
            (&check["result"], &check["part"]),
            (&json!(result), &part),
            "{goid} {id}"
        );
        let on = c.switch("gopay", true).await.0 == StatusCode::OK;
        assert_eq!(on, result == "passed", "{goid} {id}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_access_that_can_be_sent_is_kept(db: PgPool) {
    let c = gopay_setup(db).await;
    for (field, wrong) in [
        ("goid", account("81234/../1", "1000000001", SECRET)),
        ("goid", account("", "1000000001", SECRET)),
        ("client_id", account(GOID, "10000:1", SECRET)),
        ("client_secret", account(GOID, "1000000001", "two words")),
    ] {
        let answer = c.save("gopay", wrong).await;
        assert_eq!(code(&answer), (422, "invalid_carrier_account"));
        assert_eq!(answer.1["field"], field);
    }
    assert_eq!(c.module("gopay").await["set_up"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_secret_of_gopay_is_sealed_and_never_shown(db: PgPool) {
    let c = gopay_setup(db).await;
    let (_, saved) = c.save("gopay", account(GOID, "1000000001", SECRET)).await;
    let shown = json!({"goid": GOID, "client_id": "1000000001"});
    assert_eq!(saved["settings"], shown);
    let mut seen = vec![saved.to_string(), c.check("gopay").await.to_string()];
    let (status, kept) = c.save("gopay", shown).await;
    assert_eq!((status, &kept["check"]), (StatusCode::OK, &Value::Null));
    let check = c.check("gopay").await;
    assert_eq!(check["result"], "passed", "the secret stayed");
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
    let aad = format!("carrier:{}:gopay", c.shop.tenant);
    let opened = SecretBox::new(&[5; 32]).open(&sealed, aad.as_bytes());
    let opened: Value = serde_json::from_slice(&opened.unwrap()).unwrap();
    assert_eq!(
        opened,
        json!({"Gopay": account(GOID, "1000000001", SECRET)})
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_enters_its_access_to_gopay(db: PgPool) {
    let c = setup(db).await;
    let (status, saved) = c.save("gopay", account(GOID, "1000000001", SECRET)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["set_up"], true);
}
