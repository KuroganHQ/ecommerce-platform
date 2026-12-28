//! Size guides: pages of the shop that products and categories point at, as staff assign them and
//! as a shopper gets them with the product.

use std::time::Duration;

use axum::http::StatusCode;
use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    other: Shop,
    runtime: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, other.tenant, "rival", "owner").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

fn table() -> Value {
    json!({
        "type": "table",
        "caption": " Rozměry v cm ",
        "columns": ["Velikost", "Hrudník"],
        "rows": [["S", "88 <b>až</b> 92"], ["M", "96"]],
    })
}

fn text(locale: &str, title: &str, slug: &str, blocks: Value) -> Value {
    json!({ "locale": locale, "title": title, "slug": slug, "blocks": blocks })
}

fn guide(status: &str, translations: Value) -> Value {
    json!({ "kind": "page", "status": status, "translations": translations })
}

impl Ctx {
    async fn staff(&self, user: &str, shop: &Shop, call: Call<'_>) -> (StatusCode, Value) {
        let (s, b, _) = call
            .token(&sign(&claims(user)))
            .tenant(shop.tenant)
            .send(&self.s)
            .await;
        (s, b)
    }

    async fn ok(&self, call: Call<'_>) -> Value {
        let (status, body) = self.staff("boss", &self.shop, call).await;
        assert!(status.is_success(), "{status} {body}");
        body
    }

    async fn page(&self, body: Value) -> String {
        let key = Uuid::new_v4().to_string();
        let page = self.ok(Call::post("/admin/v1/pages", body).key(&key)).await;
        page["id"].as_str().unwrap().to_owned()
    }

    async fn simple(&self, slug: &str) -> String {
        let html = format!("<p>{slug}</p>");
        let blocks = json!([{ "type": "rich_text", "html": html }]);
        self.page(guide("published", json!([text("cs", slug, slug, blocks)])))
            .await
    }

    async fn category(&self, slug: &str, parent: Option<&str>, guide: Option<&str>) -> String {
        let key = Uuid::new_v4().to_string();
        let body = json!({
            "parent_id": parent,
            "size_guide_id": guide,
            "translations": [{ "locale": "cs", "name": slug, "slug": slug }],
        });
        let category = self
            .ok(Call::post("/admin/v1/categories", body).key(&key))
            .await;
        category["id"].as_str().unwrap().to_owned()
    }

    async fn change_product(&self, id: Uuid, patch: Value) -> (StatusCode, Value) {
        let uri = format!("/admin/v1/products/{id}");
        let mut doc = self.ok(Call::get(&uri)).await;
        for read_only in ["id", "created_at", "updated_at"] {
            doc.as_object_mut().unwrap().remove(read_only);
        }
        for (key, value) in patch.as_object().unwrap() {
            doc[key] = value.clone();
        }
        self.staff("boss", &self.shop, Call::put(&uri, doc)).await
    }

