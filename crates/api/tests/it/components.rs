use axum::http::StatusCode;
use commerce::home::Shown;
use commerce::themes::{self, ArtifactKind};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::home::{Ctx, DRAFT, PUBLISH, setup};
use crate::themes::{artifact_with, default_theme};

const OLDER: &str = "c0000000000000000000000000000001";
const NEWER: &str = "c0000000000000000000000000000002";

fn logo_strip() -> Value {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../../../fixtures/components/schemas.json")).unwrap();
    fixtures["good"][0]["stored"].clone()
}

fn logo_strip_of_the_theme() -> Value {
    let file: Value = serde_json::from_str(include_str!(
        "../../../../themes/conversion/src/sections/custom/logo-strip.json"
    ))
    .unwrap();
    json!(commerce::components::parse("logo-strip", &file).unwrap())
}

fn component(key: &str, settings: Value) -> Value {
    json!({ "key": key, "name": { "en": key }, "category": "text", "settings": settings })
}

impl Ctx {
    async fn version(&self, artifact: &str, components: &Value) -> Uuid {
        let own = json!({ "sections": ["component", "hero"], "components": components });
        themes::register_artifact(
            &self.runtime,
            &self.s.storage,
            artifact,
            ArtifactKind::Theme,
            None,
            artifact_with(artifact, own),
        )
        .await
        .unwrap();
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO theme_revisions (tenant_id, number, artifact_id, status, created_by)
             SELECT $1, max(number) + 1, $2, 'ready', 'o' FROM theme_revisions RETURNING id",
        )
        .bind(self.shop.tenant)
        .bind(artifact)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn go_live(&self, version: Uuid) {
        self.sql("UPDATE theme_active SET revision_id = $1", version)
            .await;
    }

