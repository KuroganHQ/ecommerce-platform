use std::sync::{Arc, Mutex};

use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::besteron::Besteron;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::carrier_modules::{Ctx, code, setup};
use crate::common::*;

const PAYMENT_KEY: &str = "right-payment-key";
const API_KEY: &str = "right-api-key";

type Asked = Arc<Mutex<Vec<String>>>;

/// Answers as Besteron documents them; `passive` is what the question for a payment gets.
async fn stand_in(passive: StatusCode) -> (String, Asked) {
    let asked = Asked::default();
    let seen = asked.clone();
    let token = async |Path(service): Path<String>, body: String| -> Response {
        let key = match service.as_str() {
            "gate" => PAYMENT_KEY,
            _ => API_KEY,
        };
        if !body.contains("client_id=1234567890") || !body.ends_with(&format!("secret={key}")) {
            return (StatusCode::UNAUTHORIZED, Json(json!({"status": 401}))).into_response();
        }
        let token = format!("{service}-token");
        Json(json!({"token_type": "bearer", "access_token": token, "expires_in": 600}))
            .into_response()
    };
    let question = async move |Path(id): Path<String>, headers: HeaderMap| {
        if headers["authorization"] != "Bearer passive-token" {
            return StatusCode::UNAUTHORIZED;
        }
        seen.lock().unwrap().push(id);
        passive
    };
    let router = Router::new()
        .route("/{service}/oauth2/token", post(token))
        .route("/passive/payment-intents/{id}", post(question));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/SERVICE", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, asked)
}

fn besteron_at(c: &mut Ctx, url: &str) {
    c.s.checkout = Arc::new(Settings {
        payments: Payments {
            besteron: Some(Besteron::new(url).unwrap()),
            ..c.s.checkout.payments.clone()
        },
        packeta: None,
    });
}

async fn besteron_setup(db: PgPool) -> (Ctx, Asked) {
    let mut c = setup(db).await;
    let (url, asked) = stand_in(StatusCode::NO_CONTENT).await;
    besteron_at(&mut c, &url);
    (c, asked)
}

fn account(change: Value) -> Value {
    let mut account = json!({"client_id": "1234567890", "payment_key": PAYMENT_KEY,
        "api_key": API_KEY, "methods": "CARD,GIBACZPX,TATRSKBX"});
    let change = change.as_object().unwrap().clone();
    account.as_object_mut().unwrap().extend(change);
    account
}

fn result(check: &Value) -> (&Value, &Value) {
    (&check["result"], &check["part"])
}

#[sqlx::test(migrations = "../../migrations")]
async fn besteron_is_set_up_checked_and_switched_on(db: PgPool) {
    let (mut c, asked) = besteron_setup(db).await;
    let (status, saved) = c.save("besteron", account(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved["settings"],
        json!({"client_id": "1234567890", "methods": "TATRSKBX,GIBACZPX,CARD"}),
        "no key is shown, the methods stand in one order"
    );
    assert_eq!(
        code(&c.switch("besteron", true).await),
        (409, "carrier_not_checked")
    );
    let passed = c.check("besteron").await;
    assert_eq!(result(&passed), (&json!("passed"), &Value::Null));
    assert_eq!(asked.lock().unwrap().len(), 1, "one question, no payment");
    let (status, on) = c.switch("besteron", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));
    assert_eq!(
        on["open_to_customers"], false,
        "nobody can pay with it before the next slice"
    );

    let kept = json!({"client_id": "1234567890", "payment_key": "", "api_key": "",
                      "methods": "CARD"});
    let (status, saved) = c.save("besteron", kept).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(c.check("besteron").await["result"], "passed");

    besteron_at(&mut c, "http://127.0.0.1:1/SERVICE");
    let silent = c.check("besteron").await;
    assert_eq!(result(&silent), (&json!("unreachable"), &Value::Null));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_check_names_the_key_besteron_refuses(db: PgPool) {
    let (mut c, _) = besteron_setup(db).await;
    for (change, part) in [
        (json!({"payment_key": API_KEY}), "PAYMENT_KEY"),
        (json!({"api_key": PAYMENT_KEY}), "API_KEY"),
    ] {
        c.save("besteron", account(change)).await;
        let refused = c.check("besteron").await;
        assert_eq!(result(&refused), (&json!("refused"), &json!(part)));
    }
    let (url, _) = stand_in(StatusCode::FORBIDDEN).await;
    besteron_at(&mut c, &url);
    c.save("besteron", account(json!({}))).await;
    let not_enabled = c.check("besteron").await;
    assert_eq!(
        result(&not_enabled),
        (&json!("refused"), &json!("API_KEY")),
        "asking for payments is not enabled for this account"
    );
    let (url, _) = stand_in(StatusCode::TOO_MANY_REQUESTS).await;
    besteron_at(&mut c, &url);
    assert_eq!(c.check("besteron").await["result"], "unreachable");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_account_needs_its_id_both_keys_and_a_method_besteron_knows(db: PgPool) {
    let (c, _) = besteron_setup(db).await;
    for (change, field) in [
        (json!({"client_id": "12a"}), "client_id"),
        (json!({"payment_key": ""}), "payment_key"),
        (json!({"api_key": "with space"}), "api_key"),
        (json!({"methods": ""}), "methods"),
        (json!({"methods": "CARD,BITCOIN"}), "methods"),
    ] {
        let refused = c.save("besteron", account(change.clone())).await;
        assert_eq!(
            code(&refused),
            (422, "invalid_carrier_account"),
            "{change}: {}",
            refused.1
        );
        assert_eq!(refused.1["field"], field, "{change}");
        assert!(!refused.1.to_string().contains(PAYMENT_KEY));
    }
    assert_eq!(c.module("besteron").await["set_up"], false);
}
