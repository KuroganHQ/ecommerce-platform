//! Switching the storefront between the presets of a theme (SHOP-260): what the merchant wrote,
//! chose and had the AI change is there after the switch and after the return.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use commerce::themes::archive::{self, Source};
use commerce::themes::{self, ArtifactKind};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::home::{self, Ctx};

const PRESETS: &str = "/admin/v1/themes/presets";
const SWITCH: &str = "/admin/v1/themes/revisions/preset";
const LOOK: &str = "/admin/v1/themes/look";
const DEFAULT: &str = "d0000000000000000000000000000000";
const BAR: &str = "src/variants/header/bar.astro";
const CENTERED: &str = "src/variants/header/centered.astro";
const FOOTER: &str = "src/components/Footer.astro";

fn plain() -> Value {
    json!({
        "colors": { "background": "#ffffff", "foreground": "#111111", "buy": "#2448c9", "buy-hover": "#1c3aa8" },
        "fonts": { "display": "Figtree, sans-serif" },
        "radius": { "md": "12px" }
    })
}

fn quiet() -> Value {
    json!({
        "colors": { "background": "#ffffff", "foreground": "#17211c", "buy": "#1f5140", "buy-hover": "#173e31" },
        "fonts": { "display": "Marcellus, serif" },
        "radius": { "md": "0" }
    })
}

fn night() -> Value {
    let mut tokens = plain();
    tokens["colors"]["background"] = json!("#101418");
    tokens["colors"]["foreground"] = json!("#f4f6f8");
    tokens
}

fn preset(key: &str, header: &str, tokens: Value) -> Value {
    json!({
        "key": key,
        "name": { "cs": key, "sk": key, "en": key },
        "audience": { "cs": "Pro módu.", "sk": "Pre módu.", "en": "For fashion." },
        "variants": { "header": header },
        "style": {},
        "tokens": tokens
    })
}

fn source() -> Source {
    let registry = json!([
        preset("plain", "bar", plain()),
        preset("quiet", "centered", quiet()),
        preset("night", "bar", night()),
    ]);
    let active =
        json!({ "preset": "plain", "variants": { "header": "bar" }, "style": {}, "overrides": {} });
    let files = [
        (
            "src/theme/presets.json",
            serde_json::to_vec(&registry).unwrap(),
        ),
        (
            "src/theme/active.json",
            serde_json::to_vec(&active).unwrap(),
        ),
        ("theme.tokens.json", archive::tokens_file(&plain())),
        ("src/pages/index.astro", b"<h1>x</h1>\n".to_vec()),
        (BAR, b"<header>bar</header>\n".to_vec()),
        (CENTERED, b"<header>centered</header>\n".to_vec()),
        (FOOTER, b"<footer></footer>\n".to_vec()),
    ];
    Source {
        files: files.map(|(p, b)| (p.to_owned(), b)).into(),
    }
}

