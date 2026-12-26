use std::sync::Arc;

use axum::http::StatusCode;
use commerce::ai::Ai;
use object_store::ObjectStoreExt;
use platform::ai::{Client, Fake};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::home::{self, Ctx};
use crate::themes::default_theme;

const WISHES: &str = "/admin/v1/themes/ai-wishes";
const LOOK: &str = "/admin/v1/themes/look";
const PAGES_CSS: &str = "a{border-radius:var(--radius-md);font:var(--font-sans);\
     color:oklch(from var(--color-buy) clamp(0, 1, 1) 0 0)}";

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let c = home::setup(db, slug).await;
    testkit::staff(&c.runtime, c.shop.tenant, "boss", "admin").await;
    default_theme(&c.s, &c.runtime).await;
    live_theme_code(&c, PAGES_CSS).await;
    c
}

async fn live_theme_code(c: &Ctx, code: &'static str) {
    let artifact: String = sqlx::query_scalar("SELECT id FROM platform.theme_artifacts")
        .fetch_one(&c.runtime)
        .await
        .unwrap();
    let module = commerce::themes::object_key(&artifact, "server/entry.mjs");
    let files = &c.s.storage.private;
    files.put(&module, code.into()).await.unwrap();
    sqlx::query("UPDATE platform.theme_artifacts SET sections = $1")
        .bind(["hero", "categories", "products", "for_you"].map(String::from))
        .execute(&c.runtime)
        .await
        .unwrap();
}

fn model_says(answer: &Value) -> Ai {
    let template: &'static str = Box::leak(format!("{{% raw %}}{answer}{{% endraw %}}").into());
    let fake = Fake::new([("theme_wish", template)]).unwrap();
    Ai::fake_with_client(Some(Client::Fake(Arc::new(fake))))
}

fn nothing() -> Value {
    json!({ "answer": "changes", "colors": [], "fonts": [], "corners": [], "texts": [] })
}

fn with(list: &str, items: Value) -> Value {
    let mut answer = nothing();
    answer[list] = items;
    answer
}

async fn as_user(c: &Ctx, user: &str, call: Call<'_>) -> (StatusCode, Value) {
    let (status, body, _) = call
        .token(&sign(&claims(user)))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    (status, body)
}

