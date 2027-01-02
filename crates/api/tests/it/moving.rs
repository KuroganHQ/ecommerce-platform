//! Moving a shop through the router: who may, whose it is, and what an answer never holds.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use serde_json::json;
use sqlx::PgPool;
use testkit::storefront::Shop;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    other: Shop,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "novy").await;
    let other = testkit::storefront::shop(&runtime, "cizi").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    testkit::staff(&runtime, other.tenant, "stranger", "owner").await;
    Ctx {
        s: state(runtime, &jwks, Duration::from_secs(30)),
        shop,
        other,
        _jwks: jwks,
    }
}

fn call_of<'a>(method: &Method, uri: &'a str, body: Option<serde_json::Value>) -> Call<'a> {
    let body = body.unwrap_or_else(|| json!({}));
    match *method {
        Method::POST => Call::post(uri, body),
        Method::PUT => Call::put(uri, body),
        Method::DELETE => Call::delete(uri),
        _ => Call::get(uri),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_move_belongs_to_the_owner_of_one_shop(db: PgPool) {
    let c = setup(db).await;
    let (boss, clerk, stranger) = (
        sign(&claims("boss")),
        sign(&claims("clerk")),
        sign(&claims("stranger")),
    );
    let body = json!({
        "platform": "shoptet", "way": "files", "address": "www.stary.example",
        "market_id": c.shop.cz,
    });
    let (status, m, _) = Call::post("/admin/v1/moves", body.clone())
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{m}");
    assert_eq!(m["address"], "stary.example");
    let id = m["id"].as_str().unwrap().to_owned();
    let at = |rest: &str| format!("/admin/v1/moves/{id}{rest}");
    let all = [
        (Method::GET, "/admin/v1/moves".to_owned(), None),
        (Method::POST, "/admin/v1/moves".to_owned(), Some(body)),
        (Method::GET, at(""), None),
        (
            Method::POST,
            at("/files/products"),
            Some(json!({ "name": "a.csv", "size": 5 })),
        ),
        (Method::DELETE, at("/files/products"), None),
        (Method::POST, at("/files/products/check"), Some(json!({}))),
        (Method::PUT, at("/access"), Some(json!({ "values": {} }))),
        (Method::POST, at("/read"), Some(json!({}))),
        (Method::POST, at("/write"), None),
        (Method::POST, at("/resume"), None),
        (Method::POST, at("/cancel"), None),
        (Method::POST, at("/pictures/retry"), None),
    ];
    for (method, path, body) in &all {
        let call = async |tenant, token: &str| {
            let call = call_of(method, path, body.clone());
            call.tenant(tenant).token(token).send(&c.s).await
        };
        let (status, answer, _) = call(c.shop.tenant, &clerk).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
        let (status, answer, _) = call(c.shop.tenant, &stranger).await;
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "{method} {path}: {answer}"
        );
        if path.contains(&id) {
            let (status, answer, _) = call(c.other.tenant, &stranger).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {answer}");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn files_and_links_go_in_and_never_out(db: PgPool) {
    let c = setup(db).await;
    let boss = sign(&claims("boss"));
    let call = async |method: Method, path: String, body: serde_json::Value| {
        let call = call_of(&method, &path, Some(body));
        call.tenant(c.shop.tenant).token(&boss).send(&c.s).await
    };
    let (_, m, _) = call(
        Method::POST,
        "/admin/v1/moves".into(),
        json!({
            "platform": "shoptet", "way": "files", "address": "stary.example",
            "market_id": c.shop.cz,
        }),
    )
    .await;
    let id = m["id"].as_str().unwrap().to_owned();
    let at = |rest: &str| format!("/admin/v1/moves/{id}{rest}");

    let csv = "code;name;price\nH-1;Hrnek;290\n";
    let file = json!({ "name": "produkty.csv", "size": csv.len() });
    let (status, answer, _) = call(Method::POST, at("/files/products"), file.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(
        answer["upload"]["url"]
            .as_str()
            .unwrap()
            .contains("move-uploads/")
    );
    let (status, answer, _) = call(Method::POST, at("/files/products/check"), json!({})).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::CONFLICT, &json!("upload_missing"))
    );
    let key = Path::from(format!("move-uploads/{}/{id}/products", c.shop.tenant));
    c.s.storage.private.put(&key, csv.into()).await.unwrap();
    let (status, answer, _) = call(Method::POST, at("/files/products/check"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["files"]["products"]["columns"]["price"], "price");
    for kind in ["passwords", "..%2F..%2Foriginals"] {
        let (status, _, _) = call(Method::POST, at(&format!("/files/{kind}")), file.clone()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{kind}");
    }

    let link = "https://stary.example/export/orders.csv?hash=tajne123";
    let access = json!({ "values": { "orders": link } });
    let (status, answer, _) = call(Method::PUT, at("/access"), access).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["access"], json!(["orders"]));
    assert!(!answer.to_string().contains("tajne123"));
    let inside = json!({ "values": { "orders": "https://169.254.169.254/latest" } });
    let (status, answer, _) = call(Method::PUT, at("/access"), inside).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid_link"))
    );

    let (status, answer, _) = call(Method::POST, at("/write"), json!({})).await;
    assert_eq!(
        (status, &answer["code"]),
        (StatusCode::CONFLICT, &json!("move_not_ready"))
    );
    let (status, answer, _) =
        call(Method::POST, at("/read"), json!({ "parts": ["products"] })).await;
    assert_eq!(
        (status, &answer["status"]),
        (StatusCode::ACCEPTED, &json!("reading"))
    );
}