    async fn give(&self, guide: Option<&str>, categories: &[&str]) {
        let patch = json!({ "size_guide_id": guide, "category_ids": categories });
        let (status, body) = self.change_product(self.shop.product, patch).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn product_page(&self, market: Uuid, locale: &str) -> Value {
        let (status, body, _) = Call::get("/storefront/v1/pages/product/tee-cs")
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", market.to_string())
            .header("x-locale", locale)
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn shown_in(&self, market: Uuid, locale: &str) -> Value {
        self.product_page(market, locale).await["size_guide"].clone()
    }

    async fn shown(&self) -> Value {
        self.shown_in(self.shop.cz, "cs").await
    }

    async fn applies(&self, categories: &[&str]) -> Value {
        let query: Vec<String> = categories
            .iter()
            .map(|id| format!("category_id={id}"))
            .collect();
        let uri = format!("/admin/v1/categories/size-guide?{}", query.join("&"));
        self.ok(Call::get(&uri)).await["size_guide"].clone()
    }

    async fn languages(&self, market: Uuid, locales: &[&str]) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE markets SET locales = $2 WHERE id = $1")
            .bind(market)
            .bind(locales)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_table_of_a_page_reaches_every_theme_as_clean_html(db: PgPool) {
    let c = setup(db).await;
    let body = guide(
        "published",
        json!([text("cs", "Velikosti", "velikosti", json!([table()]))]),
    );
    let id = c.page(body).await;
    let stored = c.ok(Call::get(&format!("/admin/v1/pages/{id}"))).await;
    assert_eq!(
        stored["translations"][0]["blocks"][0]["caption"],
        "Rozměry v cm"
    );

    let (_, page, _) = Call::get("/storefront/v1/pages/cms/velikosti")
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(
        page["blocks"][0]["type"], "rich_text",
        "older themes know it"
    );
    let html = page["blocks"][0]["html"].as_str().unwrap();
    for part in [
        "<caption>Rozměry v cm</caption>",
        r#"<th scope="col">Hrudník</th>"#,
        r#"<th scope="row">S</th>"#,
        "<td>88 &lt;b&gt;až&lt;/b&gt; 92</td>",
        r#"tabindex="0""#,
    ] {
        assert!(html.contains(part), "{part} in {html}");
    }

    for (field, value) in [
        ("caption", json!(" ")),
        ("columns", json!([])),
        ("rows", json!([])),
        ("rows", json!([["S"]])),
        ("rows", json!([["S", "x".repeat(201)]])),
    ] {
        let mut wrong = table();
        wrong[field] = value;
        let body = guide("draft", json!([text("cs", "X", "x", json!([wrong]))]));
        let (status, err) = c
            .staff(
                "boss",
                &c.shop,
                Call::post("/admin/v1/pages", body).key(field),
            )
            .await;
        assert_eq!(
            (status, err["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_blocks")),
            "{field}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopper_gets_the_guide_only_while_it_can_be_read(db: PgPool) {
    let c = setup(db).await;
    assert_eq!(c.shown().await, Value::Null, "no guide, nothing new");

    let blocks = json!([
        { "type": "rich_text", "html": "<p onclick=\"x()\">Měřte<script>alert(1)</script></p>" },
        { "type": "product_grid", "title": "Tipy", "product_ids": [c.shop.product] },
        table(),
    ]);
    let texts = json!([text("cs", "Velikosti triček", "velikosti", blocks)]);
    let id = c.page(guide("published", texts.clone())).await;
    c.give(Some(&id), &[]).await;
    let shown = c.shown().await;
    assert_eq!(shown["title"], "Velikosti triček");
    assert_eq!(shown["href"], "/pages/velikosti");
    let blocks = shown["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 2, "a guide sells nothing: {blocks:?}");
    assert_eq!(blocks[0]["html"], "<p>Měřte</p>");

    let uri = format!("/admin/v1/pages/{id}");
    let mut later = guide("published", texts.clone());
    later["published_at"] = json!("2099-01-01T00:00:00Z");
    let empty = json!([text(
        "cs",
        "Velikosti",
        "velikosti",
        json!([{ "type": "rich_text", "html": "<p></p>" }])
    )]);
    for (hidden, why) in [
        (guide("draft", texts.clone()), "a draft"),
        (later, "not yet published"),
        (guide("published", empty), "without a text"),
    ] {
        c.ok(Call::put(&uri, hidden)).await;
        assert_eq!(c.shown().await, Value::Null, "{why}");
    }

    let mut again = guide("published", texts);
    again["published_at"] = json!("2026-01-01T00:00:00Z");
    c.ok(Call::put(&uri, again)).await;
    assert_eq!(c.shown().await["title"], "Velikosti triček");
    c.ok(Call::delete(&uri)).await;
    assert_eq!(c.shown().await, Value::Null, "deleted");
    let product = c
        .ok(Call::get(&format!("/admin/v1/products/{}", c.shop.product)))
        .await;
    assert_eq!(product["size_guide_id"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_guide_speaks_the_language_of_the_shopper_or_of_the_market(db: PgPool) {
    let c = setup(db).await;
    c.languages(c.shop.cz, &["cs", "sk", "en"]).await;
    let say = |s: &str| json!([{ "type": "rich_text", "html": format!("<p>{s}</p>") }]);
    let id = c
        .page(guide(
            "published",
            json!([
                text("cs", "Velikosti", "velikosti", say("cs")),
                text("en", "Sizes", "sizes", say("en")),
            ]),
        ))
        .await;
    c.give(Some(&id), &[]).await;
    for (locale, title, href, speaks) in [
        ("cs", "Velikosti", "/pages/velikosti", "cs"),
        ("en", "Sizes", "/en/pages/sizes", "en"),
        ("sk", "Velikosti", "/pages/velikosti", "cs"),
    ] {
        let shown = c.shown_in(c.shop.cz, locale).await;
        assert_eq!(
            (&shown["title"], &shown["href"], &shown["locale"]),
            (&json!(title), &json!(href), &json!(speaks)),
            "{locale}"
        );
    }
    assert_eq!(
        c.shown_in(c.shop.sk, "sk").await,
        Value::Null,
        "the Slovak market speaks neither Czech nor English"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_translation_with_only_a_title_does_not_hide_the_text(db: PgPool) {
    let c = setup(db).await;
    c.languages(c.shop.cz, &["cs", "sk"]).await;
    let grid =
        json!([{ "type": "product_grid", "title": "Tipy", "product_ids": [c.shop.product] }]);
    let readable = json!([table()]);
    let id = c
        .page(guide(
            "published",
            json!([
                text("cs", "Velikosti", "velikosti", readable),
                text("sk", "Veľkosti", "velkosti", grid),
            ]),
        ))
        .await;
    c.give(Some(&id), &[]).await;
    let shown = c.shown_in(c.shop.cz, "sk").await;
    assert_eq!(
        (&shown["title"], &shown["locale"]),
        (&json!("Velikosti"), &json!("cs"))
    );
    assert_eq!(c.shown_in(c.shop.sk, "sk").await, Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cached_product_page_ends_when_its_guide_is_published(db: PgPool) {
    let c = setup(db).await;
    let texts = json!([text("cs", "Velikosti", "velikosti", json!([table()]))]);
    let id = c.page(guide("draft", texts.clone())).await;
    c.give(Some(&id), &[]).await;
    let until = async || {
        let page = c.product_page(c.shop.cz, "cs").await;
        let until = page["cache"]["valid_until"].as_str()?.to_owned();
        Some(until.parse::<DateTime<Utc>>().unwrap())
    };
    let before = until().await;
    let soon = (Utc::now() + TimeDelta::seconds(5)).trunc_subsecs(0);
    let later: DateTime<Utc> = "2099-01-01T00:00:00Z".parse().unwrap();
    for (date, ends) in [
        (soon, soon),
        (later, before.map_or(later, |delivery| delivery.min(later))),
    ] {
        let mut scheduled = guide("published", texts.clone());
        scheduled["published_at"] = json!(date);
        c.ok(Call::put(&format!("/admin/v1/pages/{id}"), scheduled))
            .await;
        assert_eq!(until().await, Some(ends));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn of_two_equally_near_guides_the_higher_category_with_a_guide_wins(db: PgPool) {
    let c = setup(db).await;
    let (outer, inner) = (c.simple("vnejsi").await, c.simple("vnitrni").await);
    let root = c.category("obleceni", None, Some(&outer)).await;
    let nested = c.category("mikiny", Some(&root), Some(&inner)).await;
    let deep = c.category("s-kapuci", Some(&nested), None).await;
    let shallow = c.category("ponozky", Some(&root), None).await;
    c.give(None, &[&deep, &shallow]).await;
    assert_eq!(c.shown().await["title"], "vnejsi");
    assert_eq!(
        c.applies(&[&deep, &shallow]).await["category_id"],
        json!(root)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_products_own_guide_wins_then_the_nearest_category(db: PgPool) {
    let c = setup(db).await;
    let (own, clothes, shoes, sale) = (
        c.simple("vlastni").await,
        c.simple("obleceni").await,
        c.simple("boty").await,
        c.simple("vyprodej").await,
    );
    let root = c.category("obleceni", None, Some(&clothes)).await;
    let leaf = c.category("mikiny", Some(&root), None).await;
    let second = c.category("boty", None, Some(&shoes)).await;
    let third = c.category("vyprodej", None, Some(&sale)).await;
    let bare = c.category("ostatni", None, None).await;

    for (own_guide, categories, title, from) in [
        (
            Some(&own),
            vec![&leaf, &second],
            Some("vlastni"),
            Some(&second),
        ),
        (None, vec![&leaf], Some("obleceni"), Some(&root)),
        (None, vec![&leaf, &second], Some("boty"), Some(&second)),
        (None, vec![&third, &second], Some("boty"), Some(&second)),
        (None, vec![&bare], None, None),
        (None, vec![], None, None),
    ] {
        let categories: Vec<&str> = categories.into_iter().map(String::as_str).collect();
        c.give(own_guide.map(String::as_str), &categories).await;
        assert_eq!(c.shown().await["title"].as_str(), title, "{categories:?}");
        let applies = c.applies(&categories).await;
        assert_eq!(
            applies["category_id"].as_str(),
            from.map(String::as_str),
            "{categories:?}"
        );
    }

    let to_front = json!({ "parent_id": null, "position": 0 });
    c.ok(Call::post(
        &format!("/admin/v1/categories/{third}/move"),
        to_front,
    ))
    .await;
    c.give(None, &[&second, &third]).await;
    assert_eq!(
        c.shown().await["title"],
        "vyprodej",
        "of two alike, the one that stands higher in the list of categories"
    );
    assert_eq!(c.applies(&[&second, &third]).await["page_id"], json!(sale));

    let draft = guide(
        "draft",
        json!([text("cs", "vlastni", "vlastni", json!([]))]),
    );
    c.ok(Call::put(&format!("/admin/v1/pages/{own}"), draft))
        .await;
    c.give(Some(&own), &[&second]).await;
    assert_eq!(
        c.shown().await,
        Value::Null,
        "a hidden guide of its own is not replaced by another one"
    );

    let edited = json!({ "size_guide_id": null,
        "translations": [{ "locale": "cs", "name": "Boty", "slug": "boty" }] });
    let uri = format!("/admin/v1/categories/{second}");
    assert_eq!(c.ok(Call::get(&uri)).await["size_guide_id"], json!(shoes));
    let after = c.ok(Call::put(&uri, edited)).await;
    assert_eq!(after["size_guide_id"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn several_products_get_a_guide_at_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.simple("velikosti").await;
    let second = testkit::catalog::product(&c.runtime, c.shop.tenant, "SECOND", 1).await;
    let change = |ids: Vec<Uuid>, guide: Value| {
        Call::post(
            "/admin/v1/products/size-guide",
            json!({ "ids": ids, "size_guide_id": guide }),
        )
    };
    let result = c
        .ok(change(
            vec![c.shop.product, c.other.product, second.id],
            json!(id),
        ))
        .await;
    let codes: Vec<Option<&str>> = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["error"]["code"].as_str())
        .collect();
    assert_eq!(codes, [None, Some("not_found"), None]);
    assert_eq!(c.shown().await["title"], "velikosti");
    let after = c
        .ok(Call::get(&format!("/admin/v1/products/{}", second.id)))
        .await;
    assert_eq!(after["size_guide_id"], json!(id));
    assert_eq!(after["variants"], json!(second.variants), "nothing else");

    c.ok(change(vec![c.shop.product], Value::Null)).await;
    assert_eq!(c.shown().await, Value::Null);

    for ids in [vec![], vec![second.id, second.id]] {
        let (status, err) = c.staff("boss", &c.shop, change(ids, json!(id))).await;
        assert_eq!(
            (status, err["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_products"))
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_of_another_shop_is_never_a_guide(db: PgPool) {
    let c = setup(db).await;
    let blocks = json!([{ "type": "rich_text", "html": "<p>cizí</p>" }]);
    let foreign = guide("published", json!([text("cs", "Cizí", "cizi", blocks)]));
    let (status, page) = c
        .staff(
            "rival",
            &c.other,
            Call::post("/admin/v1/pages", foreign).key("f"),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{page}");
    let foreign = &page["id"];

    let refused = |(status, body): (StatusCode, Value)| {
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("unknown_reference"))
        );
    };
    let patch = json!({ "size_guide_id": foreign });
    refused(c.change_product(c.shop.product, patch).await);
    let names = json!([{ "locale": "cs", "name": "Boty", "slug": "boty" }]);
    let body = json!({ "size_guide_id": foreign, "translations": names });
    refused(
        c.staff(
            "boss",
            &c.shop,
            Call::post("/admin/v1/categories", body.clone()).key("c"),
        )
        .await,
    );
    let own = format!("/admin/v1/categories/{}", c.shop.category);
    refused(c.staff("boss", &c.shop, Call::put(&own, body)).await);
    let result = c
        .ok(Call::post(
            "/admin/v1/products/size-guide",
            json!({ "ids": [c.shop.product], "size_guide_id": foreign }),
        ))
        .await;
    assert_eq!(result["items"][0]["error"]["code"], "unknown_reference");
    assert_eq!(c.shown().await, Value::Null);
}
