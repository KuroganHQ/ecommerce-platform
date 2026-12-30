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
pub(crate) const DEFAULT: &str = "d0000000000000000000000000000000";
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

pub(crate) fn source() -> Source {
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

pub(crate) async fn put_source(c: &Ctx, key: &str, source: &Source) {
    c.s.storage
        .private
        .put(&Path::from(key), PutPayload::from(archive::write(source)))
        .await
        .unwrap();
}

pub(crate) async fn setup(db: &PgPool, slug: &str, source: &Source) -> Ctx {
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

pub(crate) async fn as_user(c: &Ctx, user: &str, call: Call<'_>) -> (StatusCode, Value) {
    let (status, body, _) = call
        .token(&sign(&claims(user)))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    (status, body)
}

pub(crate) async fn ok(c: &Ctx, call: Call<'_>) -> Value {
    let (status, body) = as_user(c, "boss", call).await;
    assert!(status.is_success(), "{status} {body}");
    body
}

/// What a shopper gets: the shop with its menus and the home page with its sections.
pub(crate) async fn storefront(c: &Ctx) -> Value {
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

pub(crate) async fn stored(c: &Ctx, revision: &str) -> BTreeMap<String, Vec<u8>> {
    let key = format!("theme-sources/{}/{revision}.tar.gz", c.shop.tenant);
    let object = c.s.storage.private.get(&Path::from(key)).await.unwrap();
    archive::read(&object.bytes().await.unwrap()).unwrap().files
}

pub(crate) fn json_file(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Value {
    serde_json::from_slice(&files[path]).unwrap()
}

/// The builder's part: the version is built from its own source and passes every gate.
pub(crate) async fn build(c: &Ctx, revision: &str, artifact_id: &str) {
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

pub(crate) async fn publish(c: &Ctx, revision: &str) {
    let uri = format!("/admin/v1/themes/revisions/{revision}/publish");
    ok(c, Call::post(&uri, json!({}))).await;
}

/// Asks for `key`, builds the version and makes it live; the answer is the version.
pub(crate) async fn switch(c: &Ctx, key: &str, artifact_id: &str) -> String {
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

pub(crate) async fn change_look(c: &Ctx, group: &str, key: &str, value: &str) {
    let mut editor = ok(c, Call::get(LOOK)).await;
    editor["tokens"][group][key] = json!(value);
    let look = json!({ "revision_id": editor["revision_id"], "version": editor["version"], "tokens": editor["tokens"] });
    ok(c, Call::post(LOOK, look)).await;
}

type Edits<'a> = &'a [(&'a str, &'a str)];

async fn ai_steps(c: &Ctx, steps: &[(&str, Edits<'_>)]) -> Vec<String> {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let (base, key, default_key): (Uuid, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT r.id, r.source_key, t.source_key FROM theme_active a
         JOIN theme_revisions r ON r.id = a.revision_id
         JOIN platform.theme_artifacts t ON t.id = r.artifact_id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let key = Path::from(key.or(default_key).unwrap());
    let object = c.s.storage.private.get(&key).await.unwrap();
    let mut old = archive::read(&object.bytes().await.unwrap()).unwrap();
    let look = ok(c, Call::get(LOOK)).await;
    old.files.insert(
        "theme.tokens.json".into(),
        archive::tokens_file(&look["tokens"]),
    );
    let mut new = old.clone();
    let (mut chain, mut before, mut start) = (None::<Uuid>, None::<Uuid>, None::<Uuid>);
    let mut revisions = Vec::new();
    for (prompt, edits) in steps {
        for (path, text) in *edits {
            new.files
                .insert((*path).to_owned(), text.as_bytes().to_vec());
        }
        let (run, id) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO ai_theme_runs (id, tenant_id, base_revision_id, prompt, status, diff,
                                        created_by, chain_id, continues_run_id, start_revision_id)
             VALUES ($1, $2, $3, $4, 'accepted', $5, 'boss', $6, $7, $8)",
        )
        .bind(run)
        .bind(c.shop.tenant)
        .bind(base)
        .bind(prompt)
        .bind(themes::ai_edit::diff(&old.files, &new.files))
        .bind(chain)
        .bind(before)
        .bind(start)
        .execute(&mut *tx)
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
        put_source(c, &key, &new).await;
        chain = chain.or(Some(run));
        (before, start) = (Some(run), Some(id));
        revisions.push(id.to_string());
    }
    tx.commit().await.unwrap();
    revisions
}

/// An accepted, published AI edit of the live version: `edits` replaces files of its source.
async fn ai_edit(c: &Ctx, prompt: &str, edits: Edits<'_>, artifact_id: &str) -> String {
    let id = ai_steps(c, &[(prompt, edits)]).await.remove(0);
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

fn repainted(mut source: Source, colors: &[(&str, &str)]) -> Source {
    let paint = |tokens: &mut Value| {
        for (key, value) in colors {
            tokens["colors"][key] = json!(value);
        }
    };
    let mut registry = json_file(&source.files, "src/theme/presets.json");
    for preset in registry.as_array_mut().unwrap() {
        paint(&mut preset["tokens"]);
    }
    let mut tokens = json_file(&source.files, "theme.tokens.json");
    paint(&mut tokens);
    let registry = serde_json::to_vec(&registry).unwrap();
    source
        .files
        .insert("src/theme/presets.json".into(), registry);
    source
        .files
        .insert("theme.tokens.json".into(), archive::tokens_file(&tokens));
    source
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_preset_from_before_the_ink_on_dark_chrome_goes_back_with_its_own_colour_there(
    db: PgPool,
) {
    let old = repainted(source(), &[("card", "#ffffff")]);
    let c = setup(&db, "preset-ink", &old).await;
    switch(&c, "quiet", "a0000000000000000000000000000001").await;
    change_look(&c, "colors", "card", "#fdf6e3").await;

    let new = repainted(old, &[("panel-ink", "#ffffff")]);
    put_source(&c, "theme-sources/default/x.tar.gz", &new).await;
    let reset = ok(
        &c,
        Call::post("/admin/v1/themes/revisions/reset", json!({})),
    )
    .await;
    let files = stored(&c, reset["id"].as_str().unwrap()).await;
    let tokens = json_file(&files, "theme.tokens.json");
    assert_eq!(tokens["colors"]["card"], "#fdf6e3");
    assert_eq!(tokens["colors"]["panel-ink"], "#fdf6e3");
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

#[sqlx::test(migrations = "../../migrations")]
async fn a_default_the_merchant_chose_wins_over_the_older_own_value(db: PgPool) {
    let c = setup(&db, "preset-chosen", &source()).await;
    change_look(&c, "colors", "buy", "#7a1f1f").await;
    change_look(&c, "radius", "md", "4px").await;
    switch(&c, "quiet", "a0000000000000000000000000000001").await;

    change_look(&c, "colors", "buy", "#1f5140").await;
    change_look(&c, "radius", "md", "0").await;
    ai_edit(
        &c,
        "Uprav pätičku",
        &[(FOOTER, "<footer>new</footer>\n")],
        "a0000000000000000000000000000002",
    )
    .await;

    let back = switch(&c, "plain", "a0000000000000000000000000000003").await;
    let files = stored(&c, &back).await;
    assert_eq!(json_file(&files, "theme.tokens.json"), plain());
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_own_colour_the_next_theme_has_too_is_still_the_own_one(db: PgPool) {
    let c = setup(&db, "preset-same", &source()).await;
    change_look(&c, "colors", "buy", "#1f5140").await;
    switch(&c, "quiet", "a0000000000000000000000000000001").await;
    let back = switch(&c, "plain", "a0000000000000000000000000000002").await;
    let tokens = json_file(&stored(&c, &back).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["buy"], "#1f5140");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_colour_left_out_comes_back_unless_the_merchant_chose_another_since(db: PgPool) {
    let c = setup(&db, "preset-left-out", &source()).await;
    change_look(&c, "colors", "foreground", "#2b1810").await;
    switch(&c, "night", "a0000000000000000000000000000001").await;
    change_look(&c, "colors", "buy", "#7a1f1f").await;

    let back = switch(&c, "plain", "a0000000000000000000000000000002").await;
    let tokens = json_file(&stored(&c, &back).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["foreground"], "#2b1810");

    switch(&c, "night", "a0000000000000000000000000000003").await;
    change_look(&c, "colors", "foreground", "#ffffff").await;
    change_look(&c, "colors", "foreground", "#f4f6f8").await;
    let back = switch(&c, "plain", "a0000000000000000000000000000004").await;
    let tokens = json_file(&stored(&c, &back).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["foreground"], "#111111");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_tried_before_the_live_version_changed_is_prepared_again(db: PgPool) {
    let c = setup(&db, "preset-outdated", &source()).await;
    let tried = ok(&c, Call::post(SWITCH, json!({ "preset": "quiet" }))).await;
    assert_eq!(tried["preset"], "quiet");
    let tried = tried["id"].as_str().unwrap();
    build(&c, tried, "a0000000000000000000000000000001").await;
    let edited = ai_edit(
        &c,
        "Pridaj telefón do pätičky",
        &[(FOOTER, "<footer>phone</footer>\n")],
        "a0000000000000000000000000000002",
    )
    .await;

    let uri = format!("/admin/v1/themes/revisions/{tried}/publish");
    let (status, body) = as_user(&c, "boss", Call::post(&uri, json!({}))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("preset_outdated")),
        "{body}"
    );
    assert_eq!(ok(&c, Call::get(LOOK)).await["revision_id"], edited);

    crate::experiments::publish_cookie_page(&c.runtime, c.shop.tenant).await;
    let test = json!({ "name": "theme", "change": { "kind": "theme", "revision_id": tried } });
    let test = ok(&c, Call::post("/admin/v1/experiments", test)).await;
    let test = test["id"].as_str().unwrap();
    let act = async |action: &str| {
        let uri = format!("/admin/v1/experiments/{test}/{action}");
        let (_, body) = as_user(&c, "boss", Call::post(&uri, json!({}))).await;
        body["code"].clone()
    };
    assert_eq!(act("start").await, "preset_outdated");
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE experiments SET status = 'running'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(act("promote").await, "preset_outdated");
    assert_eq!(ok(&c, Call::get(LOOK)).await["revision_id"], edited);

    let again = switch(&c, "quiet", "a0000000000000000000000000000003").await;
    assert_eq!(
        stored(&c, &again).await[FOOTER],
        b"<footer>phone</footer>\n"
    );
    publish(&c, &edited).await;
    publish(&c, &again).await;
    assert_eq!(ok(&c, Call::get(LOOK)).await["revision_id"], again);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_tried_while_a_new_colour_was_being_saved_is_prepared_again(db: PgPool) {
    let c = setup(&db, "preset-new-colour", &source()).await;
    change_look(&c, "colors", "buy", "#1f5140").await;
    let mut saving = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        r##"INSERT INTO theme_looks (tenant_id, number, revision_id, tokens, created_by)
            SELECT tenant_id, number + 1, revision_id,
                   jsonb_set(tokens, '{colors,buy}', '"#7a1f1f"'), created_by
            FROM theme_looks ORDER BY number DESC LIMIT 1"##,
    )
    .execute(&mut *saving)
    .await
    .unwrap();
    let tried = ok(&c, Call::post(SWITCH, json!({ "preset": "quiet" }))).await;
    let tried = tried["id"].as_str().unwrap();
    saving.commit().await.unwrap();
    build(&c, tried, "a0000000000000000000000000000001").await;

    let uri = format!("/admin/v1/themes/revisions/{tried}/publish");
    let (status, body) = as_user(&c, "boss", Call::post(&uri, json!({}))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("preset_outdated")),
        "{body}"
    );

    let again = switch(&c, "quiet", "a0000000000000000000000000000002").await;
    let tokens = json_file(&stored(&c, &again).await, "theme.tokens.json");
    assert_eq!(tokens["colors"]["buy"], "#7a1f1f");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_follow_up_is_not_blamed_for_the_request_before_it(db: PgPool) {
    let c = setup(&db, "preset-chain", &source()).await;
    let (first, second, third) = (
        "Pridaj telefón do hlavičky",
        "Pridaj telefón do pätičky",
        "Zväčši nadpis",
    );
    let header = [
        (BAR, "<header>bar phone</header>\n"),
        ("checks/header.spec.ts", "header\n"),
    ];
    let footer = [
        (FOOTER, "<footer>phone</footer>\n"),
        ("checks/footer.spec.ts", "footer\n"),
    ];
    let title = [("src/pages/index.astro", "<h1>X</h1>\n")];
    let step = ai_steps(&c, &[(first, &header), (second, &footer), (third, &title)]).await;
    build(&c, &step[2], "a0000000000000000000000000000001").await;
    publish(&c, &step[2]).await;

    let version = switch(&c, "quiet", "a0000000000000000000000000000002").await;
    assert_eq!(left_out(&c, &version).await["edits"], json!([first]));
    let checks = async |revision: &str| -> Vec<String> {
        let files = stored(&c, revision).await.into_keys();
        files.filter(|p| p.starts_with("checks/")).collect()
    };
    assert_eq!(
        checks(&version).await,
        ["checks/footer.spec.ts", "checks/header.spec.ts.off"]
    );
    let back = switch(&c, "plain", "a0000000000000000000000000000003").await;
    assert_eq!(
        checks(&back).await,
        ["checks/footer.spec.ts", "checks/header.spec.ts"]
    );

    let lost = format!("theme-sources/{}/{}.tar.gz", c.shop.tenant, step[0]);
    c.s.storage.private.delete(&Path::from(lost)).await.unwrap();
    let version = ok(&c, Call::post(SWITCH, json!({ "preset": "quiet" }))).await;
    let edits = left_out(&c, version["id"].as_str().unwrap()).await["edits"].clone();
    assert_eq!(edits, json!([first, second, third]));
}
