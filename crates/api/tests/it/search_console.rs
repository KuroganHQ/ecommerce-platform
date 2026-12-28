use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::{get, post};
use platform::config::{AppEnv, SearchConsoleConfig};
use serde_json::json;
use sqlx::PgPool;

use crate::common::*;

const PATH: &str = "/admin/v1/search-console";
const KEY: &str = include_str!("../../../../fixtures/search-console/test-key.pem");

async fn google() -> commerce::search_console::SearchConsole {
    let app = axum::Router::new()
        .route(
            "/token",
            post(|| async { axum::Json(json!({ "access_token": "t" })) }),
        )
        .route(
            "/v3/sites/{site}",
            get(|| async { axum::Json(json!({ "permissionLevel": "siteRestrictedUser" })) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let env = move |key: &str| match key {
        "SEARCH_CONSOLE_EMAIL" => Some("reader@platform.example".to_owned()),
        "SEARCH_CONSOLE_PRIVATE_KEY" => Some(KEY.to_owned()),
        "SEARCH_CONSOLE_API_URL" => Some(format!("{base}/v3")),
        "SEARCH_CONSOLE_TOKEN_URL" => Some(format!("{base}/token")),
        _ => None,
    };
    let config = SearchConsoleConfig::from_lookup(&env, AppEnv::Dev).unwrap();
    commerce::search_console::SearchConsole::new(&config.unwrap()).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn admins_connect_and_staff_only_look(db: PgPool) {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "gsc").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    let (boss, clerk) = (sign(&claims("boss")), sign(&claims("clerk")));
    let mut s = state(runtime, &jwks, Duration::from_secs(30));
    let body = json!({ "property": "https://gsc.localhost/" });

    let calls = |token| {
        [
            Call::get(PATH).token(token).tenant(shop.tenant),
            Call::put(PATH, body.clone())
                .token(token)
                .tenant(shop.tenant),
            Call::delete(PATH).token(token).tenant(shop.tenant),
        ]
    };
    for call in calls(&boss) {
        let (status, _, _) = call.send(&s).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "no key, no feature");
    }
    let (_, me, _) = Call::get("/admin/v1/me").token(&boss).send(&s).await;
    assert_eq!(me["search_console"], false);

    s.search_console = Some(google().await);
    let (_, me, _) = Call::get("/admin/v1/me").token(&clerk).send(&s).await;
    assert_eq!(me["search_console"], true);
    let mut answers = vec![];
    for call in calls(&clerk) {
        answers.push(call.send(&s).await.0);
    }
    assert_eq!(
        answers,
        [StatusCode::OK, StatusCode::FORBIDDEN, StatusCode::FORBIDDEN]
    );
    let [look, connect, disconnect] = calls(&boss);
    let (status, view, _) = connect.send(&s).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["connection"]["property"], "https://gsc.localhost/");
    assert_eq!(view["account"], "reader@platform.example");
    assert!(!view.to_string().contains("PRIVATE KEY"));
    assert_eq!(disconnect.send(&s).await.0, StatusCode::NO_CONTENT);
    let (_, view, _) = look.send(&s).await;
    assert!(view["connection"].is_null(), "{view}");
}
