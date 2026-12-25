//! Carrier modules through the HTTP API: a shop saves its account, checks it at the carrier
//! (a stand-in here), switches the carrier on and off, and what that does to its orders.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;

use crate::common::*;

const GOOD: &str = "0123456789abcdef0123456789abcdef";
const WRONG: &str = "ffffffffffffffffffffffffffffffff";

struct Ctx {
    s: api::AppState,
    shop: Shop,
    owner: String,
    _jwks: Jwks,
}

/// Packeta and PPL as their documentation describes them, for one good account each.
async fn carrier_stand_in() -> String {
    let packeta = |body: String| async move {
        if !body.contains(&format!("<apiPassword>{GOOD}</apiPassword>")) {
            return "<response><status>fault</status><fault>IncorrectApiPasswordFault</fault>\
                    <string>Incorrect API password</string></response>";
        }
        "<response><status>fault</status><fault>PacketIdFault</fault>\
         <string>Unknown packet</string></response>"
    };
    let ppl_token = |body: String| async move {
        if body.contains("client_secret=good-secret") {
            Ok(axum::Json(
                json!({"access_token": "ppl-token", "expires_in": 1800}),
            ))
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    };
    let router = axum::Router::new()
        .route("/packeta", axum::routing::post(packeta))
        .route("/ppl/login/getAccessToken", axum::routing::post(ppl_token));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn carriers_at(url: &str) -> commerce::carriers::Carriers {
    commerce::carriers::Carriers::new(
        format!("{url}/packeta"),
        format!("{url}/validate"),
        format!("{url}/ppl"),
        Some(Arc::new(SecretBox::new(&[5; 32]))),
    )
    .unwrap()
}

/// A shop that has not set up any carrier yet.
async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "modules").await;
    let mut s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    s.carriers = Some(carriers_at(&carrier_stand_in().await));
    testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
    let c = Ctx {
        s,
        shop,
        owner: sign(&claims("owner")),
        _jwks: jwks,
    };
    for carrier in ["packeta", "ppl"] {
        let path = format!("/admin/v1/carriers/{carrier}");
        assert_eq!(c.admin(Call::delete(&path)).await.0, StatusCode::NO_CONTENT);
    }
    c
}

impl Ctx {
    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.owner)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn module(&self, key: &str) -> Value {
        let (status, body) = self.admin(Call::get("/admin/v1/modules")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap();
        items.iter().find(|m| m["key"] == key).unwrap().clone()
    }

    async fn save(&self, carrier: &str, settings: Value) -> (StatusCode, Value) {
        let path = format!("/admin/v1/modules/{carrier}/account");
        self.admin(Call::put(&path, json!({ "settings": settings })))
            .await
    }

    async fn check(&self, carrier: &str) -> Value {
        let path = format!("/admin/v1/modules/{carrier}/check");
        let (status, body) = self.admin(Call::post(&path, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["check"].clone()
    }

    async fn switch(&self, carrier: &str, on: bool) -> (StatusCode, Value) {
        let path = format!("/admin/v1/modules/{carrier}/enabled");
        self.admin(Call::put(&path, json!({ "enabled": on }))).await
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_carrier_is_switched_on_only_after_a_passed_check_of_its_present_account(db: PgPool) {
    let c = setup(db).await;
    let packeta = c.module("packeta").await;
    assert_eq!(packeta["group"], "delivery");
    assert_eq!(
        packeta["services"],
        json!(["packeta_pickup", "packeta_home"])
    );
    assert_eq!(packeta["set_up"], false);
    assert_eq!(packeta["check"], Value::Null);
    assert_eq!(packeta["enabled"], false);
    let refused = |answer: (StatusCode, Value)| {
        assert_eq!(answer.0, StatusCode::CONFLICT, "{}", answer.1);
        answer.1["code"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        refused(c.switch("packeta", true).await),
        "carrier_not_configured"
    );

    let account = |password: &str| json!({"api_password": password, "sender_label": "Demo"});
    let (status, saved) = c.save("packeta", account(WRONG)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["set_up"], true);
    assert_eq!(
        refused(c.switch("packeta", true).await),
        "carrier_not_checked"
    );
    assert_eq!(c.check("packeta").await["result"], "refused");
    assert_eq!(
        refused(c.switch("packeta", true).await),
        "carrier_not_checked"
    );

    c.save("packeta", account(GOOD)).await;
    let check = c.check("packeta").await;
    assert_eq!(check["result"], "passed");
    assert!(check["at"].is_string());
    let (status, on) = c.switch("packeta", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));

    c.switch("packeta", false).await;
    c.save("packeta", account(WRONG)).await;
    assert_eq!(c.module("packeta").await["check"], Value::Null);
    assert_eq!(
        refused(c.switch("packeta", true).await),
        "carrier_not_checked"
    );
}
