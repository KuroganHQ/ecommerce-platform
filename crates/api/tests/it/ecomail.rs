//! The Ecomail settings and the address of its status message, through the HTTP API.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use commerce::marketing::ecomail::Ecomail;
use platform::crypto::SecretBox;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use tracing::instrument::WithSubscriber;

use crate::common::*;

const KEY: &str = "ecomail-key-never-shown-7f3a";

struct Ctx {
    s: api::AppState,
    shop: Shop,
    db: PgPool,
    _jwks: Jwks,
}

async fn setup(owner: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let db = testkit::runtime_pool(&owner, 4).await;
    let shop = testkit::storefront::shop(&db, "eco-api").await;
    testkit::staff(&db, shop.tenant, "admin", "admin").await;
    testkit::staff(&db, shop.tenant, "employee", "staff").await;
    let lists = async |headers: HeaderMap| match headers["key"] == KEY {
        true => (
            StatusCode::OK,
            Json(json!([{"id": 7, "name": "Newsletter"}])),
        ),
        false => (StatusCode::UNAUTHORIZED, Json(Value::Null)),
    };
    let contact = async |Path(email): Path<String>| {
        Json(json!({"subscriber": {"list_id": 7, "email": email, "status": 2}}))
    };
    let search = async |Json(asked): Json<Value>| {
        let left = "2026-12-28T10:00:00.000000Z";
        let email = &asked["query"];
        Json(json!([{"list_id": 7, "email": email, "status": 2, "unsubscribed_at": left}]))
    };
    let nobody = async || Json(json!({"current_page": 1, "data": [], "per_page": 20, "total": 0}));
    let router = axum::Router::new()
        .route("/lists", get(lists))
        .route("/lists/7/subscribers", get(nobody))
        .route("/lists/7/subscriber/{email}", get(contact))
        .route("/search", post(search));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let callback = "https://api.shop.example/webhooks/ecomail".parse().unwrap();
    let mut s = state(db.clone(), &jwks, Duration::from_secs(30));
    let secrets = SecretBox::new(&[7; 32]);
    s.ecomail = Some(Ecomail::new(&url.parse().unwrap(), Some(&callback), secrets).unwrap());
    Ctx {
        s,
        shop,
        db,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn call(&self, who: &str, call: Call<'_>) -> (StatusCode, Value) {
        let token = sign(&claims(who));
        let call = call.token(&token).tenant(self.shop.tenant);
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_see_the_state_and_only_admins_change_it(db: PgPool) {
    let c = setup(db).await;
    let settings = "/admin/v1/ecomail";
    let all = json!({"key": KEY, "list_id": 7, "enabled": true});
    let (status, _) = c.call("employee", Call::patch(settings, all.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut stale = claims("admin");
    stale["auth_time"] = json!(now() - 3600);
    let (status, body, _) = Call::patch(settings, all.clone())
        .token(&sign(&stale))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("reauth_required"))
    );
    let wrong = json!({"key": "another-key-0000"});
    let (status, body) = c.call("admin", Call::patch(settings, wrong)).await;
    assert_eq!(
        (status, body["code"].as_str(), body["field"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("ecomail_key_refused"),
            Some("key")
        )
    );
    let (status, saved) = c.call("admin", Call::patch(settings, all)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["list"], json!({"id": 7, "name": "Newsletter"}));
    assert_eq!(saved["enabled"], true);
    assert!(!saved.to_string().contains(KEY));

    let (status, seen) = c.call("employee", Call::get(settings)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&seen["enabled"], &seen["callback_url"]),
        (&json!(true), &Value::Null)
    );
    let check = "/admin/v1/ecomail/check";
    let (status, _) = c.call("employee", Call::post(check, json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, checked) = c.call("admin", Call::post(check, json!({}))).await;
    assert_eq!(checked["result"], "passed");
    let (status, _) = c.call("employee", Call::delete(settings)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let another = json!({"key": "another-key-0000"});
    let (status, body) = c.call("admin", Call::patch(settings, another)).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("ecomail_connected"))
    );
    let (status, _) = c.call("admin", Call::delete(settings)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, seen) = c.call("employee", Call::get(settings)).await;
    assert_eq!(
        (&seen["connected"], &seen["enabled"]),
        (&json!(true), &json!(false))
    );
    assert!(seen["ends_by"].is_string(), "{seen}");
    let (status, _) = c
        .call("admin", Call::delete("/admin/v1/ecomail?now=true"))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, seen) = c.call("admin", Call::get(settings)).await;
    assert_eq!(seen["connected"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_admin_confirms_what_was_done_by_hand(db: PgPool) {
    let c = setup(db).await;
    let settings = "/admin/v1/ecomail";
    let all = json!({"key": KEY, "list_id": 7, "enabled": true});
    c.call("admin", Call::patch(settings, all)).await;
    let person = json!({"email": "jana@example.com", "confirm_email": "jana@example.com"});
    let (status, erased) = c
        .call(
            "admin",
            Call::post("/admin/v1/privacy/erasure", person.clone()),
        )
        .await;
    assert!(status.is_success(), "{erased}");
    let (_, seen) = c.call("employee", Call::get(settings)).await;
    assert_eq!(
        (&seen["erasures_waiting"], &seen["by_hand_total"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(erased["ecomail_by_hand"], 0, "the shop deletes it");
    c.call("admin", Call::delete("/admin/v1/ecomail?now=true"))
        .await;
    let (_, seen) = c.call("employee", Call::get(settings)).await;
    assert_eq!(seen["by_hand_total"], 1);
    let (_, again) = c
        .call("admin", Call::post("/admin/v1/privacy/erasure", person))
        .await;
    assert_eq!(
        again["ecomail_by_hand"], 1,
        "still open from the first time"
    );
    let left = &seen["by_hand"][0];
    for (field, value) in [
        ("email", "jana@example.com"),
        ("what", "delete"),
        ("list", "Newsletter"),
        ("key_hint", "7f3a"),
    ] {
        assert_eq!(left[field], value, "{left}");
    }
    assert!(left["connected_from"].is_string() && left["connected_to"].is_string());
    let done = format!("{settings}/by-hand/{}", left["id"].as_str().unwrap());
    let (status, _) = c.call("employee", Call::delete(&done)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = c.call("admin", Call::delete(&done)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, seen) = c.call("employee", Call::get(settings)).await;
    assert_eq!(seen["by_hand_total"], 0);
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
async fn a_message_ends_the_subscription_and_its_secret_stays_out_of_the_log(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.db, c.shop.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source,
             requested_at, confirmed_at)
         VALUES ($1, 'jana@example.com', 'subscribed', 'cs', $2, 'v1', 'form', '2026-01-01',
             '2026-01-01')",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let mut secret = String::new();
    async {
        let all = json!({"key": KEY, "list_id": 7, "enabled": true});
        let (_, saved) = c.call("admin", Call::patch("/admin/v1/ecomail", all)).await;
        let url = saved["callback_url"].as_str().unwrap();
        let path = url.strip_prefix("https://api.shop.example").unwrap();
        secret = url.rsplit('/').next().unwrap().to_owned();
        let body = json!({"payload": {"email": "jana@example.com", "status": "SUBSCRIBED"}});
        let (status, answer, _) = Call::post(path, body).send(&c.s).await;
        assert_eq!((status, answer), (StatusCode::OK, Value::Null));
        let ecomail = c.s.ecomail.as_ref().unwrap();
        let sync = commerce::marketing::ecomail::exchange::sync;
        sync(&c.db, ecomail, c.shop.tenant).await.unwrap();
    }
    .with_subscriber(subscriber)
    .await;
    let list = Call::get("/admin/v1/subscribers");
    let (_, list) = c.call("employee", list).await;
    assert_eq!(list["items"][0]["status"], "unsubscribed", "{list}");
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("/webhooks/ecomail/{tenant}/{secret}"), "{log}");
    assert!(!log.contains(&secret) && !log.contains(KEY));
}
