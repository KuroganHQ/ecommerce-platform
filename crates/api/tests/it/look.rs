use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::home::{self, Ctx};
use crate::themes::default_theme;

const LOOK: &str = "/admin/v1/themes/look";
const VERSIONS: &str = "/admin/v1/themes/look/versions";

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let c = home::setup(db, slug).await;
    testkit::staff(&c.runtime, c.shop.tenant, "boss", "admin").await;
    default_theme(&c.s, &c.runtime).await;
    c
}

async fn as_user(c: &Ctx, user: &str, call: Call<'_>) -> (StatusCode, Value) {
    let (status, body, _) = call
        .token(&sign(&claims(user)))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    (status, body)
}

async fn editor(c: &Ctx) -> Value {
    let (status, body) = as_user(c, "clerk", Call::get(LOOK)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn with_buy(editor: &Value, buy: &str) -> Value {
    let mut tokens = editor["tokens"].clone();
    tokens["colors"]["buy"] = json!(buy);
    json!({ "revision_id": editor["revision_id"], "version": editor["version"], "tokens": tokens })
}

async fn shop_tokens(c: &Ctx) -> Value {
    let (status, body, _) = Call::get("/storefront/v1/shop")
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["tokens"].clone()
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_admin_publishes_a_colour_without_a_theme_build_and_takes_it_back(db: PgPool) {
    let c = setup(&db, "look-publish").await;
    let before = shop_tokens(&c).await;

    let change = with_buy(&editor(&c).await, "#7a1f1f");
    let (status, body) = as_user(&c, "boss", Call::post(LOOK, change)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let after = shop_tokens(&c).await;
    assert_eq!(after["colors"]["buy"], "#7a1f1f");
    assert_eq!(after["fonts"], before["fonts"]);

    let (status, list) = as_user(&c, "clerk", Call::get(VERSIONS)).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let seen: Vec<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["number"].as_i64(), v["live"].as_bool()))
        .collect();
    assert_eq!(seen, [(Some(2), Some(true)), (Some(1), Some(false))]);
    assert!(list["items"][0]["author_email"].is_string());
    assert!(list["items"][1]["author_email"].is_null());

    let first = list["items"][1]["id"].as_str().unwrap();
    let undo = format!("{VERSIONS}/{first}/restore");
    let (status, body) = as_user(&c, "boss", Call::post(&undo, json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(shop_tokens(&c).await, before);
}
