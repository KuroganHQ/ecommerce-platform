use axum::http::StatusCode;
use object_store::ObjectStoreExt;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::experiments::publish_cookie_page;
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
    assert!(
        detail.contains("buy-label on buy is 3.70:1, below 4.5:1"),
        "{detail}"
    );

    for (group, key, value) in [
        ("colors", "buy", "red;}</style><script>"),
        ("colors", "buy", "url(//evil.example)"),
        ("colors", "buy", "oklch(1.2.3 0 0)"),
        ("colors", "buy", "oklch(0.35\r\n0.1 25)"),
        ("colors", "buy", "oklch(0.35\n0.1 25)"),
        ("colors", "buy", "oklch(0.35\t0.1 25)"),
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

#[sqlx::test(migrations = "../../migrations")]
async fn the_edge_gets_a_saved_look_with_its_theme_version_only(db: PgPool) {
    let c = setup(&db, "look-edge").await;
    let internal = async |uri: String| {
        let (status, body, _) = Call::get(&uri).token(SERVICE_TOKEN).send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let live = "/internal/v1/resolve?host=look-edge.localhost";
    assert!(internal(live.into()).await["look"].is_null());

    let start = editor(&c).await;
    let change = with_buy(&start, "#7a1f1f");
    let (status, body) = as_user(&c, "boss", Call::post(LOOK, change)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        internal(live.into()).await["look"]["colors"]["buy"],
        "#7a1f1f"
    );

    let preview = async |revision: &str| {
        let uri = format!("/admin/v1/themes/revisions/{revision}/preview");
        let (status, link) = as_user(&c, "clerk", Call::post(&uri, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{link}");
        let url = link["url"].as_str().unwrap();
        let (host, token) = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once("/?preview_token="))
            .unwrap();
        internal(format!(
            "/internal/v1/previews/resolve?host={host}&token={token}"
        ))
        .await["site"]["look"]
            .clone()
    };
    let shown = preview(start["revision_id"].as_str().unwrap()).await;
    assert_eq!(shown["colors"]["buy"], "#7a1f1f");

    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let other: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO theme_revisions (tenant_id, number, artifact_id, origin, change, source_key,
                                      status, created_by)
         SELECT tenant_id, number + 1, artifact_id, 'custom', 'upload', 'x', 'ready', 'o'
         FROM theme_revisions RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(preview(&other.to_string()).await.is_null());
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_see_how_the_live_theme_uses_the_look(db: PgPool) {
    let c = setup(&db, "look-usage").await;
    let artifact: String = sqlx::query_scalar("SELECT id FROM platform.theme_artifacts")
        .fetch_one(&c.runtime)
        .await
        .unwrap();
    let module = commerce::themes::object_key(&artifact, "server/entry.mjs");
    let usage = async || {
        let (status, body) = as_user(&c, "clerk", Call::get("/admin/v1/themes/look/usage")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["usage"].clone()
    };
    let files = &c.s.storage.private;

    let old = "a{--radius-md:1px;border-radius:var(--radius-md-x);background:var(--color-buy);\
               font:var( --font-sans, Arial)}";
    files.put(&module, old.into()).await.unwrap();
    let expected = json!({ "unused": ["radius.md"], "fixed_buy_label": true });
    assert_eq!(usage().await, expected);

    let new = "a{color:oklch(from var(--color-buy) clamp(0, (.6 - l) * 1000, 1) 0 0)}";
    files.put(&module, new.into()).await.unwrap();
    let expected = json!({ "unused": ["fonts.sans", "radius.md"], "fixed_buy_label": false });
    assert_eq!(usage().await, expected);

    files.delete(&module).await.unwrap();
    assert_eq!(usage().await, Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn colours_no_longer_start_a_theme_build(db: PgPool) {
    let c = setup(&db, "look-no-build").await;
    let tokens = editor(&c).await["tokens"].clone();
    let old = Call::post(
        "/admin/v1/themes/revisions/tokens",
        json!({ "tokens": tokens }),
    );
    let (status, _) = as_user(&c, "boss", old).await;
    assert!(status.is_client_error(), "{status}");
    let builds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue.jobs WHERE kind = 'themes.build'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(builds, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_colour_is_tested_beside_the_live_look_and_the_winner_can_be_taken_back(db: PgPool) {
    let c = setup(&db, "look-ab").await;
    publish_cookie_page(&c.runtime, c.shop.tenant).await;
    let resolved = async || {
        let (status, body, _) = Call::get("/internal/v1/resolve?host=look-ab.localhost")
            .token(SERVICE_TOKEN)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let before = resolved().await;
    let live = editor(&c).await["tokens"].clone();

    let new = json!({
        "name": "buy-colour",
        "change": { "kind": "look", "look": with_buy(&editor(&c).await, "#7a1f1f") },
    });
    let (status, draft) = as_user(&c, "boss", Call::post("/admin/v1/experiments", new)).await;
    assert_eq!(status, StatusCode::CREATED, "{draft}");
    assert_eq!(
        draft["change"],
        json!({ "kind": "look", "tokens": { "colors": { "buy": "#7a1f1f" } } })
    );
    assert!(resolved().await["experiment"].is_null(), "a draft");

    let one = format!("/admin/v1/experiments/{}", draft["id"].as_str().unwrap());
    let act = async |what: &str| {
        as_user(&c, "boss", Call::post(&format!("{one}/{what}"), json!({}))).await
    };
    let (status, body) = act("start").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let running = resolved().await;
    assert_eq!(running["look"], before["look"], "the control");
    let mut tested = live.clone();
    tested["colors"]["buy"] = json!("#7a1f1f");
    assert_eq!(
        running["experiment"]["theme_arm"],
        json!({
            "arm": "variant",
            "artifact": before["theme_artifact"],
            "look": tested,
            "look_test": true,
        })
    );

    let (status, body) = act("promote").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["status"], &body["stop_reason"]),
        (&json!("stopped"), &json!("promoted"))
    );
    assert_eq!(shop_tokens(&c).await, tested);

    let (_, list) = as_user(&c, "clerk", Call::get(VERSIONS)).await;
    let first = list["items"][1]["id"].as_str().unwrap();
    let undo = format!("{VERSIONS}/{first}/restore");
    let (status, body) = as_user(&c, "boss", Call::post(&undo, json!({}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(shop_tokens(&c).await, live);
}
