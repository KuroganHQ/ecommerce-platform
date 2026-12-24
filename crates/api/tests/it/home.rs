use std::time::Duration;

use axum::http::StatusCode;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;
use crate::experiments::{ready_with, start, start_with};
use crate::themes::default_theme;

const HOME: &str = "/admin/v1/home";
const PREVIEW: &str = "/admin/v1/home/preview";
const DRAFT: &str = "/admin/v1/home/draft";
const PUBLISH: &str = "/admin/v1/home/publish";
const VERSIONS: &str = "/admin/v1/home/versions";

pub struct Ctx {
    pub s: api::AppState,
    pub runtime: PgPool,
    pub shop: Shop,
    pub clerk: String,
}

pub async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(db, 8).await;
    let shop = testkit::storefront::shop(&runtime, slug).await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        runtime,
        shop,
        clerk: sign(&claims("clerk")),
    }
}

impl Ctx {
    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.clerk)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn home(&self, market: Uuid) -> Value {
        let (status, body, _) = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", market.to_string())
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn hero(&self, market: Uuid) -> Value {
        self.home(market).await["hero"].clone()
    }

    async fn save(&self, draft: &Value) -> Value {
        let (status, body) = self.admin(Call::put(DRAFT, draft.clone())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        json!({ "draft": body["id"] })
    }

    async fn publish(&self, draft: &Value) {
        let saved = self.save(draft).await;
        let (status, body) = self.admin(Call::post(PUBLISH, saved)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    async fn refused(&self, call: Call<'_>, why: &str) {
        let (status, body) = self.admin(call).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some(why))
        );
    }

    async fn versions(&self) -> Vec<Value> {
        let (status, body) = self.admin(Call::get(VERSIONS)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["items"].as_array().unwrap().clone()
    }

    async fn restore(&self, version: &Value) {
        let uri = format!("{VERSIONS}/{}/restore", version["id"].as_str().unwrap());
        let (status, body) = self.admin(Call::post(&uri, json!({}))).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    pub async fn asset(&self, tenant: Uuid, status: &str) -> Uuid {
        let mut tx = tenant_tx(&self.runtime, tenant).await.unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO assets (tenant_id, key, status, variants) VALUES ($1, 'o', $2, $3)
             RETURNING id",
        )
        .bind(tenant)
        .bind(status)
        .bind(json!([
            { "key": "media/x/640.jpeg", "width": 640, "height": 480, "format": "jpeg", "bytes": 1 },
        ]))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn shoppers_see_the_hero_once_staff_publish_the_draft(db: PgPool) {
    let c = setup(&db, "home-publish").await;
    let before = c.hero(c.shop.cz).await;

    let hero = json!({
        "title": {"cs": "Zimní výprodej", "sk": "Zimný výpredaj"},
        "cta": {"cs": "Vybrat si"},
    });
    let saved = c.save(&json!({ "hero": hero })).await;
    assert_eq!(c.hero(c.shop.cz).await, before, "a draft is not live");

    let (status, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let cz = c.hero(c.shop.cz).await;
    assert_eq!(cz["title"], "Zimní výprodej");
    assert_eq!(cz["cta"]["label"], "Vybrat si");
    assert_eq!(cz["subtitle"], before["subtitle"], "an empty field");
    assert_eq!(cz["image"], before["image"]);
    assert_eq!(c.hero(c.shop.sk).await["title"], "Zimný výpredaj");
}

fn title(text: &str) -> Value {
    json!({ "hero": { "title": { "cs": text } } })
}

fn outline(home: &Value) -> Vec<(&str, &str)> {
    home["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            (
                s["type"].as_str().unwrap(),
                s["layout"].as_str().unwrap_or(""),
            )
        })
        .collect()
}

const STANDARD: [(&str, &str); 6] = [
    ("hero", ""),
    ("categories", "large"),
    ("categories", "small"),
    ("products", "row"),
    ("for_you", ""),
    ("products", "grid"),
];

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_that_never_chose_its_sections_keeps_the_standard_ones(db: PgPool) {
    let c = setup(&db, "home-standard").await;
    let before = c.home(c.shop.cz).await;
    assert_eq!(outline(&before), STANDARD);

    let s = &before["sections"];
    assert_eq!(s[0]["title"], before["hero"]["title"]);
    assert_eq!(s[1]["tiles"], before["categories"]);
    assert_eq!(s[1]["product_count"], 1);
    assert_eq!(s[2]["tiles"], before["categories"]);
    assert_eq!(s[2]["title"], "Nakupujte podle kategorie");
    assert_eq!(s[3]["products"], before["featured"]);
    assert_eq!(s[3]["title"], "Novinky");
    assert_eq!(s[5]["title"], "To nejlepší: trika");
    assert_eq!(s[5]["more"]["href"], "/c/trika");
    assert_eq!(s[5]["products"][0]["id"], c.shop.product.to_string());

    c.publish(&title("Jaro")).await;
    let after = c.home(c.shop.cz).await;
    assert_eq!(outline(&after), STANDARD, "a shop with only a hero");
    assert_eq!(after["sections"][0]["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_earlier_version_can_be_put_back(db: PgPool) {
    let c = setup(&db, "home-undo").await;
    let before = c.hero(c.shop.cz).await;
    for text in ["Jaro", "Léto"] {
        c.publish(&title(text)).await;
    }

    let list = c.versions().await;
    let shown: Vec<_> = list
        .iter()
        .map(|v| (v["number"].as_i64(), v["hero"]["title"]["cs"].as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (Some(3), Some("Léto")),
            (Some(2), Some("Jaro")),
            (Some(1), None)
        ],
        "the page before its first change is a version too"
    );
    assert_eq!(list[0]["author_email"], "clerk@example.test");

    c.restore(&list[1]).await;
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
    c.restore(&list[2]).await;
    assert_eq!(c.hero(c.shop.cz).await, before);
    assert_eq!(c.versions().await.len(), 5, "history is never rewritten");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_text_over_its_limit_is_refused(db: PgPool) {
    let c = setup(&db, "home-limits").await;
    for (field, max) in [("title", 80), ("subtitle", 200), ("cta", 30)] {
        let draft = |n: usize| json!({ "hero": { field: { "cs": "ř".repeat(n) } } });
        c.save(&draft(max)).await;
        let (status, body) = c.admin(Call::put(DRAFT, draft(max + 1))).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_home")),
            "{field}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_hero_shows_a_picture_of_the_shop_only(db: PgPool) {
    let c = setup(&db, "home-picture").await;
    let (rival, _) = testkit::tenant(&c.runtime, "home-rival").await;
    let picture = |id: Uuid| json!({ "hero": { "image": { "asset_id": id, "alt": { "cs": "Zimní bunda" } } } });

    c.publish(&picture(c.asset(c.shop.tenant, "ready").await))
        .await;
    let image = c.hero(c.shop.cz).await["image"].clone();
    assert_eq!(image["alt"], "Zimní bunda");
    assert_eq!(image["src"], "/media/x/640.jpeg");

    for (asset, why) in [
        (c.asset(rival, "ready").await, "another shop's"),
        (
            c.asset(c.shop.tenant, "processing").await,
            "not processed yet",
        ),
        (Uuid::now_v7(), "unknown"),
    ] {
        let (status, body) = c.admin(Call::put(DRAFT, picture(asset))).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_home_image")),
            "{why}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_running_test_of_the_hero_locks_it(db: PgPool) {
    let c = setup(&db, "home-locked").await;
    c.publish(&title("Jaro")).await;
    let old = c.versions().await[1].clone();
    let restore = format!("{VERSIONS}/{}/restore", old["id"].as_str().unwrap());
    let saved = c.save(&title("Léto")).await;

    let arms = json!([
        {"key": "control", "weight": 50, "config": {}},
        {"key": "variant", "weight": 50, "config": {"hero": {"title": {"cs": "Podzim"}}}},
    ]);
    let id = start_with(&c.runtime, c.shop.tenant, arms).await;

    let (_, home) = c.admin(Call::get(HOME)).await;
    assert_eq!(home["hero_test"], json!({ "id": id, "name": "homepage" }));
    for call in [
        Call::put(DRAFT, title("Zima")),
        Call::post(PUBLISH, saved),
        Call::post(&restore, json!({})),
    ] {
        c.refused(call, "hero_test_running").await;
    }
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_test_of_something_else_leaves_the_hero_open(db: PgPool) {
    let c = setup(&db, "home-open").await;
    start(&c.runtime, c.shop.tenant).await;
    c.publish(&title("Jaro")).await;
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_editor_starts_from_what_shoppers_see(db: PgPool) {
    let c = setup(&db, "home-editor").await;
    let shown = c.hero(c.shop.sk).await;
    let (status, home) = c.admin(Call::get(HOME)).await;
    assert_eq!(status, StatusCode::OK, "{home}");
    assert_eq!(home["hero"], json!({}));
    assert_eq!(home["hero_test"], Value::Null);
    assert_eq!(home["standard"]["title"]["sk"], shown["title"]);
    assert_eq!(home["standard"]["subtitle"]["sk"], shown["subtitle"]);
    assert_eq!(home["standard"]["cta"]["sk"], shown["cta"]["label"]);

    c.publish(&title("Jaro")).await;
    c.save(&title("Rozepsáno")).await;
    let (_, home) = c.admin(Call::get(HOME)).await;
    assert_eq!(home["hero"]["title"]["cs"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_preview_link_shows_the_draft_in_the_live_theme(db: PgPool) {
    let c = setup(&db, "home-preview").await;
    let preview = |locale: &str| Call::post(PREVIEW, json!({ "locale": locale }));
    let (status, body) = c.admin(preview("cs")).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("no_live_theme"))
    );
    default_theme(&c.s, &c.runtime).await;
    c.publish(&title("Jaro")).await;
    c.save(&title("Léto")).await;

    let mut tokens = Vec::new();
    for (locale, host) in [("cs", "home-preview"), ("sk", "home-preview-sk")] {
        let (status, link) = c.admin(preview(locale)).await;
        assert_eq!(status, StatusCode::OK, "{link}");
        let (page, token) = link["url"]
            .as_str()
            .unwrap()
            .split_once("?preview_token=")
            .unwrap();
        assert_eq!(page, format!("http://preview-1--{host}.localhost:8080/"));
        let resolve =
            format!("/internal/v1/previews/resolve?host=preview-1--{host}.localhost&token={token}");
        let (status, site, _) = Call::get(&resolve).token(SERVICE_TOKEN).send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{site}");
        tokens.push(token.to_owned());
    }

    let (_, revisions) = c.admin(Call::get("/admin/v1/themes/revisions")).await;
    let theme = format!(
        "/admin/v1/themes/revisions/{}/preview",
        revisions["items"][0]["id"].as_str().unwrap()
    );
    let (_, link) = c.admin(Call::post(&theme, json!({}))).await;
    let of_theme = link["url"]
        .as_str()
        .unwrap()
        .split("preview_token=")
        .nth(1)
        .unwrap();
    let forged = tokens[0].replacen(".draft.", ".", 1);
    let (rival, _) = testkit::tenant(&c.runtime, "home-rival").await;
    let hour = chrono::Utc::now().timestamp() + 3000;
    let of_rival =
        c.s.themes
            .as_ref()
            .unwrap()
            .draft_token(rival, Uuid::now_v7(), hour);
    for (token, seen) in [
        (tokens[0].as_str(), "Léto"),
        (of_theme, "Jaro"),
        (forged.as_str(), "Jaro"),
        (of_rival.as_str(), "Jaro"),
    ] {
        let (_, body, _) = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", c.shop.cz.to_string())
            .header("x-preview-token", token.to_owned())
            .send(&c.s)
            .await;
        assert_eq!(body["hero"]["title"], seen, "{token}");
        assert_eq!(
            body["cache"]["public"],
            seen == "Jaro",
            "a draft is never cached"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn promoting_a_winner_drops_the_draft_and_can_be_undone(db: PgPool) {
    let c = setup(&db, "home-winner").await;
    c.publish(&title("Jaro")).await;
    let saved = c.save(&title("Léto")).await;
    let (_, before) = c.admin(Call::get(HOME)).await;
    assert_eq!(before["winner_since"], Value::Null);

    let arms = json!([
        {"key": "control", "weight": 50, "config": {}},
        {"key": "variant", "weight": 50, "config": {"hero": {"title": {"cs": "Podzim"}}}},
    ]);
    let id = start_with(&c.runtime, c.shop.tenant, arms).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::promote(&mut tx, "clerk", id)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(c.hero(c.shop.cz).await["title"], "Podzim");
    let (_, after) = c.admin(Call::get(HOME)).await;
    assert_ne!(after["winner_since"], Value::Null);
    c.refused(Call::post(PUBLISH, saved), "home_draft_changed")
        .await;
    c.refused(Call::put(DRAFT, title("Léto")), "hero_winner_newer")
        .await;
    let mut seen = title("Léto");
    seen["winner_since"] = after["winner_since"].clone();
    c.save(&seen).await;
    c.restore(&c.versions().await[1]).await;
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn publish_puts_only_the_draft_it_names_live(db: PgPool) {
    let c = setup(&db, "home-named").await;
    c.publish(&title("Jaro")).await;
    let mine = c.save(&title("Léto")).await;
    let theirs = c.save(&title("Rozepsáno")).await;
    c.refused(Call::post(PUBLISH, mine), "home_draft_changed")
        .await;
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");

    let (status, _) = c.admin(Call::post(PUBLISH, theirs.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    c.refused(Call::post(PUBLISH, theirs), "home_draft_changed")
        .await;
    assert_eq!(c.versions().await.len(), 3);
}

fn hero_arms() -> Value {
    json!([
        {"key": "control", "weight": 50, "config": {}},
        {"key": "variant", "weight": 50, "config": {"hero": {"title": {"cs": "Podzim"}}}},
    ])
}

const WAIT: Duration = Duration::from_millis(400);

#[sqlx::test(migrations = "../../migrations")]
async fn a_write_waits_for_a_starting_hero_test_and_is_then_refused(db: PgPool) {
    let c = setup(&db, "home-race-start").await;
    c.publish(&title("Jaro")).await;
    let old = c.versions().await[1].clone();
    let restore = format!("{VERSIONS}/{}/restore", old["id"].as_str().unwrap());
    let saved = c.save(&title("Léto")).await;
    let id = ready_with(&c.runtime, c.shop.tenant, hero_arms()).await;

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::start(&mut tx, "boss", id)
        .await
        .unwrap();
    let commit = async {
        tokio::time::sleep(WAIT).await;
        tx.commit().await.unwrap();
    };
    tokio::join!(
        commit,
        c.refused(Call::post(PUBLISH, saved), "hero_test_running"),
        c.refused(Call::put(DRAFT, title("Zima")), "hero_test_running"),
        c.refused(Call::post(&restore, json!({})), "hero_test_running"),
    );
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_write_waits_for_a_winner_and_does_not_replace_it(db: PgPool) {
    let c = setup(&db, "home-race-winner").await;
    let id = start_with(&c.runtime, c.shop.tenant, hero_arms()).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::stop(&mut tx, "boss", id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let saved = c.save(&title("Léto")).await;

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::promote(&mut tx, "boss", id)
        .await
        .unwrap();
    let commit = async {
        tokio::time::sleep(WAIT).await;
        tx.commit().await.unwrap();
    };
    tokio::join!(
        commit,
        c.refused(Call::post(PUBLISH, saved), "home_draft_changed"),
        c.refused(Call::put(DRAFT, title("Zima")), "hero_winner_newer"),
    );
    assert_eq!(c.hero(c.shop.cz).await["title"], "Podzim");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_hero_test_waits_for_a_write_before_it_starts(db: PgPool) {
    let c = setup(&db, "home-race-write").await;
    let id = ready_with(&c.runtime, c.shop.tenant, hero_arms()).await;
    let mut write = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let hero = commerce::home::HomeHero::default();
    commerce::home::save_draft(&mut write, "clerk", &hero, None)
        .await
        .unwrap();

    let mut test = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let mut start = Box::pin(commerce::experiments::start(&mut test, "boss", id));
    assert!(tokio::time::timeout(WAIT, &mut start).await.is_err());
    write.commit().await.unwrap();
    start.await.unwrap();
}