fn artifact(id: &str, tokens: &Value) -> Vec<(String, Vec<u8>)> {
    let manifest = json!({
        "schema": 1, "id": id, "kind": "theme",
        "runtime": { "compatibility_date": "2026-09-21", "compatibility_flags": [],
                     "main": "entry.mjs", "modules": ["entry.mjs"] },
        "assets": {}, "tokens": tokens, "sections": ["hero"],
        "csp": { "script_hashes": [], "style_hashes": [] }
    });
    vec![
        (
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        ("server/entry.mjs".into(), b"export default {}".to_vec()),
    ]
}

async fn put_source(c: &Ctx, key: &str, source: &Source) {
    c.s.storage
        .private
        .put(&Path::from(key), PutPayload::from(archive::write(source)))
        .await
        .unwrap();
}

async fn setup(db: &PgPool, slug: &str, source: &Source) -> Ctx {
    let c = home::setup(db, slug).await;
    testkit::staff(&c.runtime, c.shop.tenant, "boss", "admin").await;
    let tokens = archive::parse_tokens(&source.files["theme.tokens.json"]).unwrap();
    themes::register_artifact(
        &c.runtime,
        &c.s.storage,
        DEFAULT,
        ArtifactKind::Theme,
        Some(&tokens),
        artifact(DEFAULT, &tokens),
    )
    .await
    .unwrap();
    put_source(&c, "theme-sources/default/x.tar.gz", source).await;
    sqlx::query(
        "UPDATE platform.theme_artifacts SET source_key = 'theme-sources/default/x.tar.gz'",
    )
    .execute(&c.runtime)
    .await
    .unwrap();
    themes::publish_default(&c.runtime, "platform", DEFAULT)
        .await
        .unwrap();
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

async fn ok(c: &Ctx, call: Call<'_>) -> Value {
    let (status, body) = as_user(c, "boss", call).await;
    assert!(status.is_success(), "{status} {body}");
    body
}

/// What a shopper gets: the shop with its menus and the home page with its sections.
async fn storefront(c: &Ctx) -> Value {
    let mut seen = json!({});
    for page in ["shop", "pages/home"] {
        let uri = format!("/storefront/v1/{page}");
        let (status, mut body, _) = Call::get(&uri)
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", c.shop.cz.to_string())
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_object_mut().unwrap().remove("tokens");
        seen[page] = body;
    }
    seen
}

async fn stored(c: &Ctx, revision: &str) -> BTreeMap<String, Vec<u8>> {
    let key = format!("theme-sources/{}/{revision}.tar.gz", c.shop.tenant);
    let object = c.s.storage.private.get(&Path::from(key)).await.unwrap();
    archive::read(&object.bytes().await.unwrap()).unwrap().files
}

fn json_file(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Value {
    serde_json::from_slice(&files[path]).unwrap()
}

/// The builder's part: the version is built from its own source and passes every gate.
async fn build(c: &Ctx, revision: &str, artifact_id: &str) {
    let tokens = json_file(&stored(c, revision).await, "theme.tokens.json");
    let uri = |tail: &str| format!("/internal/v1/themes/revisions/{revision}/{tail}");
    let builder = async |call: Call<'_>| {
        let (status, body, _) = call
            .token(BUILDER_TOKEN)
            .tenant(c.shop.tenant)
            .send(&c.s)
            .await;
        assert!(status.is_success(), "{body}");
    };
    let status = |s: &str| json!({ "status": s, "checks": { "failures": [] } });
    builder(Call::post(&uri("status"), status("building"))).await;
    let mut tar = tar::Builder::new(Vec::new());
    for (path, bytes) in artifact(artifact_id, &tokens) {
        let mut h = tar::Header::new_gnu();
        h.set_size(bytes.len() as u64);
        h.set_mode(0o644);
        tar.append_data(&mut h, format!("./{path}"), bytes.as_slice())
            .unwrap();
    }
    let body = tar.into_inner().unwrap();
    builder(Call::put_raw(&uri("artifact"), body, "application/x-tar")).await;
    builder(Call::post(&uri("status"), status("ready"))).await;
}

async fn publish(c: &Ctx, revision: &str) {
    let uri = format!("/admin/v1/themes/revisions/{revision}/publish");
    ok(c, Call::post(&uri, json!({}))).await;
}

/// Asks for `key`, builds the version and makes it live; the answer is the version.
async fn switch(c: &Ctx, key: &str, artifact_id: &str) -> String {
    let version = ok(c, Call::post(SWITCH, json!({ "preset": key }))).await;
    assert_eq!(version["change"], "preset");
    let id = version["id"].as_str().unwrap().to_owned();
    build(c, &id, artifact_id).await;
    publish(c, &id).await;
    id
}

async fn left_out(c: &Ctx, revision: &str) -> Value {
    let uri = format!("/admin/v1/themes/revisions/{revision}");
    ok(c, Call::get(&uri)).await["left_out"].clone()
}

async fn change_look(c: &Ctx, group: &str, key: &str, value: &str) {
    let mut editor = ok(c, Call::get(LOOK)).await;
    editor["tokens"][group][key] = json!(value);
    let look = json!({ "revision_id": editor["revision_id"], "version": editor["version"], "tokens": editor["tokens"] });
    ok(c, Call::post(LOOK, look)).await;
}

/// An accepted, published AI edit of the live version: `edits` replaces files of its source.
async fn ai_edit(c: &Ctx, prompt: &str, edits: &[(&str, &str)], artifact_id: &str) -> String {
    let id = Uuid::now_v7();
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let (base, key, default_key): (Uuid, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT r.id, r.source_key, t.source_key FROM theme_active a
         JOIN theme_revisions r ON r.id = a.revision_id
         JOIN platform.theme_artifacts t ON t.id = r.artifact_id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let object =
        c.s.storage
            .private
            .get(&Path::from(key.or(default_key).unwrap()))
            .await
            .unwrap();
    let old = archive::read(&object.bytes().await.unwrap()).unwrap();
    let mut new = old.clone();
    for (path, text) in edits {
        new.files
            .insert((*path).to_owned(), text.as_bytes().to_vec());
    }
    let run: Uuid = sqlx::query_scalar(
        "INSERT INTO ai_theme_runs (tenant_id, base_revision_id, prompt, status, diff, created_by)
         VALUES ($1, $2, $3, 'accepted', $4, 'boss') RETURNING id",
    )
    .bind(c.shop.tenant)
    .bind(base)
    .bind(prompt)
    .bind(themes::ai_edit::diff(&old.files, &new.files))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let key = format!("theme-sources/{}/{id}.tar.gz", c.shop.tenant);
    sqlx::query(
        "INSERT INTO theme_revisions (id, tenant_id, number, parent_id, origin, change, status,
                                      source_key, created_by, prompt, ai_run_id)
         SELECT $1, $2, max(number) + 1, $3, 'custom', 'ai', 'draft', $4, 'boss', $5, $6
         FROM theme_revisions",
    )
    .bind(id)
    .bind(c.shop.tenant)
    .bind(base)
    .bind(&key)
    .bind(prompt)
    .bind(run)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE ai_theme_runs SET revision_id = $2 WHERE id = $1")
        .bind(run)
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    put_source(c, &key, &new).await;
    let id = id.to_string();
    build(c, &id, artifact_id).await;
    publish(c, &id).await;
    id
}

async fn fill_the_shop(c: &Ctx) {
    let draft = json!({ "hero": {"title": {"cs": "Léto"}}, "sections": [
        {"id": "s-story", "type": "text_picture", "heading": {"cs": "Náš příběh"}, "text": {"cs": "Šijeme doma."}},
        {"id": "s-hidden", "type": "categories", "layout": "small", "hidden": true, "category_ids": [c.shop.category]},
        {"id": "s-row", "type": "products", "layout": "row", "source": {"kind": "picked", "product_ids": [c.shop.product]}},
    ]});
    let saved = ok(c, Call::put("/admin/v1/home/draft", draft)).await;
    let live = json!({ "draft": saved["id"] });
    ok(c, Call::post("/admin/v1/home/publish", live)).await;
    let menu = json!({ "items": [
        { "label_i18n": { "cs": "Akce" }, "link": { "type": "url", "url": "/search?q=akce" } },
        { "link": { "type": "category", "id": c.shop.category } },
    ]});
    ok(c, Call::put("/admin/v1/menus/main", menu)).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_shop_keeps_everything_through_a_switch_and_the_return(db: PgPool) {
    let c = setup(&db, "preset-keeps", &source()).await;
    fill_the_shop(&c).await;
    let edited = ai_edit(
        &c,
        "Pridaj telefón do pätičky",
        &[
            (FOOTER, "<footer>phone</footer>\n"),
            ("checks/phone.spec.ts", "test\n"),
        ],
        "a0000000000000000000000000000001",
    )
    .await;
    change_look(&c, "colors", "buy", "#7a1f1f").await;
    let before = storefront(&c).await;

    let quiet_version = switch(&c, "quiet", "a0000000000000000000000000000002").await;
    let files = stored(&c, &quiet_version).await;
    let mut tokens = quiet();
    tokens["colors"]["buy"] = json!("#7a1f1f");
    assert_eq!(json_file(&files, "theme.tokens.json"), tokens);
    assert_eq!(
        json_file(&files, "src/theme/active.json")["variants"],
        json!({ "header": "centered" })
    );
    assert_eq!(files[FOOTER], b"<footer>phone</footer>\n");
    assert!(files.contains_key("checks/phone.spec.ts"));
    assert_eq!(
        left_out(&c, &quiet_version).await,
        json!({ "edits": [], "look": [] })
    );
    assert_eq!(storefront(&c).await, before);

    let back = switch(&c, "plain", "a0000000000000000000000000000003").await;
    let files = stored(&c, &back).await;
    let mut tokens = plain();
    tokens["colors"]["buy"] = json!("#7a1f1f");
    assert_eq!(json_file(&files, "theme.tokens.json"), tokens);
    assert_eq!(files[FOOTER], b"<footer>phone</footer>\n");
    assert_eq!(storefront(&c).await, before);

    publish(&c, &edited).await;
    let editor = ok(&c, Call::get(LOOK)).await;
    assert_eq!(editor["revision_id"], edited);
    assert_eq!(editor["tokens"], tokens);
    assert_eq!(storefront(&c).await, before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_ai_edit_the_new_theme_cannot_show_is_named_and_comes_back(db: PgPool) {
    let c = setup(&db, "preset-edits", &source()).await;
    ai_edit(
        &c,
        "Pridaj telefón do hlavičky",
        &[
            (BAR, "<header>bar phone</header>\n"),
            ("checks/phone.spec.ts", "test\n"),
        ],
        "a0000000000000000000000000000001",
    )
    .await;

    let version = switch(&c, "quiet", "a0000000000000000000000000000002").await;
    assert_eq!(
        left_out(&c, &version).await["edits"],
        json!(["Pridaj telefón do hlavičky"])
    );
    let files = stored(&c, &version).await;
    assert_eq!(files[BAR], b"<header>bar phone</header>\n");
    assert!(
        !files.keys().any(|p| p.ends_with(".spec.ts")),
        "its check would fail in a theme with another header"
    );

    let back = switch(&c, "plain", "a0000000000000000000000000000003").await;
    assert_eq!(left_out(&c, &back).await["edits"], json!([]));
    let files = stored(&c, &back).await;
    assert_eq!(files[BAR], b"<header>bar phone</header>\n");
    assert_eq!(files["checks/phone.spec.ts"], b"test\n");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_own_colour_the_new_theme_cannot_show_readably_is_named_and_comes_back(db: PgPool) {
    let c = setup(&db, "preset-colours", &source()).await;
    change_look(&c, "colors", "foreground", "#2b1810").await;
    change_look(&c, "colors", "buy", "#7a1f1f").await;

    let version = switch(&c, "night", "a0000000000000000000000000000001").await;
    assert_eq!(
        left_out(&c, &version).await["look"],
        json!(["colors.foreground"])
    );
    let tokens = json_file(&stored(&c, &version).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["foreground"], "#f4f6f8");
    assert_eq!(tokens["colors"]["buy"], "#7a1f1f");

    let back = switch(&c, "plain", "a0000000000000000000000000000002").await;
    let tokens = json_file(&stored(&c, &back).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["foreground"], "#2b1810");
    assert_eq!(tokens["colors"]["background"], "#ffffff");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_gallery_lists_what_the_live_theme_offers(db: PgPool) {
    let c = setup(&db, "preset-gallery", &source()).await;
    let (status, body) = as_user(&c, "clerk", Call::get(PRESETS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current"], "plain");
    let keys: Vec<_> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["plain", "quiet", "night"]);
    assert_eq!(body["items"][1]["audience"]["sk"], "Pre módu.");
    assert!(
        body["items"][1]["picture"]
            .as_str()
            .unwrap()
            .contains("/client/presets/quiet.webp")
    );

    let ask = |key: &str| Call::post(SWITCH, json!({ "preset": key }));
    let refused = async |user: &str, key: &str| {
        let (status, body) = as_user(&c, user, ask(key)).await;
        (status, body["code"].as_str().unwrap_or_default().to_owned())
    };
    assert_eq!(refused("clerk", "quiet").await.0, StatusCode::FORBIDDEN);
    assert_eq!(refused("boss", "nope").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        refused("boss", "plain").await,
        (StatusCode::CONFLICT, "preset_in_use".into())
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_from_before_the_presets_has_an_empty_gallery(db: PgPool) {
    let mut old = source();
    old.files.retain(|path, _| !path.starts_with("src/theme/"));
    let c = setup(&db, "preset-old", &old).await;
    let body = ok(&c, Call::get(PRESETS)).await;
    assert_eq!(body, json!({ "current": null, "items": [] }));
    let (status, body) =
        as_user(&c, "boss", Call::post(SWITCH, json!({ "preset": "quiet" }))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("no_presets"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn going_back_to_the_standard_theme_keeps_the_own_look_only(db: PgPool) {
    let c = setup(&db, "preset-reset", &source()).await;
    change_look(&c, "colors", "buy", "#7a1f1f").await;
    switch(&c, "quiet", "a0000000000000000000000000000001").await;

    let reset = ok(
        &c,
        Call::post("/admin/v1/themes/revisions/reset", json!({})),
    )
    .await;
    let files = stored(&c, reset["id"].as_str().unwrap()).await;
    let active = json_file(&files, "src/theme/active.json");
    assert_eq!(active["preset"], "plain");
    assert_eq!(active["variants"], json!({ "header": "bar" }));
    let mut tokens = plain();
    tokens["colors"]["buy"] = json!("#7a1f1f");
    assert_eq!(json_file(&files, "theme.tokens.json"), tokens);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_list_that_points_out_of_the_theme_is_not_shown(db: PgPool) {
    let mut uploaded = source();
    let list = json!([
        preset("plain", "bar", plain()),
        preset("../../../secret", "centered", quiet()),
    ]);
    uploaded.files.insert(
        "src/theme/presets.json".into(),
        serde_json::to_vec(&list).unwrap(),
    );
    let c = setup(&db, "preset-path", &uploaded).await;
    let body = ok(&c, Call::get(PRESETS)).await;
    assert_eq!(body["items"], json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_font_of_the_preset_can_be_chosen_again(db: PgPool) {
    let c = setup(&db, "preset-font", &source()).await;
    switch(&c, "quiet", "a0000000000000000000000000000001").await;
    change_look(&c, "fonts", "display", "Arial, Helvetica, sans-serif").await;
    let editor = ok(&c, Call::get(LOOK)).await;
    let offered = editor["fonts"].as_array().unwrap();
    assert!(offered.contains(&json!("Marcellus, serif")), "{editor}");
    change_look(&c, "fonts", "display", "Marcellus, serif").await;
}
