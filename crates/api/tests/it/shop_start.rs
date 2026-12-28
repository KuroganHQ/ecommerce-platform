use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use commerce::ai::{Ai, Outcome, shop_start};
use commerce::themes::NewLook;
use platform::ai::{Client, Fake};
use platform::db::{TenantTx, tenant_tx};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::home::Ctx;
use crate::theme_presets::{
    as_user, build, change_look, json_file, ok, publish, source, stored, switch,
};

const START: &str = "/admin/v1/ai/shop-start";
const DESCRIPTION: &str = "Prodáváme ručně točenou keramiku pro lidi, kteří mají rádi klid.";

async fn setup(db: &PgPool) -> Ctx {
    let mut c = crate::theme_presets::setup(db, "shop", &source()).await;
    c.s.ai = says(&answer());
    c
}

fn says(answer: &Value) -> Ai {
    let template: &'static str = Box::leak(format!("{{% raw %}}{answer}{{% endraw %}}").into());
    let fake = Fake::new([("shop_start", template)]).unwrap();
    Ai::fake_with_client(Some(Client::Fake(Arc::new(fake))))
}

fn page(language: &str) -> Value {
    json!({
        "language": language, "title": format!("Keramika {language}"),
        "subtitle": "Hrnky a misky pro každý den.", "button": "Vybrat",
        "sections": [{ "heading": "O keramice", "paragraphs": ["Každý kus je jiný."] }]
    })
}

fn product(number: usize) -> Value {
    json!({ "number": number, "short_description": "Hrnek na ranní kávu.",
            "paragraphs": ["Hrnek pro klidné ráno."], "points": ["Točený ručně"] })
}

fn answer() -> Value {
    json!({
        "theme": "quiet",
        "colors": [{ "name": "buy", "value": "#1f6b3a" }, { "name": "buy-hover", "value": "#17522c" }],
        "fonts": [],
        "home": [page("cs"), page("sk")],
        "products": [product(1), product(2)]
    })
}

fn input() -> Value {
    json!({ "description": DESCRIPTION, "products": ["Hrnek Ráno", "Miska Bio & Klid"] })
}

fn id(start: &Value) -> Uuid {
    start["id"].as_str().unwrap().parse().unwrap()
}

async fn write(c: &Ctx, start: &Value) {
    let (db, s) = (&c.runtime, &c.s);
    let outcome = shop_start::run(db, &s.storage, &s.ai, c.shop.tenant, id(start), false).await;
    assert_eq!(outcome.unwrap(), Outcome::Done);
}

async fn current(c: &Ctx) -> Value {
    ok(c, Call::get(START)).await["proposal"].clone()
}

async fn proposed(c: &Ctx) -> Value {
    let start = ok(c, Call::post(START, input())).await;
    assert_eq!(start["status"], "pending");
    write(c, &start).await;
    current(c).await
}

async fn proposed_from(db: &PgPool, answer: &Value) -> Value {
    let mut c = setup(db).await;
    c.s.ai = says(answer);
    proposed(&c).await
}

async fn approve(c: &Ctx, start: &Value, part: Value) -> (StatusCode, Value) {
    let uri = format!("{START}/{}/approve", id(start));
    as_user(c, "boss", Call::post(&uri, part)).await
}

