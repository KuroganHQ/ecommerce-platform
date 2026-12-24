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

async fn refused(c: &Ctx, user: &str, body: Value) -> (StatusCode, String, String) {
    let (status, body) = as_user(c, user, Call::post(LOOK, body)).await;
    let text = |key: &str| body[key].as_str().unwrap_or_default().to_owned();
    (status, text("code"), text("detail"))
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_look_is_refused_when_it_is_unreadable_unlisted_or_out_of_date(db: PgPool) {
    let c = setup(&db, "look-refused").await;
    let before = shop_tokens(&c).await;
    let start = editor(&c).await;
    let good = with_buy(&start, "#7a1f1f");

    let (status, ..) = refused(&c, "clerk", good.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, code, detail) = refused(&c, "boss", with_buy(&start, "#309900")).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, "unreadable_look")
    );
    assert!(detail.contains("buy-label on buy is 3.70:1"), "{detail}");

    for (group, key, value) in [
        ("colors", "buy", "red;}</style><script>"),
        ("colors", "buy", "url(//evil.example)"),
        ("colors", "buy", "oklch(1.2.3 0 0)"),
        ("colors", "extra", "#000000"),
        ("fonts", "sans", "Comic Sans MS"),
        ("fonts", "sans", "Arial, \"Open"),
        ("radius", "md", "1em"),
    ] {
        let mut input = good.clone();
        input["tokens"][group][key] = json!(value);
        let (status, code, _) = refused(&c, "boss", input).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, "invalid_look"),
            "{value}"
        );
    }
    assert_eq!(shop_tokens(&c).await, before);

    let (status, body) = as_user(&c, "boss", Call::post(LOOK, good.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, code, _) = refused(&c, "boss", good).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::CONFLICT, "look_changed")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shop_neither_sees_nor_restores_a_look(db: PgPool) {
    let c = setup(&db, "look-mine").await;
    let other = testkit::storefront::shop(&c.runtime, "look-other").await;
    testkit::staff(&c.runtime, other.tenant, "stranger", "owner").await;
    let change = with_buy(&editor(&c).await, "#7a1f1f");
    let (status, body) = as_user(&c, "boss", Call::post(LOOK, change)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, list) = as_user(&c, "clerk", Call::get(VERSIONS)).await;

    let stranger = sign(&claims("stranger"));
    let theirs = |call: Call<'static>| call.token(&stranger).tenant(other.tenant);
    let (status, body, _) = theirs(Call::get(VERSIONS)).send(&c.s).await;
    assert_eq!((status, body), (StatusCode::OK, json!({ "items": [] })));
    let uri = format!(
        "{VERSIONS}/{}/restore",
        list["items"][0]["id"].as_str().unwrap()
    );
    let (status, ..) = Call::post(&uri, json!({}))
        .token(&stranger)
        .tenant(other.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "it has no live theme");
}
