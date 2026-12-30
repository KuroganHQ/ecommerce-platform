use axum::http::StatusCode;
use commerce::themes::archive::Source;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::home::Ctx;
use crate::theme_presets::{
    DEFAULT, as_user, build, change_look, ok, publish, put_source, setup, source, stored, switch,
};

const LIBRARY: &str = "/admin/v1/themes/components";
const ADD: &str = "/admin/v1/themes/revisions/components";
const OWN: &str = "a0000000000000000000000000000001";
const WITH_THEM: &str = "a0000000000000000000000000000002";
const HOLDER: &str = "src/sections/component.astro";

fn component(key: &str, name: &str) -> Value {
    json!({ "key": key, "name": { "en": name }, "category": "text", "settings": [] })
}

fn file(key: &str, ext: &str) -> String {
    format!("src/sections/custom/{key}.{ext}")
}

fn with(mut source: Source, files: &[(String, &str)]) -> Source {
    for (path, text) in files {
        source.files.insert(path.clone(), text.as_bytes().to_vec());
    }
    source
}

async fn shows(c: &Ctx, artifact: &str, components: &[Value]) {
    sqlx::query("UPDATE platform.theme_artifacts SET components = $2, sections = $3 WHERE id = $1")
        .bind(artifact)
        .bind(json!(components))
        .bind(["component", "hero"])
        .execute(&c.runtime)
        .await
        .unwrap();
}

async fn new_default(c: &Ctx) {
    let files = [
        (HOLDER.to_owned(), "holder"),
        (file("banner", "astro"), "ready-made banner"),
        (file("banner", "json"), "{}"),
        (file("steps", "astro"), "ready-made steps"),
        (file("steps", "json"), "{}"),
        ("src/pages/index.astro".to_owned(), "new home page"),
    ];
    let source = with(source(), &files);
    put_source(c, "theme-sources/default/x.tar.gz", &source).await;
    let library = [component("banner", "Banner"), component("steps", "Steps")];
    shows(c, DEFAULT, &library).await;
}