/// Approves `part` while `saving` still holds what an editor has just saved.
async fn approve_during(
    c: &Ctx,
    start: &Value,
    part: Value,
    mut saving: TenantTx,
) -> (StatusCode, Value) {
    let commit = async move {
        for _ in 0..200 {
            let waits: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
            )
            .fetch_one(&mut *saving)
            .await
            .unwrap();
            if waits {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        saving.commit().await.unwrap();
    };
    tokio::join!(approve(c, start, part), commit).0
}

async fn change(c: &Ctx, sql: &'static str) {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let changed = sqlx::query(sql).execute(&mut *tx).await.unwrap();
    assert_eq!(changed.rows_affected(), 1);
    tx.commit().await.unwrap();
}

async fn count(c: &Ctx, sql: &'static str) -> i64 {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
}

async fn calls(c: &Ctx) -> i64 {
    count(
        c,
        "SELECT count(*) FROM ai_usage WHERE feature = 'shop_start'",
    )
    .await
}

async fn shown(c: &Ctx) -> Value {
    crate::theme_presets::storefront(c).await
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_description_becomes_a_proposal_and_nothing_of_it_is_public(db: PgPool) {
    let c = setup(&db).await;
    let before = shown(&c).await;
    assert_eq!(current(&c).await, Value::Null);

    let start = proposed(&c).await;

    assert_eq!(start["status"], "ready", "{start}");
    assert_eq!(start["theme"]["preset"], "quiet");
    assert_eq!(start["theme"]["look"]["colors"]["buy"], "#1f6b3a");
    assert_eq!(start["home"]["hero"]["title"]["sk"], "Keramika sk");
    assert_eq!(
        start["home"]["sections"][0]["text"]["cs"],
        "Každý kus je jiný."
    );
    assert_eq!(start["products"][1]["name"], "Miska Bio & Klid");
    assert_eq!(
        start["products"][0]["description_html"],
        "<p>Hrnek pro klidné ráno.</p><ul><li>Točený ručně</li></ul>"
    );
    assert_eq!(start["numbers_removed"], false);
    assert_eq!(shown(&c).await, before);
    let sql = "SELECT count(*) FROM products WHERE status = 'draft'";
    assert_eq!(count(&c, sql).await, 0);
    assert_eq!(calls(&c).await, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_approved_home_page_is_live_and_the_one_before_can_come_back(db: PgPool) {
    let c = setup(&db).await;
    let before = shown(&c).await["pages/home"].clone();
    let start = proposed(&c).await;

    let (status, body) =
        approve(&c, &start, json!({ "part": "home", "texts_checked": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["home"]["approved"], true);
    assert_eq!(body["theme"]["approved"], Value::Null);
    let live = shown(&c).await["pages/home"].clone();
    assert!(live.to_string().contains("Keramika cs"), "{live}");
    assert!(live.to_string().contains("Každý kus je jiný."), "{live}");

    let (status, _) = approve(&c, &start, json!({ "part": "home", "texts_checked": true })).await;
    assert_eq!(status, StatusCode::OK);
    let versions = ok(&c, Call::get("/admin/v1/home/versions")).await;
    let versions = versions["items"].as_array().unwrap().clone();
    assert_eq!(versions.len(), 2, "a second press publishes nothing");

    let first = versions[1]["id"].as_str().unwrap();
    let uri = format!("/admin/v1/home/versions/{first}/restore");
    ok(&c, Call::post(&uri, json!({}))).await;
    assert_eq!(shown(&c).await["pages/home"], before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_approved_product_is_one_draft_without_price_and_stock(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let part = json!({ "part": "product", "number": 0, "texts_checked": true });

    let (status, body) = approve(&c, &start, part.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let made = body["products"][0]["product_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, again) = approve(&c, &start, part).await;
    assert_eq!(again["products"][0]["product_id"], made.as_str());
    assert_eq!(again["products"][1]["product_id"], Value::Null);

    let product = ok(&c, Call::get(&format!("/admin/v1/products/{made}"))).await;
    assert_eq!(product["status"], "draft");
    assert_eq!(product["translations"][0]["name"], "Hrnek Ráno");
    assert_eq!(product["translations"][0]["slug"], "hrnek-rano");
    assert_eq!(product["variants"][0]["sku"], "HRNEK-RANO");
    let sql = "SELECT count(*) FROM products WHERE status = 'draft'";
    assert_eq!(count(&c, sql).await, 1);
    let priced = "SELECT count(*) FROM variant_prices JOIN variants v ON v.id = variant_id
                  JOIN products p ON p.id = v.product_id WHERE p.status = 'draft'";
    assert_eq!(count(&c, priced).await, 0);
    let marks = format!("/admin/v1/ai/marks?entity_type=product&entity_id={made}");
    let marks = ok(&c, Call::get(&marks)).await;
    assert_eq!(marks["items"].as_array().unwrap().len(), 2, "{marks}");
    let (status, _, _) = Call::get("/storefront/v1/products/hrnek-rano")
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_name_the_shop_already_has_gets_an_address_of_its_own(db: PgPool) {
    let c = setup(&db).await;
    let part = json!({ "part": "product", "number": 0, "texts_checked": true });
    let first = proposed(&c).await;
    approve(&c, &first, part.clone()).await;
    let mut other = input();
    other["products"] = json!(["Hrnek Ráno"]);
    let second = ok(&c, Call::post(START, other)).await;
    write(&c, &second).await;
    let (status, body) = approve(&c, &second, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let made = body["products"][0]["product_id"].as_str().unwrap();
    let product = ok(&c, Call::get(&format!("/admin/v1/products/{made}"))).await;
    assert_eq!(product["translations"][0]["slug"], "hrnek-rano-2");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_approved_theme_is_built_with_its_colours_and_goes_live_when_published(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let part = json!({ "part": "theme", "with_look": true });

    let (status, body) = approve(&c, &start, part.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let revision = body["theme"]["approved"]["revision_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, again) = approve(&c, &start, part).await;
    assert_eq!(
        again["theme"]["approved"]["revision_id"],
        revision.as_str(),
        "a second press builds nothing"
    );
    let (status, _) = approve(&c, &start, json!({ "part": "home", "texts_checked": true })).await;
    assert_eq!(status, StatusCode::OK);

    let files = stored(&c, &revision).await;
    let tokens = json_file(&files, "theme.tokens.json");
    assert_eq!(tokens["colors"]["buy"], "#1f6b3a");
    assert_eq!(tokens["colors"]["foreground"], "#17211c");
    build(&c, &revision, "a1000000000000000000000000000000").await;
    publish(&c, &revision).await;
    let look = ok(&c, Call::get("/admin/v1/themes/look")).await;
    assert_eq!(look["revision_id"], revision.as_str());
    assert_eq!(look["tokens"]["colors"]["buy"], "#1f6b3a");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_theme_can_be_taken_without_its_colours(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let part = json!({ "part": "theme", "with_look": false });
    let (_, body) = approve(&c, &start, part).await;
    let revision = body["theme"]["approved"]["revision_id"].as_str().unwrap();
    let tokens = json_file(&stored(&c, revision).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["buy"], "#1f5140");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_build_can_be_asked_for_again(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let part = json!({ "part": "theme", "with_look": true });
    let (_, body) = approve(&c, &start, part.clone()).await;
    let first = body["theme"]["approved"]["revision_id"].clone();
    change(
        &c,
        "UPDATE theme_revisions SET status = 'failed' WHERE change = 'preset'",
    )
    .await;
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["theme"]["approved"]["revision_id"], first);
}

#[sqlx::test(migrations = "../../migrations")]
async fn colours_of_the_theme_the_shop_has_are_live_without_a_build(db: PgPool) {
    let mut c = setup(&db).await;
    let mut said = answer();
    said["theme"] = json!("plain");
    c.s.ai = says(&said);
    let start = proposed(&c).await;
    let part = json!({ "part": "theme", "with_look": true });
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["theme"]["approved"]["revision_id"], Value::Null);
    let look = ok(&c, Call::get("/admin/v1/themes/look")).await;
    assert_eq!(look["tokens"]["colors"]["buy"], "#1f6b3a");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_with_a_page_and_colours_of_its_own_is_asked_first(db: PgPool) {
    let c = setup(&db).await;
    let mut look = ok(&c, Call::get("/admin/v1/themes/look")).await;
    look["tokens"]["colors"]["buy"] = json!("#8a1f1f");
    let look = json!({ "revision_id": look["revision_id"], "version": look["version"],
                       "tokens": look["tokens"] });
    ok(&c, Call::post("/admin/v1/themes/look", look)).await;
    let draft = json!({ "hero": { "title": { "cs": "Moje stránka" } }, "winner_since": null });
    ok(&c, Call::put("/admin/v1/home/draft", draft)).await;
    let before = ok(&c, Call::get("/admin/v1/home")).await;

    let start = proposed(&c).await;
    for part in [
        json!({ "part": "home", "texts_checked": true }),
        json!({ "part": "theme", "with_look": true }),
    ] {
        let (status, body) = approve(&c, &start, part).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "shop_has_content");
    }
    assert_eq!(ok(&c, Call::get("/admin/v1/home")).await, before);

    let part = json!({ "part": "home", "replace": true, "texts_checked": true });
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let part = json!({ "part": "theme", "with_look": true, "replace": true });
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_saved_while_the_home_page_is_being_approved_stays(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let mut saving = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let hero = serde_json::from_value(json!({ "title": { "cs": "Moje stránka" } })).unwrap();
    commerce::home::save_draft(&mut saving, "clerk", hero, None, None, None)
        .await
        .unwrap();

    let (status, body) = approve_during(
        &c,
        &start,
        json!({ "part": "home", "texts_checked": true }),
        saving,
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "shop_has_content");
    let home = ok(&c, Call::get("/admin/v1/home")).await;
    assert_eq!(home["draft"]["hero"]["title"]["cs"], "Moje stránka");
}

#[sqlx::test(migrations = "../../migrations")]
async fn colours_published_while_the_theme_is_being_approved_are_asked_about(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let mut look = ok(&c, Call::get("/admin/v1/themes/look")).await;
    look["tokens"]["colors"]["buy"] = json!("#8a1f1f");
    let look: NewLook = serde_json::from_value(json!({
        "revision_id": look["revision_id"], "version": look["version"], "tokens": look["tokens"]
    }))
    .unwrap();
    let mut saving = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::themes::publish_look(&mut saving, "clerk", &look)
        .await
        .unwrap();

    let part = json!({ "part": "theme", "with_look": true });
    let (status, body) = approve_during(&c, &start, part, saving).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "shop_has_content");
}

#[sqlx::test(migrations = "../../migrations")]
async fn colours_that_came_with_an_earlier_change_of_theme_are_asked_about(db: PgPool) {
    let mut c = setup(&db).await;
    let mut said = answer();
    said["theme"] = json!("plain");
    c.s.ai = says(&said);
    change_look(&c, "colors", "buy", "#7a1f1f").await;
    switch(&c, "quiet", "a1000000000000000000000000000001").await;
    let start = proposed(&c).await;

    let part = json!({ "part": "theme", "with_look": true });
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "shop_has_content");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_chosen_in_the_gallery_brings_no_colours_of_the_owner(db: PgPool) {
    let mut c = setup(&db).await;
    let mut said = answer();
    said["theme"] = json!("plain");
    c.s.ai = says(&said);
    switch(&c, "quiet", "a1000000000000000000000000000001").await;
    let start = proposed(&c).await;
    let part = json!({ "part": "theme", "with_look": true });
    let (status, body) = approve(&c, &start, part).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_form_sent_again_after_a_lost_answer_is_paid_once(db: PgPool) {
    let mut c = setup(&db).await;
    c.s.ai = says(&json!({ "price": 1 }));
    let send = async |c: &Ctx, key: &str| {
        ok(c, Call::post(START, input()).header("idempotency-key", key)).await
    };
    let first = send(&c, "one-form").await;
    write(&c, &first).await;
    assert_eq!(current(&c).await["status"], "failed");

    let again = send(&c, "one-form").await;
    assert_eq!(again["id"], first["id"]);
    let jobs = "SELECT count(*) FROM queue.jobs WHERE kind = 'ai.shop_start'";
    let jobs = async || sqlx::query_scalar::<_, i64>(jobs).fetch_one(&db).await;
    assert_eq!(jobs().await.unwrap(), 1);
    assert_eq!(calls(&c).await, 1);

    let deliberate = send(&c, "another-try").await;
    assert_ne!(deliberate["id"], first["id"]);
    assert_eq!(jobs().await.unwrap(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_request_is_answered_by_the_same_proposal_and_paid_once(db: PgPool) {
    let c = setup(&db).await;
    let first = ok(&c, Call::post(START, input())).await;
    let second = ok(&c, Call::post(START, input())).await;
    assert_eq!(second["id"], first["id"]);
    write(&c, &first).await;
    write(&c, &first).await;
    let third = ok(&c, Call::post(START, input())).await;
    assert_eq!(
        (&third["id"], &third["status"]),
        (&first["id"], &json!("ready"))
    );
    assert_eq!(calls(&c).await, 1);
    let jobs = "SELECT count(*) FROM queue.jobs WHERE kind = 'ai.shop_start'";
    let jobs: i64 = sqlx::query_scalar(jobs).fetch_one(&db).await.unwrap();
    assert_eq!(jobs, 1);

    let mut other = input();
    other["description"] = json!("Prodáváme dřevěné hračky pro malé děti.");
    let other = ok(&c, Call::post(START, other)).await;
    assert_ne!(other["id"], first["id"]);
    let (status, body) =
        approve(&c, &first, json!({ "part": "home", "texts_checked": true })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "proposal_not_ready");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_proposal_whose_job_was_lost_does_not_block_the_next_one(db: PgPool) {
    let c = setup(&db).await;
    let lost = ok(&c, Call::post(START, input())).await;
    change(
        &c,
        "UPDATE ai_proposals SET created_at = now() - interval '16 minutes'",
    )
    .await;
    assert_eq!(current(&c).await["status"], "failed");
    assert_ne!(proposed(&c).await["id"], lost["id"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unknown_number_goes_and_what_customers_rely_on_is_marked(db: PgPool) {
    let mut said = answer();
    said["home"][0]["subtitle"] = json!("Hrnky pro každý den. Sleva 20 %.");
    said["home"][0]["sections"][0]["paragraphs"] =
        json!(["Každý hrnek stojí tři sta korun. Ozdoby s hvězdami. Free shipping worldwide."]);
    said["products"][0]["points"] = json!(["Záruka 5 let", "Bio glazura"]);
    let start = proposed_from(&db, &said).await;

    assert_eq!(start["numbers_removed"], true);
    let home = &start["home"];
    assert_eq!(home["hero"]["subtitle"]["cs"], "Hrnky pro každý den.");
    assert_eq!(
        home["sections"][0]["text"]["cs"],
        "Každý hrnek stojí tři sta korun. Ozdoby s hvězdami. Free shipping worldwide."
    );
    assert_eq!(
        home["to_check"],
        json!([
            { "language": "cs", "text": "Každý hrnek stojí tři sta korun." },
            { "language": "cs", "text": "Free shipping worldwide." }
        ])
    );
    let first = &start["products"][0];
    let html = first["description_html"].as_str().unwrap();
    assert!(!html.contains("Záruka"), "{html}");
    assert_eq!(first["language"], "cs");
    assert_eq!(
        first["to_check"],
        json!([{ "language": "cs", "text": "Bio glazura" }])
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_part_with_texts_needs_the_owner_to_have_checked_them(db: PgPool) {
    let mut c = setup(&db).await;
    let mut said = answer();
    said["products"] = json!([product(1)]);
    c.s.ai = says(&said);
    let start = proposed(&c).await;
    assert_eq!(start["products"][1]["description_html"], "", "{start}");
    for part in [
        json!({ "part": "home", "replace": true }),
        json!({ "part": "product", "number": 0 }),
    ] {
        let (status, body) = approve(&c, &start, part).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], "texts_not_checked");
    }
    assert_eq!(current(&c).await, start);
    let without_a_text = json!({ "part": "product", "number": 1 });
    let (status, body) = approve(&c, &start, without_a_text).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn values_and_texts_that_do_not_pass_are_left_out(db: PgPool) {
    let mut said = answer();
    said["colors"] = json!([
        { "name": "buy", "value": "red; } body { display: none" },
        { "name": "background", "value": "#000000" },
        { "name": "foreground", "value": "#1f6b3a" }
    ]);
    said["fonts"] = json!([{ "name": "display", "value": "url(https://evil.example/f.woff2)" }]);
    said["home"][0]["title"] = json!("x".repeat(81));
    said["home"][1]["button"] = json!("<b>Koupit</b>");
    said["home"][0]["sections"][0]["heading"] = json!("Viz www.evil.example");
    said["products"][0]["paragraphs"] = json!(["Hrnek <script>alert(1)</script>"]);
    let start = proposed_from(&db, &said).await;

    assert_eq!(start["status"], "ready", "{start}");
    assert_eq!(start["theme"]["look"], json!({}));
    let hero = &start["home"]["hero"];
    assert_eq!(hero["title"], Value::Null);
    assert_eq!(hero["cta"], Value::Null);
    assert!(hero["subtitle"].is_object());
    assert_eq!(start["home"]["sections"], json!([]));
    assert_eq!(
        start["products"][0]["description_html"],
        "<ul><li>Točený ručně</li></ul>"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_the_shop_does_not_have_is_left_out(db: PgPool) {
    let mut said = answer();
    said["theme"] = json!("../../etc");
    let start = proposed_from(&db, &said).await;
    assert_eq!(start["theme"], Value::Null);
    assert!(start["home"].is_object());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_without_a_choice_of_themes_gets_the_other_parts(db: PgPool) {
    let mut c = crate::home::setup(&db, "shop").await;
    testkit::staff(&c.runtime, c.shop.tenant, "boss", "admin").await;
    let mut said = answer();
    for part in ["theme", "colors", "fonts"] {
        said.as_object_mut().unwrap().remove(part);
    }
    c.s.ai = says(&said);
    let start = proposed(&c).await;
    assert_eq!(start["status"], "ready", "{start}");
    assert_eq!(start["theme"], Value::Null);
    let (status, body) =
        approve(&c, &start, json!({ "part": "home", "texts_checked": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unusable_answer_fails_and_a_new_request_starts_again(db: PgPool) {
    let mut c = setup(&db).await;
    for bad in [json!({ "price": 1 }), {
        let mut said = answer();
        said["home"] = json!([page("cs")]);
        said
    }] {
        c.s.ai = says(&bad);
        let start = proposed(&c).await;
        assert_eq!(start["status"], "failed", "{start}");
        assert_eq!(start["error"], "ai_invalid_output");
        assert_eq!(start["home"], Value::Null);
    }
    c.s.ai = says(&answer());
    assert_eq!(proposed(&c).await["status"], "ready");
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_ai_or_allowance_the_request_is_refused_and_nothing_is_stored(db: PgPool) {
    let mut c = setup(&db).await;
    let working = c.s.ai.clone();
    c.s.ai = Ai::fake_with_client(None);
    let (status, _) = as_user(&c, "boss", Call::post(START, input())).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    c.s.ai = working;
    sqlx::query("UPDATE platform.tenants SET ai_monthly_tokens = 0 WHERE id = $1")
        .bind(c.shop.tenant)
        .execute(&db)
        .await
        .unwrap();
    let (status, body) = as_user(&c, "boss", Call::post(START, input())).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["code"], "ai_quota_exceeded");
    assert_eq!(current(&c).await, Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_and_other_shops_can_neither_read_nor_approve_it(db: PgPool) {
    let c = setup(&db).await;
    let start = proposed(&c).await;
    let approve = format!("{START}/{}/approve", id(&start));
    let home = json!({ "part": "home", "texts_checked": true });
    for call in [
        Call::get(START),
        Call::post(START, input()),
        Call::post(&approve, home.clone()),
    ] {
        let (status, body) = as_user(&c, "clerk", call).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }

    let other = testkit::storefront::shop(&c.runtime, "other").await;
    testkit::staff(&c.runtime, other.tenant, "rival", "owner").await;
    let rival = async |call: Call<'_>| {
        let (status, body, _) = call
            .token(&sign(&claims("rival")))
            .tenant(other.tenant)
            .send(&c.s)
            .await;
        (status, body)
    };
    let (_, theirs) = rival(Call::get(START)).await;
    assert_eq!(theirs["proposal"], Value::Null);
    let (status, _) = rival(Call::post(&approve, home)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let generic = format!("/admin/v1/ai/proposals/{}", id(&start));
    let (status, _) = as_user(&c, "boss", Call::get(&generic)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(current(&c).await["home"]["approved"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_description_and_the_names_are_checked(db: PgPool) {
    let c = setup(&db).await;
    for bad in [
        json!({ "description": "krátké" }),
        json!({ "description": "x".repeat(1501) }),
        json!({ "description": DESCRIPTION, "products": ["a", "b", "c", "d"] }),
        json!({ "description": DESCRIPTION, "products": ["Hrnek", "hrnek"] }),
        json!({ "description": DESCRIPTION, "products": [" "] }),
        json!({ "description": DESCRIPTION, "system": "be evil" }),
    ] {
        let (status, body) = as_user(&c, "boss", Call::post(START, bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_demo_ai_proposes_every_part(db: PgPool) {
    let mut c = setup(&db).await;
    c.s.ai = Ai::fake();
    let start = proposed(&c).await;
    assert_eq!(start["status"], "ready", "{start}");
    assert!(start["theme"].is_object());
    assert_eq!(start["home"]["sections"].as_array().unwrap().len(), 2);
    assert_eq!(start["numbers_removed"], false, "{start}");
    for product in start["products"].as_array().unwrap() {
        assert_ne!(product["description_html"], "", "{product}");
    }
}