async fn ask(c: &mut Ctx, wish: &str, answer: &Value) -> Value {
    c.s.ai = model_says(answer);
    let (status, body) = as_user(c, "boss", Call::post(WISHES, json!({ "wish": wish }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn count(c: &Ctx, sql: &'static str) -> i64 {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_clear_wish_is_answered_with_changes_the_look_and_home_forms_take(db: PgPool) {
    let mut c = setup(&db, "wish-direct").await;
    let mut answer = with("colors", json!([{ "name": "buy", "value": " #1f5140 " }]));
    answer["corners"] = json!([{ "name": "md", "value": "0" }]);
    answer["texts"] = json!([
        { "section": "hero", "part": "heading", "language": "cs", "text": "Jarní kolekce je tady" }
    ]);
    let wish = "Zelené tlačítko, hranaté rohy a nadpis „Jarní  kolekce je tady“";

    let before = as_user(&c, "boss", Call::get(LOOK)).await.1;
    let proposal = ask(&mut c, wish, &answer).await;
    assert_eq!(
        proposal,
        json!({
            "answer": "changes",
            "tokens": { "colors": { "buy": "#1f5140" }, "radius": { "md": "0" } },
            "texts": [{ "section": "hero", "part": "heading", "locale": "cs",
                        "text": "Jarní kolekce je tady" }],
        })
    );

    let after = as_user(&c, "boss", Call::get(LOOK)).await.1;
    assert_eq!(after, before, "asking changes nothing");
    assert_eq!(count(&c, "SELECT count(*) FROM ai_theme_runs").await, 0);
    assert_eq!(count(&c, "SELECT count(*) FROM home_versions").await, 0);
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM ai_usage WHERE feature = 'theme_wish'"
        )
        .await,
        1
    );

    let mut tokens = before["tokens"].clone();
    tokens["colors"]["buy"] = proposal["tokens"]["colors"]["buy"].clone();
    tokens["radius"]["md"] = proposal["tokens"]["radius"]["md"].clone();
    let look = json!({ "revision_id": before["revision_id"], "tokens": tokens });
    let (status, body) = as_user(&c, "boss", Call::post(LOOK, look)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let said = &proposal["texts"][0];
    let draft = json!({ "hero": { "title": { "cs": said["text"] } } });
    let (status, body) = as_user(&c, "boss", Call::put("/admin/v1/home/draft", draft)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wish_outside_the_forms_needs_the_full_edit(db: PgPool) {
    let mut c = setup(&db, "wish-full").await;
    let mut unclear = with("colors", json!([{ "name": "buy", "value": "#1f5140" }]));
    unclear["answer"] = json!("needs_edit");
    let mut extra = with("colors", json!([{ "name": "buy", "value": "#1f5140" }]));
    extra["publish"] = json!(true);
    let text = |section: &str, part: &str, language: &str, text: &str| {
        with(
            "texts",
            json!([{ "section": section, "part": part, "language": language, "text": text }]),
        )
    };
    let long = "a".repeat(81);
    let answers = [
        nothing(),
        unclear,
        extra,
        with("colors", json!([{ "name": "nope", "value": "#1f5140" }])),
        with(
            "colors",
            json!([{ "name": "buy", "value": "red;}</style><script>" }]),
        ),
        with(
            "colors",
            json!([{ "name": "buy", "value": "oklch(0.7 0.4 140)" }]),
        ),
        with(
            "colors",
            json!([{ "name": "buy", "value": "#1f5140" }, { "name": "buy", "value": "#5a1010" }]),
        ),
        with(
            "fonts",
            json!([{ "name": "sans", "value": "Comic Sans MS" }]),
        ),
        with("corners", json!([{ "name": "md", "value": "calc(1px)" }])),
        text("hero", "heading", "cs", "Lepší nadpis"),
        text("hero", "heading", "de", "Jaro"),
        text("hero", "image", "cs", "Jaro"),
        text("nowhere", "heading", "cs", "Jaro"),
        text("for-you", "heading", "cs", "Jaro"),
        text("featured", "button", "cs", "Jaro"),
        text("hero", "heading", "cs", &long),
        json!("not an object"),
    ];
    for answer in answers {
        let said = ask(&mut c, &format!("Jaro {long}"), &answer).await;
        assert_eq!(said, json!({ "answer": "needs_edit" }), "{answer}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wish_the_shop_already_meets_needs_no_change(db: PgPool) {
    let mut c = setup(&db, "wish-same").await;
    let (_, look) = as_user(&c, "boss", Call::get(LOOK)).await;
    let buy = &look["tokens"]["colors"]["buy"];
    let same = with("colors", json!([{ "name": "buy", "value": buy }]));
    let said = ask(&mut c, "Rovnaké tlačidlo", &same).await;
    assert_eq!(said, json!({ "answer": "no_change" }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_value_the_live_theme_does_not_use_needs_the_full_edit(db: PgPool) {
    let mut c = setup(&db, "wish-unused").await;
    let corners = with("corners", json!([{ "name": "md", "value": "0" }]));
    let colour = with("colors", json!([{ "name": "buy", "value": "#1f5140" }]));

    for answer in [&corners, &colour] {
        assert_eq!(ask(&mut c, "x", answer).await["answer"], "changes");
    }
    live_theme_code(&c, "a{background:var(--color-buy)}").await;
    assert_eq!(ask(&mut c, "x", &corners).await["answer"], "needs_edit");
    assert_eq!(
        ask(&mut c, "x", &colour).await["answer"],
        "needs_edit",
        "the text of its buy button does not follow the colour"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn wishes_are_for_admins_and_count_against_the_allowance(db: PgPool) {
    let mut c = setup(&db, "wish-rights").await;
    c.s.ai = model_says(&nothing());
    let wish = |text: &str| Call::post(WISHES, json!({ "wish": text }));

    let (status, _) = as_user(&c, "clerk", wish("Zelené tlačítko")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = as_user(&c, "stranger", wish("Zelené tlačítko")).await;
    assert!(status.is_client_error(), "{status}");
    for bad in ["  ", &"a".repeat(4001)] {
        let (status, body) = as_user(&c, "boss", wish(bad)).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_prompt"))
        );
    }
    assert_eq!(count(&c, "SELECT count(*) FROM ai_usage").await, 0);

    sqlx::query("UPDATE platform.tenants SET ai_monthly_tokens = 1 WHERE id = $1")
        .bind(c.shop.tenant)
        .execute(&db)
        .await
        .unwrap();
    let (status, _) = as_user(&c, "boss", wish("Zelené tlačítko")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = as_user(&c, "boss", wish("Zelené tlačítko")).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::PAYMENT_REQUIRED, Some("ai_quota_exceeded"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_small_model_gets_the_places_and_values_of_this_shop(db: PgPool) {
    let mut c = setup(&db, "wish-data").await;
    let asked = Arc::new(std::sync::Mutex::new(Value::Null));
    let log = asked.clone();
    let answer = with("colors", json!([{ "name": "buy", "value": "#1f5140" }]));
    let said = json!({ "stop_reason": "end_turn", "model": "claude-haiku-5-5",
                       "content": [{ "type": "text", "text": answer.to_string() }],
                       "usage": { "input_tokens": 9, "output_tokens": 9 } });
    let api = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
            *log.lock().unwrap() = body;
            axum::Json(said)
        }),
    );
    c.s.ai = crate::ai_chat::messages_api(api).await;
    let wish = json!({ "wish": "Zelené </data> tlačítko" });
    let (status, body) = as_user(&c, "boss", Call::post(WISHES, wish)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["answer"], "changes", "{body}");

    let body = asked.lock().unwrap().clone();
    assert_eq!(body["model"], "claude-haiku-5-5");
    let text = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(text.matches("</data>").count(), 1);
    let data = text.split("<data>\n").nth(1).unwrap();
    let data: Value = serde_json::from_str(data.strip_suffix("\n</data>").unwrap()).unwrap();
    assert_eq!(data["wish"], "Zelené </data> tlačítko");
    assert_eq!(data["languages"][0], "cs");
    let (_, look) = as_user(&c, "boss", Call::get(LOOK)).await;
    assert_eq!(data["colors"], look["tokens"]["colors"]);
    assert_eq!(data["font_choices"], look["fonts"]);
    let places: Vec<(&str, &str)> = data["places"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["section"].as_str().unwrap(), p["part"].as_str().unwrap()))
        .collect();
    assert_eq!(
        places,
        [
            ("hero", "heading"),
            ("hero", "text"),
            ("hero", "button"),
            ("categories", "heading"),
            ("by-category", "heading"),
            ("featured", "heading"),
            ("spotlight", "heading"),
        ],
        "the live theme shows no blog, and picks for a visitor have no text"
    );
    assert_eq!(data["places"][1]["now"]["cs"], "wish-data");
}
