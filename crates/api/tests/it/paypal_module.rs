use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use base64::Engine;
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::paypal::{Checked, PayPal};
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use tracing::instrument::WithSubscriber;

use crate::carrier_modules::{Ctx, code, setup};
use crate::common::*;

const SECRET: &str = "EGnHDxD_qRPdaLdZz8iCr8N7_MzF-YHPTkjs6NKYQvQSBngp4PTTVWkPZRbL";
const OUR_URL: &str = "https://api.shop.example/webhooks/paypal";
const ROOM: usize = 10;

#[derive(Default)]
struct App {
    addresses: Vec<(String, String)>,
    made: usize,
    loses_answers: bool,
}

type Shared = Arc<Mutex<App>>;

fn refusal(status: StatusCode, name: &str) -> Response {
    (status, Json(json!({ "name": name }))).into_response()
}

/// Like PayPal's sandbox: the public client ID alone gets a token too, but a weak one.
async fn token(headers: HeaderMap) -> Response {
    let sent = headers["authorization"].to_str().unwrap();
    let sent = sent.strip_prefix("Basic ").unwrap();
    let sent = base64::engine::general_purpose::STANDARD.decode(sent);
    let sent = String::from_utf8(sent.unwrap()).unwrap();
    let (id, secret) = sent.split_once(':').unwrap();
    let token = match secret {
        SECRET => format!("full-{id}"),
        "" => "weak".into(),
        _ => {
            let refused = json!({"error": "invalid_client"});
            return (StatusCode::UNAUTHORIZED, Json(refused)).into_response();
        }
    };
    Json(json!({"access_token": token, "expires_in": 32400})).into_response()
}

fn allowed(headers: &HeaderMap) -> bool {
    let sent = headers["authorization"].to_str().unwrap();
    sent.starts_with("Bearer full-")
}

async fn list(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !allowed(&headers) {
        return refusal(StatusCode::FORBIDDEN, "NOT_AUTHORIZED");
    }
    let app = app.lock().unwrap();
    let webhooks = app.addresses.iter();
    let webhooks: Vec<_> = webhooks
        .map(|(id, url)| json!({"id": id, "url": url}))
        .collect();
    Json(json!({ "webhooks": webhooks })).into_response()
}

async fn register(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    assert!(allowed(&headers));
    let url = body["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("https://"), "PayPal takes nothing else");
    let events = body["event_types"].as_array().unwrap();
    assert!(events.contains(&json!({"name": "CHECKOUT.ORDER.APPROVED"})));
    let mut app = app.lock().unwrap();
    if app.addresses.len() == ROOM {
        return refusal(StatusCode::BAD_REQUEST, "WEBHOOK_NUMBER_LIMIT_EXCEEDED");
    }
    app.made += 1;
    let id = format!("WH{}", app.made);
    app.addresses.push((id.clone(), url));
    if app.loses_answers {
        return refusal(StatusCode::BAD_GATEWAY, "INTERNAL_SERVER_ERROR");
    }
    (StatusCode::CREATED, Json(json!({ "id": id }))).into_response()
}

async fn unregister(
    State(app): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    assert!(allowed(&headers));
    let mut app = app.lock().unwrap();
    let before = app.addresses.len();
    app.addresses.retain(|(known, _)| *known != id);
    if app.addresses.len() == before {
        return refusal(StatusCode::NOT_FOUND, "INVALID_RESOURCE_ID");
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn stand_in() -> (String, Shared) {
    let app = Shared::default();
    let hooks = "/v1/notifications/webhooks";
    let router = axum::Router::new()
        .route("/v1/oauth2/token", post(token))
        .route(hooks, get(list).post(register))
        .route(&format!("{hooks}/{{id}}"), delete(unregister))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, app)
}

fn paypal_at(c: &mut Ctx, api: &str, ours: Option<&str>) {
    c.s.checkout = Arc::new(Settings {
        payments: Payments {
            paypal: Some(PayPal::new(api, ours).unwrap()),
            ..c.s.checkout.payments.clone()
        },
        packeta: None,
    });
}

async fn paypal_setup(db: PgPool) -> (Ctx, Shared) {
    let mut c = setup(db).await;
    let (url, app) = stand_in().await;
    paypal_at(&mut c, &url, Some(OUR_URL));
    (c, app)
}

fn account(id: &str, secret: &str) -> Value {
    json!({"client_id": id, "client_secret": secret})
}

fn addresses(app: &Shared) -> Vec<String> {
    let app = app.lock().unwrap();
    app.addresses.iter().map(|(_, url)| url.clone()).collect()
}

async fn disconnect(c: &Ctx) -> (StatusCode, Value) {
    c.admin(Call::delete("/admin/v1/modules/paypal/account"))
        .await
}

#[sqlx::test(migrations = "../../migrations")]
async fn paypal_is_checked_with_an_address_switched_on_and_disconnected(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    let before = c.module("paypal").await;
    assert_eq!(before["group"], "payment");
    let currencies = json!(["CZK", "DKK", "EUR", "HUF", "PLN", "SEK"]);
    assert_eq!(before["currencies"], currencies);
    let (status, saved) = c.save("paypal", account("shop", SECRET)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "shop"}));
    let not_checked = (409, "carrier_not_checked");
    assert_eq!(code(&c.switch("paypal", true).await), not_checked);
    assert!(addresses(&app).is_empty(), "saving asks PayPal nothing");

    assert_eq!(c.check("paypal").await["result"], "passed");
    let first = addresses(&app);
    let ours = format!("{OUR_URL}/{}/", c.shop.tenant);
    let secret = first[0]
        .strip_prefix(&ours)
        .expect("the shop's own address");
    assert!(commerce::capability::well_formed(secret));
    assert_eq!(c.check("paypal").await["result"], "passed");
    assert_eq!(addresses(&app), first, "a second check keeps the address");

    let (status, on) = c.switch("paypal", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));
    assert_eq!(on["open_to_customers"], false, "nobody can pay yet");

    assert_eq!(disconnect(&c).await.0, StatusCode::NO_CONTENT);
    assert!(addresses(&app).is_empty(), "nothing stays at PayPal");
    let after = c.module("paypal").await;
    assert_eq!(
        (&after["set_up"], &after["enabled"], &after["check"]),
        (&json!(false), &json!(false), &Value::Null)
    );
}

