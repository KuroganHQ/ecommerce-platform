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
const CHANGES: &str = "/admin/v1/themes/direct-changes";
const UNDO: &str = "/admin/v1/themes/direct-changes/undo";
const DRAFT: &str = "/admin/v1/home/draft";
const PAGES_CSS: &str = "a{border-radius:var(--radius-md);font:var(--font-sans);\
     color:oklch(from var(--color-buy) clamp(0, 1, 1) 0 0)}";

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let c = home::setup(db, slug).await;
    for admin in ["boss", "partner"] {
        testkit::staff(&c.runtime, c.shop.tenant, admin, "admin").await;
    }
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
    let wish = "Zelené tlačítko, hranaté rohy a nadpis „JARNÍ  kolekce je Tady“";

    let before = as_user(&c, "boss", Call::get(LOOK)).await.1;
    let proposal = ask(&mut c, wish, &answer).await;
    assert_eq!(
        proposal,
        json!({
            "answer": "changes",
            "made_for": { "theme": before["revision_id"], "look": null, "home": null },
            "tokens": { "colors": { "buy": "#1f5140" }, "radius": { "md": "0" } },
            "texts": [{ "section": "hero", "part": "heading", "locale": "cs",
                        "text": "JARNÍ  kolekce je Tady" }],
        }),
        "in the merchant's own letters and spaces"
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
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_text_is_taken_as_written_or_left_to_the_full_edit(db: PgPool) {
    let mut c = setup(&db, "wish-quoted").await;
    for (wish, said, taken) in [
        (
            r#"Set the headline to "SUMMER  SALE""#,
            "Summer Sale",
            Some("SUMMER  SALE"),
        ),
        (
            "Pro léto dej nadpis „LETNÍ  výprodej“",
            "Letní výprodej",
            Some("LETNÍ  výprodej"),
        ),
        (
            r#"Change "SUMMER sale" to "Summer Sale""#,
            "Summer Sale",
            Some("Summer Sale"),
        ),
        ("Set the homepage headline to Home", "Home", Some("Home")),
        (
            r#"The text of the buy button should be "Buy""#,
            "Buy",
            Some("Buy"),
        ),
        (
            "For the Valentine's Sale, set the headline to 'VALENTINE'S  SALE'",
            "Valentine's Sale",
            None,
        ),
        (
            "Change the headline from “Summer Sale” to SUMMER SALE",
            "SUMMER SALE",
            None,
        ),
        (
            r#"For the Summer Sale, set the headline to "SUMMER  SALE""#,
            "Summer Sale",
            None,
        ),
    ] {
        let new = json!({ "section": "hero", "part": "heading", "language": "cs", "text": said });
        let proposal = ask(&mut c, wish, &with("texts", json!([new]))).await;
        match taken {
            Some(taken) => assert_eq!(proposal["texts"][0]["text"], json!(taken), "{wish}"),
            None => assert_eq!(proposal, json!({ "answer": "needs_edit" }), "{wish}"),
        }
    }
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

fn text(part: &str, text: &str) -> Value {
    json!({ "section": "hero", "part": part, "locale": "cs", "text": text })
}

fn colour(buy: &str) -> Value {
    json!({ "colors": { "buy": buy } })
}

async fn change(c: &Ctx, tokens: Value, texts: Value) -> Value {
    let (_, look) = as_user(c, "boss", Call::get(LOOK)).await;
    let (_, home) = as_user(c, "boss", Call::get("/admin/v1/home")).await;
    let now = json!({ "theme": look["revision_id"], "look": look["version"],
                      "home": home["revision"]["live"] });
    json!({ "made_for": now, "tokens": tokens, "texts": texts })
}

async fn publish(c: &Ctx, change: &Value) -> Value {
    let (status, made) = as_user(c, "boss", Call::post(CHANGES, change.clone())).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    made
}

async fn refused(c: &Ctx, uri: &str, body: &Value) -> (StatusCode, String) {
    let (status, said) = as_user(c, "boss", Call::post(uri, body.clone())).await;
    (status, said["code"].as_str().unwrap_or_default().to_owned())
}

fn changed_since() -> (StatusCode, String) {
    (StatusCode::CONFLICT, "shop_changed".into())
}

async fn shoppers_see(c: &Ctx) -> (Value, Value) {
    let get = async |uri: &str| {
        let (status, body, _) = Call::get(uri)
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", c.shop.cz.to_string())
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    (
        get("/storefront/v1/shop").await["tokens"].clone(),
        get("/storefront/v1/pages/home").await["hero"].clone(),
    )
}

async fn colleague_drafts(c: &Ctx, title: &str) -> Value {
    let draft = json!({ "hero": { "title": { "cs": title } } });
    let (status, body) = as_user(c, "clerk", Call::put(DRAFT, draft)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["id"].clone()
}

async fn draft(c: &Ctx) -> Value {
    let (_, home) = as_user(c, "clerk", Call::get("/admin/v1/home")).await;
    home["draft"].clone()
}

async fn partner_publishes_a_text(c: &Ctx, title: &str) {
    let id = colleague_drafts(c, title).await;
    let publish = Call::post("/admin/v1/home/publish", json!({ "draft": id }));
    let (status, body) = as_user(c, "partner", publish).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

async fn partner_publishes_a_colour(c: &Ctx, buy: &str) {
    let (_, look) = as_user(c, "partner", Call::get(LOOK)).await;
    let mut tokens = look["tokens"].clone();
    tokens["colors"]["buy"] = json!(buy);
    let look = json!({ "revision_id": look["revision_id"], "version": look["version"],
                       "tokens": tokens });
    let (status, body) = as_user(c, "partner", Call::post(LOOK, look)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

async fn another_theme_goes_live(c: &Ctx) -> Value {
    let (_, before) = as_user(c, "boss", Call::get(LOOK)).await;
    let id = "d0000000000000000000000000000002";
    let (_, look) = as_user(c, "boss", Call::get(LOOK)).await;
    commerce::themes::register_artifact(
        &c.runtime,
        &c.s.storage,
        id,
        commerce::themes::ArtifactKind::Theme,
        Some(&look["tokens"]),
        crate::themes::artifact_files(id),
    )
    .await
    .unwrap();
    commerce::themes::publish_default(&c.runtime, "platform", id)
        .await
        .unwrap();
    before["revision_id"].clone()
}

async fn back_to_theme(c: &Ctx, revision: &Value) {
    let uri = format!(
        "/admin/v1/themes/revisions/{}/publish",
        revision.as_str().unwrap()
    );
    let (status, body) = as_user(c, "boss", Call::post(&uri, json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_goes_live_whole_beside_a_colleagues_draft_and_comes_back_alone(db: PgPool) {
    let c = setup(&db, "direct-whole").await;
    let untouched = shoppers_see(&c).await;
    colleague_drafts(&c, "Rozepsáno").await;
    let written = draft(&c).await;

    let first = change(&c, colour("#1f5140"), json!([])).await;
    publish(&c, &first).await;
    let green = shoppers_see(&c).await;
    assert_eq!(green.0["colors"]["buy"], "#1f5140");
    assert_eq!(green.1, untouched.1);

    let mixed = change(
        &c,
        json!({ "colors": { "buy": "#5a1010" }, "radius": { "md": "0" } }),
        json!([text("heading", "Jaro"), text("button", "Vybrat")]),
    )
    .await;
    let made = publish(&c, &mixed).await;
    let (look, hero) = shoppers_see(&c).await;
    assert_eq!(
        (&look["colors"]["buy"], &look["radius"]["md"]),
        (&json!("#5a1010"), &json!("0"))
    );
    assert_eq!(
        (&hero["title"], &hero["cta"]["label"]),
        (&json!("Jaro"), &json!("Vybrat"))
    );
    let (_, home) = as_user(&c, "boss", Call::get("/admin/v1/home")).await;
    assert_eq!(
        home["hero"]["title"]["sk"], home["standard"]["title"]["sk"],
        "the built-in one stays"
    );

    let (status, body) = as_user(&c, "boss", Call::post(UNDO, made.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        shoppers_see(&c).await,
        green,
        "the earlier wish stays, both halves of this one are gone"
    );
    assert_eq!(refused(&c, UNDO, &made).await, changed_since());

    let mut left = draft(&c).await;
    assert_eq!(left["live_changed"], true, "its editor is told");
    left["live_changed"] = json!(false);
    assert_eq!(left, written, "the colleague's draft is as it was");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_section_text_changes_its_place_and_nothing_else(db: PgPool) {
    let c = setup(&db, "direct-section").await;
    let story = json!({
        "id": "s-story", "type": "text_picture",
        "heading": { "cs": "O nás", "sk": "O nás" },
        "text": { "cs": "Šijeme.", "sk": "Šijeme." },
        "button": { "label": { "cs": "Více", "sk": "Viac" }, "href": "/pages/o-nas" },
    });
    let page = json!({ "hero": { "subtitle": { "cs": "Trička" } }, "sections": [&story] });
    let (_, saved) = as_user(&c, "clerk", Call::put(DRAFT, page)).await;
    let live = Call::post("/admin/v1/home/publish", json!({ "draft": saved["id"] }));
    let (status, body) = as_user(&c, "clerk", live).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let at = |part: &str, locale: &str, text: &str| json!({ "section": "s-story", "part": part, "locale": locale, "text": text });
    let texts = json!([
        at("button", "cs", "Číst dál"),
        at("text", "sk", "Šijeme v Žiline.\nUž desať rokov."),
    ]);
    publish(&c, &change(&c, json!({}), texts).await).await;

    let mut expected = story;
    expected["button"]["label"]["cs"] = json!("Číst dál");
    expected["text"]["sk"] = json!("Šijeme v Žiline.\nUž desať rokov.");
    expected["image_side"] = json!("right");
    let (_, home) = as_user(&c, "boss", Call::get("/admin/v1/home")).await;
    assert_eq!(home["sections"], json!([expected]));
    assert_eq!(home["hero"], json!({ "subtitle": { "cs": "Trička" } }));

    let german = json!([{ "section": "s-story", "part": "heading", "locale": "de",
                            "text": "Über uns" }]);
    let (status, code) = refused(&c, CHANGES, &change(&c, json!({}), german).await).await;
    assert_eq!(
        (status, code.as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, "invalid_home"),
        "a language the section does not have"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_made_for_another_moment_of_the_shop_is_refused(db: PgPool) {
    let c = setup(&db, "direct-since").await;
    let mixed = async || change(&c, colour("#1f5140"), json!([text("heading", "Jaro")])).await;

    let before_a_colour = mixed().await;
    partner_publishes_a_colour(&c, "#5a1010").await;
    let before_a_text = mixed().await;
    partner_publishes_a_text(&c, "Od kolegyně").await;
    let before_a_theme = mixed().await;
    another_theme_goes_live(&c).await;
    colleague_drafts(&c, "Rozepsáno").await;

    let (seen, written) = (shoppers_see(&c).await, draft(&c).await);
    for old in [&before_a_colour, &before_a_text, &before_a_theme] {
        assert_eq!(refused(&c, CHANGES, old).await, changed_since(), "{old}");
    }
    assert_eq!(shoppers_see(&c).await, seen);
    assert_eq!(draft(&c).await, written);
    publish(&c, &mixed().await).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn half_of_a_change_never_goes_live(db: PgPool) {
    let c = setup(&db, "direct-half").await;
    colleague_drafts(&c, "Rozepsáno").await;
    let (seen, written) = (shoppers_see(&c).await, draft(&c).await);
    let good = json!([text("heading", "Jaro")]);
    let long = "a".repeat(81);
    for (tokens, texts, why) in [
        (colour("#309900"), good.clone(), "unreadable_look"),
        (
            json!({ "colors": { "nope": "#1f5140" } }),
            good.clone(),
            "invalid_look",
        ),
        (
            colour("#1f5140"),
            json!([text("heading", &long)]),
            "invalid_home",
        ),
        (
            colour("#1f5140"),
            json!([text("heading", "Jaro"), { "section": "gone", "part": "heading",
                                              "locale": "cs", "text": "x" }]),
            "invalid_home",
        ),
        (json!({}), json!([]), "nothing_to_publish"),
    ] {
        let (status, code) = refused(&c, CHANGES, &change(&c, tokens, texts).await).await;
        assert_eq!(
            (status, code.as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, why)
        );
    }

    let arms = json!([
        { "key": "control", "weight": 50, "config": {} },
        { "key": "variant", "weight": 50, "config": { "hero": { "title": { "cs": "Podzim" } } } },
    ]);
    crate::experiments::start_with(&c.runtime, c.shop.tenant, arms).await;
    let mixed = change(&c, colour("#1f5140"), good).await;
    assert_eq!(refused(&c, CHANGES, &mixed).await.1, "hero_test_running");
    assert_eq!(shoppers_see(&c).await, seen);
    assert_eq!(draft(&c).await, written);
    assert_eq!(count(&c, "SELECT count(*) FROM theme_looks").await, 0);

    publish(&c, &change(&c, colour("#1f5140"), json!([])).await).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_changed_after_the_publication_is_never_undone(db: PgPool) {
    let c = setup(&db, "direct-after").await;
    let made = publish(
        &c,
        &change(&c, colour("#1f5140"), json!([text("heading", "Jaro")])).await,
    )
    .await;
    partner_publishes_a_text(&c, "Od kolegyně").await;
    let seen = shoppers_see(&c).await;
    assert_eq!(refused(&c, UNDO, &made).await, changed_since());
    assert_eq!(shoppers_see(&c).await, seen, "neither half came back");

    let made = publish(&c, &change(&c, colour("#17703e"), json!([])).await).await;
    partner_publishes_a_colour(&c, "#5a1010").await;
    assert_eq!(refused(&c, UNDO, &made).await, changed_since());
    assert_eq!(shoppers_see(&c).await.0["colors"]["buy"], "#5a1010");
}

#[sqlx::test(migrations = "../../migrations")]
async fn taking_back_keeps_to_the_look_of_the_live_theme(db: PgPool) {
    let c = setup(&db, "direct-themes").await;
    partner_publishes_a_colour(&c, "#1f5140").await;
    let first = another_theme_goes_live(&c).await;
    let of_the_other = publish(&c, &change(&c, colour("#5a1010"), json!([])).await).await;
    back_to_theme(&c, &first).await;

    assert_eq!(
        refused(&c, UNDO, &of_the_other).await,
        changed_since(),
        "another theme is live"
    );
    let made = publish(&c, &change(&c, colour("#17703e"), json!([])).await).await;
    let (status, body) = as_user(&c, "boss", Call::post(UNDO, made)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        shoppers_see(&c).await.0["colors"]["buy"],
        "#1f5140",
        "the newest look before it belongs to the other theme"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_stays_in_its_shop_and_with_its_admins(db: PgPool) {
    let c = setup(&db, "direct-shop").await;
    let other = testkit::storefront::shop(&c.runtime, "direct-other").await;
    testkit::staff(&c.runtime, other.tenant, "boss", "admin").await;
    commerce::themes::publish_default(&c.runtime, "platform", crate::themes::DEFAULT)
        .await
        .unwrap();
    let there = async |uri: &'static str, body: &Value| {
        let (status, said, _) = Call::post(uri, body.clone())
            .token(&sign(&claims("boss")))
            .tenant(other.tenant)
            .send(&c.s)
            .await;
        (status, said["code"].as_str().unwrap_or_default().to_owned())
    };

    let mixed = change(&c, colour("#1f5140"), json!([text("heading", "Jaro")])).await;
    assert_eq!(there(CHANGES, &mixed).await, changed_since());
    let waiting = json!({ "wish": "x", "waiting": mixed });
    assert_eq!(there(WISHES, &waiting).await.0, StatusCode::CONFLICT);
    let made = publish(&c, &mixed).await;
    assert_eq!(there(UNDO, &made).await, changed_since());
    for (uri, body) in [(CHANGES, &mixed), (UNDO, &made)] {
        let (status, _) = as_user(&c, "clerk", Call::post(uri, body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    assert_eq!(shoppers_see(&c).await.1["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wish_is_sorted_against_the_change_that_waits(db: PgPool) {
    let mut c = setup(&db, "wish-waiting").await;
    let live = as_user(&c, "boss", Call::get(LOOK)).await.1["tokens"]["colors"]["buy"].clone();
    let (_, home) = as_user(&c, "boss", Call::get("/admin/v1/home")).await;
    let usual = home["standard"]["title"]["cs"].as_str().unwrap().to_owned();
    let buy = |value: &Value| with("colors", json!([{ "name": "buy", "value": value }]));
    let heading = |text: &str| {
        with(
            "texts",
            json!([{ "section": "hero", "part": "heading", "language": "cs", "text": text }]),
        )
    };
    let mut waiting = Value::Null;
    let mut next = async |wish: &str, answer: Value| {
        c.s.ai = model_says(&answer);
        let wish = json!({ "wish": wish, "waiting": waiting });
        let (status, said) = as_user(&c, "boss", Call::post(WISHES, wish)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        if said["answer"] == "changes" {
            waiting = said.clone();
            waiting.as_object_mut().unwrap().remove("answer");
        }
        said
    };

    next("green", buy(&json!("#1f5140"))).await;
    let both = next("nadpis Jaro", heading("Jaro")).await;
    assert_eq!(both["tokens"], colour("#1f5140"), "what waited stays");
    assert_eq!(both["texts"], json!([text("heading", "Jaro")]));
    for (wish, again) in [
        ("still green", buy(&json!("#1f5140"))),
        ("Jaro", heading("Jaro")),
    ] {
        assert_eq!(next(wish, again).await, json!({ "answer": "no_change" }));
    }
    let back = next("as it was", buy(&live)).await;
    assert_eq!(back["tokens"], json!({}), "nothing of the colour is left");
    assert_eq!(back["texts"], json!([text("heading", "Jaro")]));
    let built_in = next(&format!("nadpis {usual}"), heading(&usual)).await;
    assert_eq!(built_in, json!({ "answer": "as_today" }));

    partner_publishes_a_colour(&c, "#5a1010").await;
    let asked = count(&c, "SELECT count(*) FROM ai_usage").await;
    let late = json!({ "wish": "x", "waiting": waiting });
    assert_eq!(refused(&c, WISHES, &late).await, changed_since());
    assert_eq!(
        count(&c, "SELECT count(*) FROM ai_usage").await,
        asked,
        "no model is paid for a change that can no longer go live"
    );
}