fn keys(list: &Value) -> Vec<&str> {
    let list = list.as_array().unwrap().iter();
    list.map(|c| c["key"].as_str().unwrap()).collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_of_its_own_gets_the_components_it_lacks_and_keeps_its_files(db: PgPool) {
    let c = setup(&db, "own-theme", &source()).await;
    let live = switch(&c, "quiet", OWN).await;
    let own = with(
        Source {
            files: stored(&c, &live).await,
        },
        &[
            (file("banner", "astro"), "banner of the shop"),
            (file("banner", "json"), "{}"),
        ],
    );
    let archive = format!("theme-sources/{}/{live}.tar.gz", c.shop.tenant);
    put_source(&c, &archive, &own).await;
    shows(&c, OWN, &[component("banner", "Our banner")]).await;
    new_default(&c).await;

    let library = ok(&c, Call::get(LIBRARY)).await;
    assert_eq!(library["ready_made"], json!([]), "that banner is their own");
    assert_eq!(keys(&library["missing"]), ["steps"]);
    assert_eq!(library["version"], json!(null));

    let version = ok(&c, Call::post(ADD, json!({}))).await;
    assert_eq!(version["change"], "components");
    assert_eq!(version["parent_id"], json!(live));
    let id = version["id"].as_str().unwrap();
    let mut expected = own.files;
    expected.insert(HOLDER.into(), b"holder".to_vec());
    expected.insert(file("steps", "astro"), b"ready-made steps".to_vec());
    expected.insert(file("steps", "json"), b"{}".to_vec());
    let files = stored(&c, id).await;
    assert!(
        files == expected,
        "files are only added: {:?}",
        files.keys()
    );
    let library = ok(&c, Call::get(LIBRARY)).await;
    assert_eq!(library["version"]["id"], version["id"]);

    build(&c, id, WITH_THEM).await;
    let both = [
        component("banner", "Our banner"),
        component("steps", "Steps"),
    ];
    shows(&c, WITH_THEM, &both).await;
    publish(&c, id).await;
    let library = ok(&c, Call::get(LIBRARY)).await;
    assert_eq!(
        library,
        json!({ "ready_made": ["steps"], "missing": [], "version": null })
    );
    let (status, body) = as_user(&c, "boss", Call::post(ADD, json!({}))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("no_new_components"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_on_the_standard_theme_has_them_all(db: PgPool) {
    let c = setup(&db, "standard", &source()).await;
    new_default(&c).await;
    testkit::staff(&c.runtime, c.shop.tenant, "helper", "staff").await;

    let (status, library) = as_user(&c, "helper", Call::get(LIBRARY)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(library["ready_made"], json!(["banner", "steps"]));
    assert_eq!(library["missing"], json!([]));
    let (status, _) = as_user(&c, "helper", Call::post(ADD, json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = as_user(&c, "boss", Call::post(ADD, json!({}))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("no_new_components"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_files_that_new_components_import_come_along(db: PgPool) {
    let c = setup(&db, "helpers", &source()).await;
    let live = switch(&c, "quiet", OWN).await;
    let own = with(
        Source {
            files: stored(&c, &live).await,
        },
        &[("src/lib/words.ts".to_owned(), "words of the shop")],
    );
    let archive = format!("theme-sources/{}/{live}.tar.gz", c.shop.tenant);
    put_source(&c, &archive, &own).await;
    let import = "---\nimport Heading from \"../../components/Heading.astro\";\n\
                  import { words } from '../../lib/words';\n---\n";
    let ready_made = with(
        source(),
        &[
            (file("steps", "astro"), import),
            (file("steps", "json"), "{}"),
            (
                "src/components/Heading.astro".to_owned(),
                "---\nimport { size } from \"../lib/sizes\";\n---\n",
            ),
            ("src/lib/sizes.ts".to_owned(), "export * from './deep';"),
            ("src/lib/deep/index.ts".to_owned(), "export const size = 1;"),
            ("src/lib/words.ts".to_owned(), "words of the platform"),
            ("src/lib/other.ts".to_owned(), "nobody asks for it"),
        ],
    );
    put_source(&c, "theme-sources/default/x.tar.gz", &ready_made).await;
    shows(&c, DEFAULT, &[component("steps", "Steps")]).await;

    let version = ok(&c, Call::post(ADD, json!({}))).await;
    let mut files = stored(&c, version["id"].as_str().unwrap()).await;
    files.retain(|path, bytes| own.files.get(path) != Some(bytes));
    let added: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        added,
        [
            "src/components/Heading.astro",
            "src/lib/deep/index.ts",
            "src/lib/sizes.ts",
            "src/sections/custom/steps.astro",
            "src/sections/custom/steps.json",
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_made_before_a_newer_change_does_not_take_it_back(db: PgPool) {
    let c = setup(&db, "outdated", &source()).await;
    switch(&c, "quiet", OWN).await;
    new_default(&c).await;
    let made = ok(&c, Call::post(ADD, json!({}))).await;
    let id = made["id"].as_str().unwrap();
    build(&c, id, WITH_THEM).await;

    change_look(&c, "colors", "buy", "#7a1f1f").await;
    let uri = format!("/admin/v1/themes/revisions/{id}/publish");
    let (status, body) = as_user(&c, "boss", Call::post(&uri, json!({}))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("preset_outdated"))
    );
    let library = ok(&c, Call::get(LIBRARY)).await;
    assert_eq!(library["version"], json!(null), "it has to be made again");

    let again = ok(&c, Call::post(ADD, json!({}))).await;
    let id = again["id"].as_str().unwrap();
    let tokens = stored(&c, id).await["theme.tokens.json"].clone();
    assert!(String::from_utf8(tokens).unwrap().contains("#7a1f1f"));
    build(&c, id, "a0000000000000000000000000000003").await;
    publish(&c, id).await;
}