#[tokio::test]
async fn a_token_is_no_proof_of_the_secret() {
    let (url, app) = stand_in().await;
    let paypal = PayPal::new(&url, Some(OUR_URL)).unwrap();
    for (secret, passes) in [("", false), ("wrong", false), (SECRET, true)] {
        let account = [("client_id", "shop"), ("client_secret", secret)];
        let account = account.map(|(k, v)| (k.to_owned(), v.to_owned())).into();
        let checked = paypal.check(&account, uuid::Uuid::now_v7(), None).await;
        assert_eq!(matches!(checked, Checked::Passed(_)), passes, "{secret:?}");
        assert_eq!(matches!(checked, Checked::Refused), !passes, "{secret:?}");
    }
    assert_eq!(addresses(&app).len(), 1, "only the right secret registers");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_leaves_one_address_and_foreign_ones_alone(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    let foreign = format!("{OUR_URL}/{}/abc", uuid::Uuid::now_v7());
    let elsewhere = "https://other.example/paypal".to_owned();
    app.lock().unwrap().addresses = vec![
        ("A".into(), foreign.clone()),
        ("B".into(), elsewhere.clone()),
    ];
    c.save("paypal", account("shop", SECRET)).await;
    app.lock().unwrap().loses_answers = true;
    assert_eq!(c.check("paypal").await["result"], "unreachable");
    let lost = addresses(&app);
    assert_eq!(lost.len(), 3, "PayPal has it, we do not know");
    app.lock().unwrap().loses_answers = false;
    assert_eq!(c.check("paypal").await["result"], "passed");
    let now = addresses(&app);
    assert_eq!(now[..2], [foreign, elsewhere]);
    assert_eq!(now.len(), 3);
    assert_ne!(now[2], lost[2], "the one nobody knows is gone");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_app_without_room_for_our_address_is_told_apart(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    let full = (0..ROOM).map(|n| (format!("X{n}"), format!("https://other.example/{n}")));
    app.lock().unwrap().addresses = full.collect();
    c.save("paypal", account("shop", SECRET)).await;
    let check = c.check("paypal").await;
    assert_eq!(
        (&check["result"], &check["part"]),
        (&json!("refused"), &json!("ADDRESSES"))
    );
    assert_eq!(
        code(&c.switch("paypal", true).await),
        (409, "carrier_not_checked")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_paypal_app_takes_the_address_along_and_a_new_secret_does_not(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    c.save("paypal", account("shop", SECRET)).await;
    c.check("paypal").await;
    let first = addresses(&app);
    c.save("paypal", account("shop", SECRET)).await;
    assert_eq!(addresses(&app), first);
    c.check("paypal").await;
    assert_eq!(addresses(&app), first, "the same app keeps its address");
    let (status, saved) = c.save("paypal", account("other", SECRET)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert!(addresses(&app).is_empty(), "removed at the app before");
    assert_eq!(c.check("paypal").await["result"], "passed");
    assert_ne!(addresses(&app), first);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_silent_paypal_does_not_keep_the_account_here(db: PgPool) {
    let (mut c, app) = paypal_setup(db).await;
    c.save("paypal", account("shop", SECRET)).await;
    c.check("paypal").await;
    paypal_at(&mut c, "http://127.0.0.1:1", Some(OUR_URL));
    assert_eq!(c.check("paypal").await["result"], "unreachable");
    let (status, said) = disconnect(&c).await;
    assert_eq!(
        (status, &said["address_left"]),
        (StatusCode::OK, &json!(true))
    );
    assert_eq!(c.module("paypal").await["set_up"], false);
    assert_eq!(addresses(&app).len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_installation_that_moved_leaves_no_old_address(db: PgPool) {
    let mut c = setup(db).await;
    let (url, app) = stand_in().await;
    paypal_at(&mut c, &url, Some("https://old.example/webhooks/paypal"));
    c.save("paypal", account("shop", SECRET)).await;
    c.check("paypal").await;
    paypal_at(&mut c, &url, Some(OUR_URL));
    assert_eq!(c.check("paypal").await["result"], "passed");
    let now = addresses(&app);
    assert_eq!(now.len(), 1);
    assert!(now[0].starts_with(OUR_URL), "{now:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_an_address_of_ours_the_keys_alone_are_checked(db: PgPool) {
    let mut c = setup(db).await;
    let (url, app) = stand_in().await;
    paypal_at(&mut c, &url, None);
    c.save("paypal", account("shop", "wrong")).await;
    assert_eq!(c.check("paypal").await["result"], "refused");
    c.save("paypal", account("shop", SECRET)).await;
    assert_eq!(c.check("paypal").await["result"], "passed");
    assert!(addresses(&app).is_empty());
    assert_eq!(disconnect(&c).await.0, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn neither_the_secret_nor_the_address_is_ever_shown(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    let (_, saved) = c.save("paypal", account("shop", SECRET)).await;
    let mut seen = vec![saved.to_string(), c.check("paypal").await.to_string()];
    let address = addresses(&app).remove(0);
    let random = address.rsplit('/').next().unwrap();
    let (status, kept) = c.save("paypal", json!({"client_id": "shop"})).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(c.check("paypal").await["result"], "passed", "it stayed");
    let spaced = c.save("paypal", account("other shop", SECRET)).await;
    assert_eq!(code(&spaced), (422, "invalid_carrier_account"));
    seen.push(spaced.1.to_string());
    for path in ["/admin/v1/modules", "/admin/v1/audit-log"] {
        seen.push(c.admin(Call::get(path)).await.1.to_string());
    }
    for body in seen {
        assert!(!body.contains(SECRET) && !body.contains(random), "{body}");
    }
    let mut tx = platform::db::tenant_tx(&c.s.db, c.shop.tenant)
        .await
        .unwrap();
    let row: (Vec<u8>, Vec<u8>, String) =
        sqlx::query_as("SELECT credentials, hook_hash, row(a.*)::text FROM carrier_accounts a")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(row.1, commerce::capability::hash(random), "only its hash");
    assert!(!row.2.contains(random) && !row.2.contains(SECRET));
    let aad = format!("carrier:{}:paypal", c.shop.tenant);
    let opened = SecretBox::new(&[5; 32]).open(&row.0, aad.as_bytes());
    let opened: Value = serde_json::from_slice(&opened.unwrap()).unwrap();
    assert_eq!(opened, json!({"Paypal": account("shop", SECRET)}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_enters_its_access_to_paypal(db: PgPool) {
    let c = setup(db).await;
    let account = json!({"client_id": "shop", "client_secret": "not-shown-again"});
    let (status, saved) = c.save("paypal", account).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "shop"}));
    assert_eq!(saved["set_up"], true);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn neither_the_secret_nor_the_address_reaches_a_log(db: PgPool) {
    let (c, app) = paypal_setup(db).await;
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let mut randoms = Vec::new();
    let work = async {
        c.save("paypal", account("shop", SECRET)).await;
        for loses in [true, false] {
            app.lock().unwrap().loses_answers = loses;
            c.check("paypal").await;
            randoms.extend(addresses(&app));
        }
        disconnect(&c).await
    };
    let (status, _) = work.with_subscriber(subscriber).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("HTTP 502 for our address"), "{log}");
    assert!(!log.contains(SECRET), "the secret");
    assert_eq!(randoms.len(), 2);
    for address in randoms {
        assert!(
            !log.contains(address.rsplit('/').next().unwrap()),
            "{address}"
        );
    }
}