    async fn page(&self, headers: &[(&str, &str)], market: Uuid) -> Value {
        let mut call = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", market.to_string());
        for (name, value) in headers {
            call = call.header(name, (*value).to_owned());
        }
        let (status, body, _) = call.send(&self.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn refusal(&self, settings: Value) -> (Value, Value) {
        let draft = json!({ "hero": {}, "sections": [section("s-a", "logo-strip", settings)] });
        let (status, body) = self.admin(Call::put(DRAFT, draft)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        (body["field"].clone(), body["code"].clone())
    }
}

async fn shop_with(db: &PgPool, slug: &str, components: &Value) -> Ctx {
    let c = setup(db, slug).await;
    default_theme(&c.s, &c.runtime).await;
    let live = c.version(OLDER, components).await;
    c.go_live(live).await;
    c
}

fn section(id: &str, component: &str, settings: Value) -> Value {
    json!({ "id": id, "type": "component", "component": component, "settings": settings })
}

fn everything(picture: Uuid, product: Uuid, category: Uuid) -> Value {
    let photo = |cs: &str| json!({ "asset_id": picture, "alt": { "cs": cs } });
    json!({
        "heading": { "cs": "Značky", "sk": "Značky u nás" },
        "story": { "cs": "První.\n\n  Druhý." },
        "body": { "cs": "<p onclick=\"x()\">Ahoj <strong>vy</strong></p><script>x()</script>" },
        "photo": photo("Dílna"),
        "link": "/c/tricka",
        "note": { "cs": "  " },
        "more": { "label": { "cs": " Víc ", "sk": "" }, "href": " https://example.com/ " },
        "look": "plain",
        "wide": true,
        "columns": -1,
        "goods": [product],
        "shelf": category,
        "logos": [
            { "image": photo("Bobr"), "heading": { "cs": "Bobr" } },
            {},
            { "heading": { "cs": "Bez obrázku" } },
        ],
    })
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_type_of_setting_is_stored_and_shown(db: PgPool) {
    let c = shop_with(&db, "comp-all", &json!([logo_strip()])).await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let category: Uuid = sqlx::query_scalar("SELECT id FROM categories LIMIT 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let own = section(
        "s-all",
        "logo-strip",
        everything(picture, c.shop.product, category),
    );
    c.publish(&json!({ "hero": {}, "sections": [own] })).await;

    let editor = c.editor().await;
    assert_eq!(editor["sections"], json!([own]));
    assert_eq!(editor["components"], json!([logo_strip()]));

    let page = c.home(c.shop.cz).await;
    let shown = &page["sections"][1];
    assert_eq!(
        (&shown["id"], &shown["type"], &shown["component"]),
        (&json!("s-all"), &json!("component"), &json!("logo-strip"))
    );
    let s = &shown["settings"];
    assert_eq!(s["heading"], "Značky");
    assert_eq!(s.get("note"), None, "a blank text is none");
    assert_eq!(s["story"], json!(["První.", "Druhý."]));
    assert_eq!(s["body"]["content_html"], "<p>Ahoj <strong>vy</strong></p>");
    assert_eq!(s["photo"]["alt"], "Dílna");
    assert_eq!(s["photo"]["width"], 640);
    assert_eq!(s["link"], "/c/tricka");
    assert_eq!(
        s["more"],
        json!({ "label": "Víc", "href": "https://example.com/" })
    );
    assert_eq!(
        (&s["look"], &s["wide"], &s["dark"], &s["columns"]),
        (&json!("plain"), &json!(true), &json!(true), &json!(-1))
    );
    assert_eq!(s["goods"][0]["id"], c.shop.product.to_string());
    assert!(s["shelf"]["href"].as_str().unwrap().starts_with("/c/"));
    assert_eq!(
        s["logos"].as_array().unwrap().len(),
        1,
        "an item without its picture, or with nothing in it, does not show: {s}"
    );
    assert_eq!(s["logos"][0]["heading"], "Bobr");
    let tags = page["cache"]["tags"].as_array().unwrap();
    assert!(tags.contains(&json!(format!("product:{}", c.shop.product))));
    assert!(tags.contains(&json!(format!("category:{category}"))));

    let slovak = &c.home(c.shop.sk).await["sections"][1]["settings"];
    assert_eq!(slovak["heading"], "Značky u nás");
    assert_eq!(
        slovak["logos"][0]["heading"], "Bobr",
        "another language stands in"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_value_that_does_not_fit_is_refused_with_its_place(db: PgPool) {
    let c = shop_with(&db, "comp-refused", &json!([logo_strip()])).await;
    let rival = testkit::storefront::shop(&c.runtime, "comp-rival").await;
    let theirs = c.asset(rival.tenant, "ready").await;
    let gone = Uuid::now_v7();
    let html = |chars: usize| json!({ "cs": "x".repeat(chars) });
    for (settings, field, code) in [
        (json!({ "heading": "Ahoj" }), "heading", "invalid_home"),
        (
            json!({ "heading": { "cs": "x".repeat(61) } }),
            "heading.cs",
            "invalid_home",
        ),
        (json!({ "body": html(5_001) }), "body.cs", "invalid_home"),
        (
            json!({ "story": { "cs": "řádek\n".repeat(21) } }),
            "story.cs",
            "invalid_home",
        ),
        (
            json!({ "link": "javascript:alert(1)" }),
            "link",
            "invalid_href",
        ),
        (json!({ "link": "//evil.example" }), "link", "invalid_href"),
        (
            json!({ "more": { "label": {}, "href": "javascript:alert(1)" } }),
            "more.href",
            "invalid_href",
        ),
        (
            json!({ "more": { "label": html(31), "href": "/" } }),
            "more.label",
            "invalid_home",
        ),
        (json!({ "look": "loud" }), "look", "invalid_home"),
        (json!({ "wide": "yes" }), "wide", "invalid_home"),
        (json!({ "columns": 7 }), "columns", "invalid_home"),
        (json!({ "goods": [gone] }), "goods", "unknown_reference"),
        (json!({ "shelf": gone }), "shelf", "unknown_reference"),
        (
            json!({ "photo": { "asset_id": theirs } }),
            "photo",
            "invalid_home_image",
        ),
        (
            json!({ "logos": [{}, { "image": { "asset_id": theirs } }] }),
            "logos.1.image",
            "invalid_home_image",
        ),
        (
            json!({ "logos": [{ "heading": html(41) }] }),
            "logos.0.heading.cs",
            "invalid_home",
        ),
        (json!({ "logos": ["x"] }), "logos.0", "invalid_home"),
        (
            json!({ "logos": vec![json!({}); 13] }),
            "logos",
            "invalid_home",
        ),
    ] {
        let expected = (json!(format!("s-a.{field}")), json!(code));
        assert_eq!(c.refusal(settings.clone()).await, expected, "{settings}");
    }
    let named = section("s-a", "Logo Strip", json!({}));
    let draft = json!({ "hero": {}, "sections": [named] });
    let (_, body) = c.admin(Call::put(DRAFT, draft)).await;
    assert_eq!(body["field"], "s-a.component", "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_version_that_renders_decides_what_shows(db: PgPool) {
    let text = |id: &str| json!({ "id": id, "type": "text", "label": { "en": id }, "max": 60 });
    let link = json!({ "id": "link", "type": "url", "label": { "en": "Link" } });
    let older = json!([component(
        "note",
        json!([text("title"), text("link"), text("gone")])
    )]);
    let c = shop_with(&db, "comp-versions", &older).await;
    let settings = json!({
        "title": { "cs": "Ahoj" }, "link": { "cs": "Text" }, "gone": { "cs": "Pryč" },
        "later": "javascript:alert(1)",
    });
    let note = section("s-note", "note", settings.clone());
    let unknown = section(
        "s-new",
        "new",
        json!({ "link": "javascript:alert(1)", "title": 5 }),
    );
    c.publish(&json!({ "hero": {}, "sections": [note, unknown] }))
        .await;
    let live = c.home(c.shop.cz).await;
    let ids = |page: &Value| -> Vec<Value> {
        let sections = page["sections"].as_array().unwrap().iter();
        sections.map(|s| s["id"].clone()).collect()
    };
    assert_eq!(
        ids(&live),
        ["hero", "s-note"],
        "the live theme has no component named new"
    );
    assert_eq!(
        live["sections"][1]["settings"],
        json!({ "title": "Ahoj", "link": "Text", "gone": "Pryč" })
    );
    assert_eq!(
        c.editor().await["sections"],
        json!([note, unknown]),
        "all of it is kept"
    );

    let mut later = link.clone();
    later["id"] = json!("later");
    c.version(
        NEWER,
        &json!([
            component("new", json!([text("title"), link])),
            component("note", json!([text("title"), link, later])),
        ]),
    )
    .await;
    let new = c.page(&[("x-theme-artifact", NEWER)], c.shop.cz).await;
    assert_eq!(ids(&new), ["hero", "s-note", "s-new"]);
    assert_eq!(
        new["sections"][1]["settings"],
        json!({ "title": "Ahoj" }),
        "a value that does not fit the version, or was never checked, is not shown"
    );
    assert_eq!(new["sections"][2]["settings"], json!({}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_without_a_component_in_use_says_so(db: PgPool) {
    let both = json!([component("ab", json!([])), component("cd", json!([]))]);
    let c = shop_with(&db, "comp-lost", &both).await;
    let sections = json!([
        section("s-ab", "ab", json!({})),
        section("s-cd", "cd", json!({})),
        section("s-ef", "ef", json!({})),
    ]);
    c.publish(&json!({ "hero": {}, "sections": sections }))
        .await;
    let new = c.version(NEWER, &json!([component("cd", json!([]))])).await;
    let uri = format!("/admin/v1/themes/revisions/{new}");
    let (status, body) = c.admin(Call::get(&uri)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lost_sections"], json!([sections[0]]));
    assert_eq!(body["lost_components"], json!([both[0]]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_editor_says_what_a_component_lacks(db: PgPool) {
    let c = shop_with(&db, "comp-lacks", &json!([logo_strip()])).await;
    let empty = section(
        "s-empty",
        "logo-strip",
        json!({ "heading": { "cs": "Značky" } }),
    );
    c.save(&json!({ "hero": {}, "sections": [empty] })).await;
    let editor = c.editor().await;
    let gaps = editor["empty_sections"].as_array().unwrap();
    assert!(
        gaps.contains(
            &json!({ "section": "s-empty", "market": c.shop.cz, "reason": "incomplete" })
        )
    );
    assert!(
        editor["missing_translations"]
            .as_array()
            .unwrap()
            .contains(&json!({ "section": "s-empty", "locale": "sk" }))
    );

    let picture = c.asset(c.shop.tenant, "ready").await;
    let logos = |alt: Value| {
        let story = json!({ "cs": "Příběh" });
        let logos = json!([{ "image": { "asset_id": picture, "alt": alt } }]);
        json!({ "hero": {}, "sections": [
            section("s-a", "logo-strip", json!({ "story": story, "logos": logos })),
        ]})
    };
    let saved = c.save(&logos(json!({}))).await;
    let (status, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        (&body["code"], &body["field"]),
        (
            &json!("home_picture_undescribed"),
            &json!("s-a.logos.0.image.alt")
        )
    );
    c.publish(&logos(json!({ "cs": "Bobr" }))).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_is_checked_with_every_component_at_its_limits(db: PgPool) {
    let mut all = vec![logo_strip()];
    all.extend((0..11).map(|i| component(&format!("c{i}"), json!([]))));
    let c = shop_with(&db, "comp-limits", &json!(all)).await;
    let expires = chrono::Utc::now().timestamp() + 3000;
    let keys = c.s.themes.as_ref().unwrap();
    let page = async |n: u8| {
        let token = keys.home_token(
            c.shop.tenant,
            Uuid::now_v7(),
            expires,
            Shown::Components { page: n },
        );
        c.page(&[("x-preview-token", &token)], c.shop.cz).await
    };
    let names = |page: &Value| -> Vec<Value> {
        let sections = page["sections"].as_array().unwrap().iter().skip(1);
        sections.map(|s| s["component"].clone()).collect()
    };
    let first = page(0).await;
    assert_eq!(first["cache"]["public"], false);
    assert_eq!(names(&first).len(), 11, "as many as fit under a hero");
    assert_eq!(names(&page(1).await), ["c10"]);
    assert_eq!(names(&page(2).await), Vec::<Value>::new());

    let s = &first["sections"][1]["settings"];
    let chars = |v: &Value| v.as_str().unwrap().chars().count();
    assert_eq!((chars(&s["heading"]), chars(&s["note"])), (60, 200));
    let story = s["story"].as_array().unwrap();
    let written = story.iter().map(chars).sum::<usize>() + story.len() - 1;
    assert_eq!((story.len(), written), (20, 2000));
    assert_eq!(chars(&s["body"]["content_html"]), 5000);
    assert_eq!(chars(&s["photo"]["alt"]), 300);
    assert_eq!((&s["columns"], &s["wide"]), (&json!(6), &json!(true)));
    assert_eq!(s["goods"].as_array().unwrap().len(), 8);
    assert_eq!(s["logos"].as_array().unwrap().len(), 12);
    assert_eq!(chars(&s["logos"][11]["heading"]), 40);
    let srcset = s["logos"][11]["image"]["srcset"].as_str().unwrap();
    assert!(
        srcset.contains(" 320w, ") && srcset.ends_with(" 1280w"),
        "{srcset}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_that_takes_fewer_items_shows_the_first_ones_whole(db: PgPool) {
    let label = json!({ "en": "A" });
    let of = |max: u32| {
        let photo = json!({ "id": "image", "type": "image", "label": label, "required": true });
        json!([component(
            "note",
            json!([
                { "id": "rows", "type": "list", "label": label, "max": max, "item": [photo] },
                { "id": "goods", "type": "products", "label": label, "max": max },
            ])
        )])
    };
    let c = shop_with(&db, "comp-fewer", &of(3)).await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let row = |cs: &str| json!({ "image": { "asset_id": picture, "alt": { "cs": cs } } });
    let products = [c.shop.product, Uuid::now_v7(), Uuid::now_v7()];
    let settings = json!({ "rows": [row("a"), row("b"), row("c")] });
    c.publish(&json!({ "hero": {}, "sections": [section("s-n", "note", settings.clone())] }))
        .await;
    let fewer = c.version(NEWER, &of(2)).await;
    let shown = c.page(&[("x-theme-artifact", NEWER)], c.shop.cz).await;
    let rows = &shown["sections"][1]["settings"]["rows"];
    assert_eq!(rows.as_array().map(Vec::len), Some(2), "{shown}");
    assert_eq!(rows[1]["image"]["alt"], "b");

    c.go_live(fewer).await;
    let draft = json!({ "hero": {}, "sections": [section("s-n", "note", settings)] });
    let (status, body) = c.admin(Call::put(DRAFT, draft)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["field"], "s-n.rows");
    assert!(
        body["detail"].as_str().unwrap().contains("1 too many"),
        "{body}"
    );
    let goods = json!({ "goods": products });
    let draft = json!({ "hero": {}, "sections": [section("s-n", "note", goods)] });
    let (_, body) = c.admin(Call::put(DRAFT, draft)).await;
    assert_eq!(body["field"], "s-n.goods", "{body}");
    assert!(
        body["detail"].as_str().unwrap().contains("1 too many"),
        "{body}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_that_is_a_link_needs_a_name(db: PgPool) {
    let c = shop_with(&db, "comp-link-name", &json!([logo_strip_of_the_theme()])).await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let logo = |image: Value, link: &str| {
        let mut image = image;
        image["asset_id"] = json!(picture);
        json!({ "image": image, "link": link })
    };
    let page = |logos: Value| json!({ "hero": {}, "sections": [section("s-l", "logo-strip", json!({ "logos": logos }))] });
    let named = logo(json!({ "alt": { "cs": "Bobr" } }), "/blog");
    let bare = logo(json!({ "decorative": true }), "/blog");
    let saved = c.save(&page(json!([named, bare]))).await;
    let (status, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        (&body["code"], &body["field"]),
        (
            &json!("home_picture_undescribed"),
            &json!("s-l.logos.1.image.alt")
        )
    );
    c.sql(
        "UPDATE home_versions SET number = 1 WHERE number IS NULL AND id <> $1",
        Uuid::nil(),
    )
    .await;
    let shown = c.home(c.shop.cz).await;
    let logos = shown["sections"][1]["settings"]["logos"]
        .as_array()
        .unwrap();
    assert_eq!(
        logos.len(),
        1,
        "a link without a name does not show: {shown}"
    );

    c.sql("DELETE FROM home_versions WHERE id <> $1", Uuid::nil())
        .await;
    c.publish(&page(json!([
        named,
        logo(json!({ "decorative": true }), "")
    ])))
    .await;
}
