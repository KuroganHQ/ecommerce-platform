use std::time::Duration;

use axum::http::StatusCode;
use commerce::home::Shown;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;
use crate::experiments::{publish_cookie_page, ready_with, start, start_with};
use crate::themes::default_theme;

pub const HOME: &str = "/admin/v1/home";
const PREVIEW: &str = "/admin/v1/home/preview";
pub const DRAFT: &str = "/admin/v1/home/draft";
pub const PUBLISH: &str = "/admin/v1/home/publish";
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
    pub async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.clerk)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    pub async fn home(&self, market: Uuid) -> Value {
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

    pub async fn save(&self, draft: &Value) -> Value {
        let (status, body) = self.admin(Call::put(DRAFT, draft.clone())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        json!({ "draft": body["id"] })
    }

    pub async fn publish(&self, draft: &Value) {
        let saved = self.save(draft).await;
        let (status, body) = self.admin(Call::post(PUBLISH, saved)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    pub async fn refused(&self, call: Call<'_>, why: &str) {
        let (status, body) = self.admin(call).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some(why))
        );
    }

    pub async fn versions(&self) -> Vec<Value> {
        let (status, body) = self.admin(Call::get(VERSIONS)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["items"].as_array().unwrap().clone()
    }

    pub async fn restore(&self, version: &Value) {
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
    c.post().await;
    let with_blog = c.home(c.shop.cz).await;
    let ids: Vec<_> = with_blog["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "hero",
            "categories",
            "by-category",
            "featured",
            "for-you",
            "spotlight",
            "home-blog"
        ],
        "the addresses that links to the page use"
    );

    c.publish(&title("Jaro")).await;
    let after = c.home(c.shop.cz).await;
    assert_eq!(
        outline(&after),
        outline(&with_blog),
        "a shop with only a hero"
    );
    assert_eq!(after["sections"][0]["title"], "Jaro");
}

impl Ctx {
    async fn insert(&self, sql: &'static str) -> Uuid {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let id = sqlx::query_scalar(sql)
            .bind(self.shop.tenant)
            .bind(self.shop.product)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn collection(&self) -> Uuid {
        self.insert(
            r#"INSERT INTO collections (tenant_id, name, title_i18n, kind, product_ids)
               VALUES ($1, 'x', '{"cs": "Na léto"}', 'manual', ARRAY[$2]) RETURNING id"#,
        )
        .await
    }

    async fn post(&self) -> Uuid {
        self.insert(
            "WITH p AS (INSERT INTO pages (tenant_id, kind, status, published_at)
                        VALUES ($1, 'blog_post', 'published', now() - interval '1 day')
                        RETURNING id)
             INSERT INTO page_translations (tenant_id, page_id, locale, title, slug)
             SELECT $1, id, 'cs', 'Jak vybrat mikinu', 'jak-vybrat-mikinu' FROM p
             WHERE $2 IS NOT NULL RETURNING page_id",
        )
        .await
    }

    async fn put_live(&self) {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        sqlx::query(
            "UPDATE home_versions
             SET number = (SELECT coalesce(max(number), 0) + 1 FROM home_versions)
             WHERE number IS NULL",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn refused_draft(&self, sections: Value, code: &str, why: &str) {
        let draft = json!({ "hero": {}, "sections": sections });
        let (status, body) = self.admin(Call::put(DRAFT, draft)).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code)),
            "{why}: {body}"
        );
    }
}

fn story(id: &str) -> Value {
    json!({
        "id": id,
        "type": "text_picture",
        "heading": {"cs": "Náš příběh", "sk": "Náš príbeh"},
        "text": {"cs": "Šijeme doma.\n\nOd roku 1990.", "sk": "Šijeme doma."},
    })
}

fn in_market(mut section: Value, market: Uuid) -> Value {
    section["markets"] = json!([market]);
    section
}

fn picked(products: &[Uuid]) -> Value {
    json!([{
        "id": "s-picked", "type": "products", "layout": "grid",
        "source": {"kind": "picked", "product_ids": products},
    }])
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_section_type_shows_what_the_shop_stored(db: PgPool) {
    let c = setup(&db, "home-sections").await;
    c.post().await;
    let collection = c.collection().await;
    let child = testkit::catalog::category(
        &c.runtime,
        c.shop.tenant,
        "s-potiskem",
        Some(c.shop.category),
    )
    .await;
    let mut story = story("s-story");
    story["image"] = json!({
        "asset_id": c.asset(c.shop.tenant, "ready").await,
        "alt": {"cs": "Dílna", "sk": "Dielňa"},
    });
    story["image_side"] = json!("left");
    story["button"] = json!({"label": {"cs": "O nás", "sk": "O nás"}, "href": "/pages/o-nas"});
    let mut czech_only = picked(&[c.shop.product])[0].clone();
    czech_only["markets"] = json!([c.shop.cz]);
    let mut hidden = czech_only.clone();
    hidden["id"] = json!("s-hidden");
    hidden["hidden"] = json!(true);
    c.save(&json!({ "hero": {"title": {"cs": "Léto"}}, "sections": [
        story,
        {"id": "s-small", "type": "categories", "layout": "small", "heading": {"cs": "Oddělení"},
         "category_ids": [child.id, c.shop.category]},
        {"id": "s-summer", "type": "products", "layout": "row",
         "source": {"kind": "collection", "id": collection}},
        hidden,
        {"id": "for-you", "type": "for_you"},
        czech_only,
        {"id": "s-news", "type": "blog", "heading": {"cs": "Čtení", "sk": "Čítanie"}},
    ]}))
    .await;
    c.put_live().await;

    let cz = c.home(c.shop.cz).await;
    let s = &cz["sections"];
    assert_eq!(
        outline(&cz),
        [
            ("hero", ""),
            ("text_picture", ""),
            ("categories", "small"),
            ("products", "row"),
            ("for_you", ""),
            ("products", "grid"),
            ("blog", ""),
        ]
    );
    assert_eq!(s[0]["title"], "Léto");
    assert_eq!(s[1]["title"], "Náš příběh");
    assert_eq!(s[1]["paragraphs"], json!(["Šijeme doma.", "Od roku 1990."]));
    assert_eq!(s[1]["image"]["alt"], "Dílna");
    assert_eq!(s[1]["image_side"], "left");
    assert_eq!(
        s[1]["button"],
        json!({"label": "O nás", "href": "/pages/o-nas"})
    );
    assert_eq!(s[2]["title"], "Oddělení");
    assert_eq!(s[2]["tiles"][0]["href"], "/c/s-potiskem");
    assert_eq!(s[2]["tiles"][1]["href"], "/c/trika");
    assert_eq!(s[3]["title"], "Na léto");
    assert_eq!(s[3]["products"][0]["id"], c.shop.product.to_string());
    assert_eq!(s[6]["title"], "Čtení");
    assert_eq!(s[6]["posts"][0]["title"], "Jak vybrat mikinu");
    assert_eq!(
        cz["categories"].as_array().unwrap().len(),
        1,
        "an older theme still gets the main categories only"
    );
    let tags = cz["cache"]["tags"].as_array().unwrap();
    assert!(tags.contains(&json!("home")) && tags.contains(&json!("blog")));

    let sk = c.home(c.shop.sk).await;
    assert_eq!(sk["sections"][1]["title"], "Náš príbeh");
    assert_eq!(sk["sections"][1]["paragraphs"], json!(["Šijeme doma."]));
    assert_eq!(sk["sections"][2]["title"], "Oddělení", "no Slovak text");
    assert!(!outline(&sk).contains(&("products", "grid")), "Czech only");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_section_over_a_limit_is_refused(db: PgPool) {
    let c = setup(&db, "home-section-limits").await;
    let many = |n: usize, one: &dyn Fn(usize) -> Value| Value::from_iter((0..n).map(one));
    let ids = |n: usize| (0..n).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    let with = |field: &str, value: Value| {
        let mut section = story("s-story");
        section[field] = value;
        json!([section])
    };
    let categories = |layout: &str, n: usize| json!([{"id": "s-c", "type": "categories", "layout": layout, "category_ids": ids(n)}]);
    let standard =
        |i: usize| json!({"id": format!("s-c{i}"), "type": "categories", "layout": "small"});
    let row = |i: usize| json!({"id": format!("s-p{i}"), "type": "products", "layout": "row", "source": {"kind": "automatic"}});
    let blog = |i: usize| json!({"id": format!("s-b{i}"), "type": "blog"});
    let label = |n: usize| json!({"cs": "x".repeat(n), "sk": "x"});

    c.save(&json!({"hero": {}, "sections": with("heading", label(60))}))
        .await;
    let picks_in_czechia = json!([
        in_market(row(0), c.shop.cz),
        row(1),
        {"id": "s-f", "type": "for_you", "markets": [c.shop.cz]},
    ]);
    c.save(&json!({"hero": {}, "sections": picks_in_czechia}))
        .await;
    c.save(&json!({"hero": {}, "sections": with("text", label(600))}))
        .await;
    for (sections, why) in [
        (many(4, &row), "4 product sections"),
        (many(3, &standard), "3 category sections"),
        (many(2, &blog), "2 blogs"),
        (
            many(5, &|i| story(&format!("s-s{i}"))),
            "5 texts with a picture",
        ),
        (json!([row(0), row(0)]), "the same id twice"),
        (json!([{"id": "s-h", "type": "hero"}]), "a second hero"),
        (
            json!([row(0), {"id": "s-f", "type": "for_you"}]),
            "personal picks right under the hero",
        ),
        (
            json!([in_market(row(0), c.shop.cz), row(1), {"id": "s-f", "type": "for_you"}]),
            "personal picks after one section in Slovakia",
        ),
        (with("heading", label(61)), "a long heading"),
        (with("text", label(601)), "a long text"),
        (
            with("text", json!({"cs": "a\nb\nc\nd\ne", "sk": "a"})),
            "5 paragraphs",
        ),
        (
            with("text", json!({"cs": "a"})),
            "a language with half its texts",
        ),
        (
            with("button", json!({"label": label(31), "href": "/"})),
            "a long button",
        ),
        (
            with(
                "button",
                json!({"label": label(1), "href": "javascript:alert(1)"}),
            ),
            "a script as a link",
        ),
        (categories("large", 4), "4 large categories"),
        (categories("small", 13), "13 small categories"),
        (picked(&ids(9)), "9 picked products"),
        (picked(&[]), "no picked product"),
    ] {
        c.refused_draft(sections, "invalid_home", why).await;
    }
    c.refused_draft(
        with("html", json!("<b>")),
        "invalid_body",
        "an unknown field",
    )
    .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_section_id_cannot_meet_an_id_of_the_page(db: PgPool) {
    let c = setup(&db, "home-section-ids").await;
    let longest = format!("s-{}", "a1".repeat(31));
    let mut featured = picked(&[c.shop.product])[0].clone();
    featured["id"] = json!("featured");
    c.save(&json!({"hero": {}, "sections": [featured, story("s-9f"), story(&longest)]}))
        .await;
    for (id, why) in [
        ("nl-email", "the newsletter field"),
        ("main", "the target of the skip link"),
        ("s-9f-title", "the heading of another section"),
        ("featured", "a standard id of another type"),
        ("s-", "nothing after the prefix"),
        ("s-A", "a capital letter"),
        (&format!("{longest}a"), "65 characters"),
    ] {
        c.refused_draft(json!([story(id)]), "invalid_home", why)
            .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_section_names_only_what_the_shop_has(db: PgPool) {
    let c = setup(&db, "home-refs").await;
    let rival = testkit::storefront::shop(&c.runtime, "home-refs-rival").await;
    let products = |source: Value| json!([{"id": "s-p", "type": "products", "layout": "row", "source": source}]);
    let mut foreign_market = story("s-story");
    foreign_market["markets"] = json!([rival.cz]);
    for (sections, why) in [
        (picked(&[rival.product]), "a product"),
        (
            products(json!({"kind": "category", "id": rival.category})),
            "a category",
        ),
        (
            products(json!({"kind": "collection", "id": Uuid::now_v7()})),
            "a collection",
        ),
        (json!([foreign_market]), "a market"),
    ] {
        c.refused_draft(sections, "unknown_reference", why).await;
    }
    let mut picture = story("s-story");
    picture["image"] = json!({ "asset_id": c.asset(rival.tenant, "ready").await });
    c.refused_draft(json!([picture]), "invalid_home_image", "a picture")
        .await;
}

impl Ctx {
    pub async fn editor(&self) -> Value {
        let (status, body) = self.admin(Call::get(HOME)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn sql(&self, sql: &'static str, id: Uuid) {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn market_added_later(&self) -> Uuid {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let market = commerce::markets::NewMarket {
            code: "pl".into(),
            name: "Polska".into(),
            country_codes: vec!["PL".into()],
            currency: "EUR".into(),
            default_locale: "pl".into(),
            locales: vec!["pl".into()],
            tax_mode: commerce::markets::TaxMode::Gross,
            is_default: false,
        };
        let id = commerce::markets::create(&mut tx, "clerk", &market)
            .await
            .unwrap()
            .id;
        for sql in [
            "INSERT INTO platform.hostname_claims (hostname, tenant_id, platform_issued)
             VALUES ('later.localhost', $1, true)",
            "INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at)
             VALUES ('later.localhost', $1, $2, true, now())",
        ] {
            let query = sqlx::query(sql).bind(self.shop.tenant);
            let query = if sql.contains("$2") {
                query.bind(id)
            } else {
                query
            };
            query.execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        id
    }
}

fn every_type(c: &Ctx, picture: Uuid) -> Value {
    let mut story = story("s-story");
    story["image"] = json!({"asset_id": picture, "alt": {"cs": "Dílna", "sk": "Dielňa"}});
    json!([
        story,
        {"id": "s-small", "type": "categories", "layout": "small"},
        picked(&[c.shop.product])[0],
        {"id": "for-you", "type": "for_you"},
        {"id": "home-blog", "type": "blog"},
    ])
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_publish_and_put_back_a_page_with_any_sections(db: PgPool) {
    let c = setup(&db, "home-any").await;
    c.post().await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let before = c.home(c.shop.cz).await;
    let shown = [
        ("hero", ""),
        ("text_picture", ""),
        ("categories", "small"),
        ("products", "grid"),
        ("for_you", ""),
        ("blog", ""),
    ];

    c.publish(&json!({ "hero": {}, "sections": every_type(&c, picture) }))
        .await;
    assert_eq!(outline(&c.home(c.shop.cz).await), shown);

    c.publish(&title("Jaro")).await;
    let hero_only = c.home(c.shop.cz).await;
    assert_eq!(hero_only["hero"]["title"], "Jaro");
    assert_eq!(
        outline(&hero_only),
        shown,
        "a new hero keeps the sections under it"
    );

    c.publish(&json!({ "hero": {}, "sections": [] })).await;
    assert_eq!(
        outline(&c.home(c.shop.cz).await),
        [("hero", "")],
        "a shop may want only its hero"
    );

    let versions = c.versions().await;
    c.restore(&versions[2]).await;
    assert_eq!(outline(&c.home(c.shop.cz).await), shown);
    c.restore(&versions[3]).await;
    assert_eq!(c.home(c.shop.cz).await["sections"], before["sections"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_discarded_draft_is_gone_and_the_live_page_stays(db: PgPool) {
    let c = setup(&db, "home-discard").await;
    c.publish(&title("Jaro")).await;
    let saved = c.save(&title("Léto")).await;
    for _ in 0..2 {
        let (status, body) = c.admin(Call::delete(DRAFT)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    assert_eq!(c.editor().await["draft"], Value::Null);
    c.refused(Call::post(PUBLISH, saved), "home_draft_changed")
        .await;
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");
}

fn based_on(read: &Value, text: &str) -> Call<'static> {
    let mut draft = title(text);
    draft["revision"] = read.clone();
    Call::put(DRAFT, draft)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_somebody_else_changed_is_not_saved_over(db: PgPool) {
    let c = setup(&db, "home-two-people").await;
    let untouched = c.editor().await["revision"].clone();
    assert_eq!(untouched, json!({ "live": null, "draft": null }));

    let (status, theirs) = c.admin(based_on(&untouched, "Jejich")).await;
    assert_eq!(status, StatusCode::OK, "{theirs}");
    c.refused(based_on(&untouched, "Moje"), "home_draft_changed")
        .await;
    let read = c.editor().await;
    assert_eq!(read["draft"]["hero"]["title"]["cs"], "Jejich");
    assert_eq!(
        read["revision"],
        json!({ "live": null, "draft": theirs["id"] })
    );

    let (status, mine) = c.admin(based_on(&read["revision"], "Moje")).await;
    assert_eq!(status, StatusCode::OK, "{mine}");
    c.refused(
        based_on(&read["revision"], "Jejich 2"),
        "home_draft_changed",
    )
    .await;
    let publish = Call::post(PUBLISH, json!({ "draft": mine["id"] }));
    assert_eq!(c.admin(publish).await.0, StatusCode::NO_CONTENT);
    let live = json!({ "live": mine["id"], "draft": null });
    assert_eq!(c.editor().await["revision"], live);

    let (_, next) = c.admin(based_on(&live, "Moje 2")).await;
    let before_restore = json!({ "live": mine["id"], "draft": next["id"] });
    c.restore(&c.versions().await[1]).await;
    let (status, body) = c.admin(based_on(&before_restore, "Moje 3")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.editor().await["draft"]["live_changed"], true);

    let before_discard = c.editor().await["revision"].clone();
    c.admin(Call::delete(DRAFT)).await;
    c.refused(based_on(&before_discard, "Moje 4"), "home_draft_changed")
        .await;
    let began = json!({ "live": mine["id"], "draft": null });
    let (status, body) = c.admin(based_on(&began, "Moje 5")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.editor().await["draft"]["live_changed"], true);
    c.save(&title("without a revision nothing is checked"))
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_editor_tells_that_the_live_page_is_newer_than_the_draft(db: PgPool) {
    let c = setup(&db, "home-old-draft").await;
    testkit::staff(&c.runtime, c.shop.tenant, "jana", "staff").await;
    assert_eq!(c.editor().await["changed_by"], Value::Null);
    c.publish(&title("Jaro")).await;
    c.save(&title("Léto")).await;
    let read = c.editor().await;
    assert_eq!(read["draft"]["live_changed"], false);
    assert_eq!(read["changed_by"], "clerk@example.test");

    let first = c.versions().await[1]["id"].as_str().unwrap().to_owned();
    let (status, body, _) = Call::post(&format!("{VERSIONS}/{first}/restore"), json!({}))
        .token(&sign(&claims("jana")))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let read = c.editor().await;
    assert_eq!(read["draft"]["hero"]["title"]["cs"], "Léto");
    assert_eq!(read["draft"]["live_changed"], true);
    assert_eq!(read["changed_by"], "jana@example.test", "the last change");

    testkit::staff(&c.runtime, c.shop.tenant, "boss", "owner").await;
    let id = start_with(&c.runtime, c.shop.tenant, hero_arms()).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::promote(&mut tx, "boss", id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let after = c.editor().await;
    assert_eq!(after["draft"]["live_changed"], true, "still the old page");
    assert_eq!(after["changed_by"], "boss@example.test");

    let mut draft = title("Léto 2");
    draft["revision"] = after["revision"].clone();
    draft["winner_since"] = after["winner_since"].clone();
    let (status, body) = c.admin(Call::put(DRAFT, draft.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = c.editor().await;
    assert_eq!(saved["draft"]["live_changed"], true, "nobody was asked yet");
    draft["revision"] = saved["current"].clone();
    let (status, body) = c.admin(Call::put(DRAFT, draft)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.editor().await["draft"]["live_changed"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_names_the_section_and_its_field(db: PgPool) {
    let c = setup(&db, "home-fields").await;
    let with = |field: &str, value: Value| {
        let mut section = story("s-story");
        section[field] = value;
        section
    };
    let products =
        |source: Value| json!({"id": "s-p", "type": "products", "layout": "row", "source": source});
    let gone = Uuid::now_v7();
    let both = |text: &str| json!({"cs": text, "sk": text});
    let button = |label: Value, href: &str| with("button", json!({"label": label, "href": href}));
    for (section, field) in [
        (with("heading", json!({})), "s-story.heading"),
        (with("text", json!({})), "s-story.text"),
        (with("text", both("a\nb\nc\nd\ne")), "s-story.text.cs"),
        (with("text", json!({"cs": "a"})), "s-story.text.sk"),
        (with("heading", json!({"cs": "a"})), "s-story.heading.sk"),
        (button(both(" "), "/"), "s-story.label.cs"),
        (button(json!({"sk": "a"}), "/"), "s-story.label.cs"),
        (button(both("a"), ""), "s-story.href"),
        (
            with("image", json!({"asset_id": gone, "alt": {"cs": "a"}})),
            "s-story.alt.sk",
        ),
        (with("image", json!({"asset_id": gone})), "s-story.image"),
        (with("markets", json!([gone])), "s-story.markets"),
        (
            products(json!({"kind": "picked", "product_ids": []})),
            "s-p.product_ids",
        ),
        (
            products(json!({"kind": "picked", "product_ids": [gone]})),
            "s-p.product_ids",
        ),
        (
            products(json!({"kind": "category", "id": gone})),
            "s-p.source",
        ),
        (
            json!({"id": "s-c", "type": "categories", "layout": "large", "category_ids": [gone]}),
            "s-c.category_ids",
        ),
        (json!({"id": "s-f", "type": "for_you"}), "s-f"),
    ] {
        let draft = json!({ "hero": {}, "sections": [section] });
        let (status, body) = c.admin(Call::put(DRAFT, draft)).await;
        assert_eq!(
            (status, body["field"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(field)),
            "{body}"
        );
    }
    let blog = |id: &str| json!({"id": id, "type": "blog"});
    let two = json!({ "hero": {}, "sections": [blog("s-one"), blog("s-two")] });
    let (_, body) = c.admin(Call::put(DRAFT, two)).await;
    assert_eq!(body["field"], "s-two", "one blog too many: {body}");
    let long = json!({ "hero": { "title": { "cs": "x".repeat(81) } } });
    let (_, body) = c.admin(Call::put(DRAFT, long)).await;
    assert_eq!(body["field"], "hero.title.cs", "{body}");

    let picture = c.asset(c.shop.tenant, "ready").await;
    let undescribed = with("image", json!({"asset_id": picture}));
    let saved = c
        .save(&json!({ "hero": {}, "sections": [undescribed] }))
        .await;
    let (_, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(body["field"], "s-story.alt", "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_goes_live_with_a_description_or_as_decoration(db: PgPool) {
    let c = setup(&db, "home-alt").await;
    let asset = c.asset(c.shop.tenant, "ready").await;
    let page = |image: Value, hidden: bool| {
        let mut story = story("s-story");
        story["image"] = image;
        story["hidden"] = json!(hidden);
        json!({ "hero": {"image": {"asset_id": asset}}, "sections": [story] })
    };
    let bare = json!({ "asset_id": asset });
    let saved = c.save(&page(bare.clone(), false)).await;
    let (status, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("home_picture_undescribed")
        ),
        "{body}"
    );
    assert_eq!(c.versions().await.len(), 0);

    c.publish(&page(bare, true)).await;
    let described = json!({"asset_id": asset, "alt": {"cs": "Dílna", "sk": "Dielňa"}});
    c.publish(&page(described, false)).await;
    let decoration = json!({"asset_id": asset, "decorative": true});
    c.publish(&page(decoration, false)).await;
    assert_eq!(c.home(c.shop.cz).await["sections"][1]["image"]["alt"], "");

    let mut both = story("s-story");
    both["image"] = json!({
        "asset_id": asset, "decorative": true, "alt": {"cs": "Dílna", "sk": "Dielňa"},
    });
    c.refused_draft(json!([both]), "invalid_home", "described decoration")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn personal_picks_keep_their_place_in_a_market_added_later(db: PgPool) {
    let c = setup(&db, "home-later").await;
    let sections = json!([
        in_market(story("s-cz"), c.shop.cz),
        in_market(story("s-sk"), c.shop.sk),
        story("s-all"),
        {"id": "for-you", "type": "for_you"},
    ]);
    let draft = json!({ "hero": {}, "sections": sections });
    c.publish(&draft).await;
    let saved = c.save(&draft).await;
    let later = c.market_added_later().await;

    let picks = ("for_you", "");
    assert!(outline(&c.home(c.shop.cz).await).contains(&picks));
    assert_eq!(
        outline(&c.home(later).await),
        [("hero", ""), ("text_picture", "")]
    );
    let left_out = json!({"section": "for-you", "market": later, "reason": "picks_too_high"});
    assert_eq!(c.editor().await["empty_sections"], json!([left_out]));
    let (status, body) = c.admin(Call::post(PUBLISH, saved)).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_home")),
        "{body}"
    );
    let live = c.versions().await;
    c.restore(&live[0]).await;
    assert_eq!(outline(&c.home(later).await).len(), 2, "undo still works");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picked_product_in_stock_again_reaches_the_cached_page(db: PgPool) {
    let c = setup(&db, "home-restock").await;
    c.publish(&json!({ "hero": {}, "sections": picked(&[c.shop.product]) }))
        .await;
    c.sql(
        "UPDATE inventory_levels SET on_hand = 0 WHERE variant_id IN
         (SELECT id FROM variants WHERE product_id = $1)",
        c.shop.product,
    )
    .await;
    let mut other = testkit::catalog::product_input("OTHER", 1);
    other.category_ids = vec![c.shop.category];
    testkit::catalog::create(&c.runtime, c.shop.tenant, &other).await;
    c.sql(
        "UPDATE products SET created_at = now() - interval '1 year' WHERE id = $1",
        c.shop.product,
    )
    .await;

    let sold_out = c.home(c.shop.cz).await;
    assert_eq!(outline(&sold_out), [("hero", "")]);
    let tag = json!(format!("product:{}", c.shop.product));
    assert!(
        sold_out["cache"]["tags"].as_array().unwrap().contains(&tag),
        "{}",
        sold_out["cache"]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_editor_says_what_a_draft_lacks(db: PgPool) {
    let c = setup(&db, "home-lacks").await;
    let fresh = c.editor().await;
    let ids = |sections: &Value| -> Vec<String> {
        let sections = sections.as_array().unwrap().iter();
        sections
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids(&fresh["sections"]),
        [
            "categories",
            "by-category",
            "featured",
            "for-you",
            "spotlight",
            "home-blog"
        ]
    );
    assert_eq!(fresh["draft"], Value::Null);
    assert_eq!(fresh["supported_sections"], json!(["hero"]), "no theme yet");
    assert_eq!(fresh["missing_translations"], json!([]));
    let no_posts =
        |market: Uuid| json!({"section": "home-blog", "market": market, "reason": "no_posts"});
    let empty =
        |home: &Value, why: &Value| home["empty_sections"].as_array().unwrap().contains(why);
    assert!(empty(&fresh, &no_posts(c.shop.cz)) && empty(&fresh, &no_posts(c.shop.sk)));

    c.sql(
        "UPDATE inventory_levels SET on_hand = 0 WHERE variant_id IN
         (SELECT id FROM variants WHERE product_id = $1)",
        c.shop.product,
    )
    .await;
    let closed = c.collection().await;
    c.sql(
        "UPDATE collections SET ends_at = now() - interval '1 day' WHERE id = $1",
        closed,
    )
    .await;
    let mut czech = story("s-cs");
    czech["heading"] = json!({"cs": "Náš příběh"});
    czech["text"] = json!({"cs": "Šijeme doma."});
    czech["image_side"] = json!("left");
    let mut hidden = czech.clone();
    hidden["id"] = json!("s-hidden");
    hidden["hidden"] = json!(true);
    let mut only_cz = czech.clone();
    only_cz["id"] = json!("s-only");
    let sections = json!([
        czech,
        hidden,
        in_market(only_cz, c.shop.cz),
        picked(&[c.shop.product])[0],
        {"id": "s-old", "type": "products", "layout": "row",
         "source": {"kind": "collection", "id": closed}},
    ]);
    let hero = json!({"title": {"sk": "Leto"}});
    let saved = c.save(&json!({ "hero": hero, "sections": sections })).await;

    let home = c.editor().await;
    assert_eq!(home["draft"]["id"], saved["draft"]);
    assert_eq!(home["draft"]["hero"], hero);
    assert_eq!(home["draft"]["sections"], sections);
    assert_eq!(
        ids(&home["sections"]),
        ids(&fresh["sections"]),
        "the live ones"
    );
    assert_eq!(
        home["missing_translations"],
        json!([
            {"section": "hero", "locale": "cs"},
            {"section": "s-cs", "locale": "sk"},
        ])
    );
    let market = c.shop.cz;
    let in_cz: Vec<&Value> = home["empty_sections"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["market"] == market.to_string())
        .collect();
    assert_eq!(
        json!(in_cz),
        json!([
            {"section": "s-picked", "market": market, "reason": "sold_out"},
            {"section": "s-old", "market": market, "reason": "collection_closed"},
        ])
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_of_any_counted_product_reaches_the_cached_page(db: PgPool) {
    let c = setup(&db, "home-tags").await;
    let mut listed = vec![c.shop.product];
    for i in 0..10 {
        let mut input = testkit::catalog::product_input(&format!("TAG{i}"), 1);
        input.category_ids = vec![c.shop.category];
        let product = testkit::catalog::create(&c.runtime, c.shop.tenant, &input).await;
        let prices = [(product.variants[0].id, 9_900)];
        testkit::pricing::set_prices(&c.runtime, c.shop.tenant, c.shop.czk, &prices).await;
        listed.push(product.id);
    }
    let home = c.home(c.shop.cz).await;
    assert_eq!(home["sections"][1]["product_count"], 11);
    let tags = home["cache"]["tags"].as_array().unwrap();
    for id in listed {
        assert!(tags.contains(&json!(format!("product:{id}"))), "{id}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn small_tiles_stop_at_twelve_categories(db: PgPool) {
    let c = setup(&db, "home-many").await;
    for i in 0..13 {
        testkit::catalog::category(&c.runtime, c.shop.tenant, &format!("k{i}"), None).await;
    }
    let home = c.home(c.shop.cz).await;
    let tiles = |i: usize| home["sections"][i]["tiles"].as_array().unwrap().len();
    assert_eq!((tiles(1), tiles(2)), (3, 12));
    assert_eq!(home["categories"].as_array().unwrap().len(), 14);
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
async fn every_version_says_which_sections_it_had(db: PgPool) {
    let c = setup(&db, "home-had").await;
    let mut hidden = story("s-story");
    hidden["hidden"] = json!(true);
    hidden["image_side"] = json!("right");
    let own = json!([hidden, {"id": "home-blog", "type": "blog", "heading": {"cs": "Čtení"}}]);
    c.publish(&json!({ "hero": {}, "sections": own })).await;
    c.publish(&json!({ "hero": {}, "sections": [] })).await;

    let list = c.versions().await;
    assert_eq!(list[0]["sections"], json!([]));
    assert_eq!(list[1]["sections"], own);
    let first: Vec<_> = list[2]["sections"].as_array().unwrap().iter().collect();
    assert_eq!(first.len(), 6, "the page before its first change");
    assert_eq!(first[0]["type"], "categories");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_version_names_the_sections_shoppers_would_lose(db: PgPool) {
    let c = setup(&db, "home-lost").await;
    default_theme(&c.s, &c.runtime).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        "UPDATE platform.theme_artifacts
         SET sections = '{hero,categories,products,for_you,blog,text_picture}'",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let live: Uuid = sqlx::query_scalar("SELECT revision_id FROM theme_active")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let mut versions = Vec::new();
    for (number, sections) in [(2, None), (3, Some(vec!["hero", "categories"]))] {
        let artifact = format!("{number:032}");
        sqlx::query(
            "INSERT INTO platform.theme_artifacts (id, kind, sections) VALUES ($1, 'theme', $2)",
        )
        .bind(&artifact)
        .bind(sections)
        .execute(&mut *tx)
        .await
        .unwrap();
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO theme_revisions (tenant_id, number, artifact_id, status, created_by)
             VALUES ($1, $2, $3, 'ready', 'o') RETURNING id",
        )
        .bind(c.shop.tenant)
        .bind(number)
        .bind(&artifact)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        versions.push(id);
    }
    tx.commit().await.unwrap();
    let lost = async |version: Uuid| -> Value {
        let uri = format!("/admin/v1/themes/revisions/{version}");
        let (status, body) = c.admin(Call::get(&uri)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["lost_sections"].clone()
    };

    let tiles = json!({"id": "categories", "type": "categories", "layout": "large"});
    let blog = json!({"id": "home-blog", "type": "blog"});
    let mut only_cz = in_market(story("s-cz"), c.shop.cz);
    only_cz["image_side"] = json!("right");
    let mut hidden = story("s-hidden");
    hidden["hidden"] = json!(true);
    let sections = json!([tiles, only_cz, hidden, blog]);
    c.publish(&json!({ "hero": {}, "sections": sections }))
        .await;
    c.save(&json!({ "hero": {}, "sections": [] })).await;
    assert_eq!(
        lost(versions[0]).await,
        json!([tiles, only_cz]),
        "of the live page, without the hidden one and the blog without posts"
    );
    c.post().await;
    assert_eq!(lost(versions[1]).await, json!([only_cz, blog]));
    assert_eq!(lost(live).await, json!([]));

    c.sql("UPDATE theme_active SET revision_id = $1", versions[1])
        .await;
    assert_eq!(
        lost(versions[0]).await,
        json!([tiles]),
        "shoppers do not see the others today"
    );
    assert_eq!(lost(live).await, json!([]));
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
async fn a_heavy_picture_is_served_in_its_next_smaller_size(db: PgPool) {
    let c = setup(&db, "home-heavy").await;
    let file = |width: u32, format: &str, bytes: u64| {
        let key = format!("media/x/{width}.{format}");
        json!({"key": key, "width": width, "height": width / 4 * 3, "format": format, "bytes": bytes})
    };
    let heavy = json!([
        file(320, "avif", 40_000),
        file(640, "avif", 60_000),
        file(960, "avif", 60_001),
        file(1280, "avif", 300_000),
        file(320, "jpeg", 45_000),
        file(640, "jpeg", 180_000),
    ]);
    let light = "/media/x/320.avif 320w, /media/x/640.avif 640w";
    let whole = "/media/x/320.avif 320w, /media/x/640.avif 640w, /media/x/960.avif 960w, \
                 /media/x/1280.avif 1280w";
    let asset = c.asset(c.shop.tenant, "ready").await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE assets SET variants = $1")
        .bind(heavy)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO product_media (tenant_id, product_id, asset_id, position)
         VALUES ($1, $2, $3, 0)",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.product)
    .bind(asset)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let standard = c.home(c.shop.cz).await;
    let s = &standard["sections"];
    assert_eq!(s[0]["image"]["srcset"], light, "the product in the hero");
    assert_eq!(s[1]["tiles"][0]["image"]["srcset"], light, "a category");
    assert_eq!(s[3]["products"][0]["images"][0]["srcset"], whole, "a card");

    let mut story = story("s-story");
    story["image"] = json!({ "asset_id": asset });
    let image = json!({ "asset_id": asset });
    c.save(&json!({ "hero": {"image": image}, "sections": [story] }))
        .await;
    c.put_live().await;
    let own = c.home(c.shop.cz).await;
    for section in [0, 1] {
        let image = &own["sections"][section]["image"];
        assert_eq!(image["srcset"], light);
        assert_eq!(image["src"], "/media/x/320.jpeg");
    }

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE assets SET variants = $1")
        .bind(json!([
            file(320, "avif", 200_000),
            file(640, "avif", 400_000)
        ]))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        c.home(c.shop.cz).await["hero"]["image"]["srcset"],
        "/media/x/320.avif 320w",
        "a picture with only heavy files still shows"
    );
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

    let mut same_hero = title("Jaro");
    same_hero["sections"] = json!([story("s-during")]);
    c.publish(&same_hero).await;
    assert_eq!(
        c.home(c.shop.cz).await["sections"][1]["id"],
        "s-during",
        "the other sections stay open"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn sections_change_while_the_hero_is_tested(db: PgPool) {
    let c = setup(&db, "home-tested").await;
    let page = |hero: &str, section: &str| {
        let mut page = title(hero);
        page["sections"] = json!([story(section)]);
        page
    };
    c.publish(&page("Zima", "s-old")).await;
    c.publish(&page("Jaro", "s-one")).await;
    c.publish(&page("Jaro", "s-two")).await;
    let shown = async || c.home(c.shop.cz).await["sections"][1]["id"].clone();
    let waiting = c.save(&page("Léto", "s-later")).await;
    let test = start_with(&c.runtime, c.shop.tenant, hero_arms()).await;

    c.refused(Call::post(PUBLISH, waiting.clone()), "hero_test_running")
        .await;
    c.refused(
        Call::put(DRAFT, page("Léto", "s-three")),
        "hero_test_running",
    )
    .await;
    assert_eq!(
        c.editor().await["draft"]["id"],
        waiting["draft"],
        "a draft with another hero waits for the end of the test"
    );

    let versions = c.versions().await;
    c.restore(&versions[1]).await;
    assert_eq!(shown().await, "s-one", "a version with the same hero");
    let other = format!("{VERSIONS}/{}/restore", versions[2]["id"].as_str().unwrap());
    c.refused(Call::post(&other, json!({})), "hero_test_running")
        .await;

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::stop(&mut tx, "boss", test)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, body) = c.admin(Call::post(PUBLISH, waiting)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(shown().await, "s-later");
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
        assert_eq!(
            page,
            format!("http://preview-1-home--{host}.localhost:8080/")
        );
        let resolve = format!(
            "/internal/v1/previews/resolve?host=preview-1-home--{host}.localhost&token={token}"
        );
        let (status, site, _) = Call::get(&resolve).token(SERVICE_TOKEN).send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{site}");
        tokens.push(token.to_owned());
    }

    let live = json!({ "locale": "sk", "live": true });
    let (status, link) = c.admin(Call::post(PREVIEW, live)).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let (page, live) = link["url"]
        .as_str()
        .unwrap()
        .split_once("?preview_token=")
        .unwrap();
    assert_eq!(page, "http://preview-1--home-preview-sk.localhost:8080/");

    let in_market = |market: Uuid| Call::post(PREVIEW, json!({ "locale": "cs", "market": market }));
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE markets SET locales = '{sk,cs}' WHERE id = $1")
        .bind(c.shop.sk)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, link) = c.admin(in_market(c.shop.sk)).await;
    assert_eq!(status, StatusCode::OK, "{link}");
    assert!(
        link["url"]
            .as_str()
            .unwrap()
            .starts_with("http://preview-1-home--home-preview-sk.localhost:8080/cs?preview_token="),
        "{link}"
    );
    let (_, of_rival) = testkit::tenant(&c.runtime, "home-other-shop").await;
    c.refused(in_market(of_rival), "no_domain").await;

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
            .home_token(rival, Uuid::now_v7(), hour, Shown::DraftOrLive);
    for (token, seen) in [
        (tokens[0].as_str(), "Léto"),
        (live, "Jaro"),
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

fn length(text: &Value) -> usize {
    text.as_str().unwrap().chars().count()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_preview_stays_on_the_platforms_address_beside_an_own_domain(db: PgPool) {
    let c = setup(&db, "home-own-domain").await;
    default_theme(&c.s, &c.runtime).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE platform.domains SET is_primary = false WHERE tenant_id = $1")
        .bind(c.shop.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at,
                                       certificate_at)
         VALUES ('www.own.example', $1, $2, true, now(), now())",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (status, link) = c
        .admin(Call::post(PREVIEW, json!({ "locale": "cs" })))
        .await;
    assert_eq!(status, StatusCode::OK, "{link}");
    let url = link["url"].as_str().unwrap();
    assert!(
        url.starts_with("http://preview-1-home--home-own-domain.localhost:8080/?"),
        "{url}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_is_checked_with_every_section_at_its_limits(db: PgPool) {
    let c = setup(&db, "home-fullest").await;
    let own = c.home(c.shop.cz).await;
    let expires = chrono::Utc::now().timestamp() + 3000;
    let token = c.s.themes.as_ref().unwrap().home_token(
        c.shop.tenant,
        Uuid::now_v7(),
        expires,
        Shown::Limits,
    );
    let with = async |token: &str| {
        let (status, body, _) = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", c.shop.token.clone())
            .header("x-market", c.shop.cz.to_string())
            .header("x-preview-token", token.to_owned())
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let page = with(&token).await;
    assert_eq!(page["cache"]["public"], false);
    let sections = page["sections"].as_array().unwrap();
    let of =
        |kind: &str| -> Vec<&Value> { sections.iter().filter(|s| s["type"] == kind).collect() };
    let counts = [
        "hero",
        "categories",
        "products",
        "for_you",
        "blog",
        "text_picture",
    ]
    .map(|kind| of(kind).len());
    assert_eq!((counts, sections.len()), ([1, 2, 3, 1, 1, 4], 12));

    assert!(
        sections[1..5].iter().all(|s| s["type"] == "text_picture"),
        "pictures right under the hero compete with it for the network"
    );

    let hero = &sections[0];
    assert_eq!(*hero, {
        let mut old = page["hero"].clone();
        old["id"] = json!("hero");
        old["type"] = json!("hero");
        old
    });
    assert_eq!(
        (
            length(&hero["title"]),
            length(&hero["subtitle"]),
            length(&hero["cta"]["label"])
        ),
        (80, 200, 30)
    );
    for section in of("categories")
        .into_iter()
        .chain(of("products"))
        .chain(of("blog"))
    {
        assert_eq!(length(&section["title"]), 60, "{section}");
    }
    let tiles: Vec<usize> = of("categories")
        .iter()
        .map(|s| s["tiles"].as_array().unwrap().len())
        .collect();
    assert_eq!(tiles, [3, 12]);
    for section in of("products") {
        assert_eq!(section["products"].as_array().unwrap().len(), 8);
        assert_eq!(section["products"][7]["id"], c.shop.product.to_string());
    }
    assert_eq!(of("blog")[0]["posts"].as_array().unwrap().len(), 6);
    for section in of("text_picture") {
        let paragraphs = section["paragraphs"].as_array().unwrap();
        assert_eq!(paragraphs.len(), 4);
        assert_eq!(paragraphs.iter().map(length).sum::<usize>() + 3, 600);
        assert_eq!(
            (
                length(&section["title"]),
                length(&section["button"]["label"])
            ),
            (60, 30)
        );
        assert!(
            section["image"]["src"]
                .as_str()
                .unwrap()
                .starts_with(&format!("/media/{}/", c.shop.tenant))
        );
    }

    let forged = token.replacen(".limits.", ".draft.", 1);
    for token in [forged, token.replacen(".limits.", ".", 1)] {
        assert_eq!(with(&token).await["sections"], own["sections"], "{token}");
    }

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    for sql in [
        "UPDATE products SET status = 'draft'",
        "DELETE FROM product_categories",
        "DELETE FROM categories",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    let empty_shop = with(&token).await;
    assert_eq!(outline(&empty_shop), outline(&page), "a shop without goods");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_winner_becomes_the_hero_of_the_page_and_of_the_open_draft(db: PgPool) {
    let c = setup(&db, "home-winner").await;
    c.publish(&title("Jaro")).await;
    let mut draft = title("Léto");
    draft["hero"]["subtitle"] = json!({ "cs": "Rozepsaný text" });
    draft["sections"] = json!([story("s-draft")]);
    let saved = c.save(&draft).await;
    let before = c.editor().await;
    assert_eq!(before["winner_since"], Value::Null);

    let id = start_with(&c.runtime, c.shop.tenant, hero_arms()).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::experiments::promote(&mut tx, "clerk", id)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(c.hero(c.shop.cz).await["title"], "Podzim");
    let after = c.editor().await;
    assert_ne!(after["winner_since"], Value::Null);
    draft["hero"]["title"] = json!({ "cs": "Podzim" });
    assert_eq!(after["draft"]["hero"], draft["hero"]);
    assert_eq!(after["draft"]["sections"][0]["id"], "s-draft");
    assert_eq!(after["draft"]["live_changed"], false, "it has the winner");

    c.refused(Call::post(PUBLISH, saved), "home_draft_changed")
        .await;
    c.refused(Call::put(DRAFT, title("Léto")), "hero_winner_newer")
        .await;
    let kept = json!({ "draft": after["draft"]["id"] });
    let (status, body) = c.admin(Call::post(PUBLISH, kept)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let live = c.home(c.shop.cz).await;
    assert_eq!(live["hero"]["title"], "Podzim");
    assert_eq!(live["sections"][1]["id"], "s-draft");

    let versions = c.versions().await;
    c.restore(versions.iter().find(|v| v["number"] == 2).unwrap())
        .await;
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
    commerce::home::save_draft(&mut write, "clerk", hero, None, None, None)
        .await
        .unwrap();

    let mut test = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let mut start = Box::pin(commerce::experiments::start(&mut test, "boss", id));
    assert!(tokio::time::timeout(WAIT, &mut start).await.is_err());
    write.commit().await.unwrap();
    start.await.unwrap();
}

const TESTS: &str = "/admin/v1/experiments";

impl Ctx {
    async fn boss(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&sign(&claims("boss")))
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn ready_for_tests(&self) {
        testkit::staff(&self.runtime, self.shop.tenant, "boss", "owner").await;
        publish_cookie_page(&self.runtime, self.shop.tenant).await;
    }

    async fn test_draft(&self, saved: &Value) -> (StatusCode, Value) {
        let change = json!({ "kind": "home", "draft": saved["draft"] });
        self.boss(Call::post(
            TESTS,
            json!({ "name": "home", "change": change }),
        ))
        .await
    }

    async fn act(&self, test: &Value, what: &str) -> (StatusCode, Value) {
        let uri = format!("{TESTS}/{}/{what}", test["id"].as_str().unwrap());
        self.boss(Call::post(&uri, json!({}))).await
    }

    async fn started(&self, draft: &Value) -> Value {
        let (status, test) = self.test_draft(&self.save(draft).await).await;
        assert_eq!(status, StatusCode::CREATED, "{test}");
        let (status, body) = self.act(&test, "start").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        test
    }

    async fn seen(&self, market: Uuid, test: &Value, arm: &str) -> Value {
        let id = test["id"].as_str().unwrap();
        let (status, body, _) = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", market.to_string())
            .header("x-experiment", format!("{id}:{}:{arm}", test["version"]))
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_is_tested_beside_the_live_page_and_the_winner_can_be_taken_back(db: PgPool) {
    let c = setup(&db, "home-ab").await;
    c.ready_for_tests().await;
    c.publish(&title("Jaro")).await;
    let live = c.home(c.shop.cz).await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let draft = json!({
        "hero": { "title": {"cs": "Léto", "sk": "Leto"}, "image": {"asset_id": picture, "alt": {}} },
        "sections": [story("s-story"), picked(&[c.shop.product])[0]],
    });
    let test = c.started(&draft).await;
    assert_eq!(test["change"]["kind"], "home");
    assert_eq!(test["change"]["hero"], draft["hero"]);
    assert_eq!(c.home(c.shop.cz).await, live, "who does not take part");
    assert_eq!(c.seen(c.shop.cz, &test, "control").await, live);

    let cz = c.seen(c.shop.cz, &test, "variant").await;
    assert_eq!(cz["hero"]["title"], "Léto");
    assert_ne!(cz["hero"]["image"], live["hero"]["image"]);
    let ids = |page: &Value| -> Vec<String> {
        let sections = page["sections"].as_array().unwrap().iter();
        sections
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&cz), ["hero", "s-story", "s-picked"]);
    let tags = cz["cache"]["tags"].as_array().unwrap();
    assert!(tags.contains(&json!(format!("product:{}", c.shop.product))));
    assert_eq!(cz["cache"]["max_age"], live["cache"]["max_age"]);
    let sk = c.seen(c.shop.sk, &test, "variant").await;
    assert_eq!(sk["hero"]["title"], "Leto");

    let (status, body) = c.act(&test, "promote").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.home(c.shop.cz).await, cz);
    assert_eq!(c.editor().await["draft"], Value::Null, "the draft that won");
    let versions = c.versions().await;
    assert_eq!(versions[0]["number"], 3);
    c.restore(&versions[1]).await;
    assert_eq!(c.home(c.shop.cz).await, live);
}

impl Ctx {
    async fn theme_with(&self, sections: &'static str) {
        default_theme(&self.s, &self.runtime).await;
        let sql = sqlx::AssertSqlSafe(format!(
            "UPDATE platform.theme_artifacts SET sections = '{{{sections}}}'"
        ));
        sqlx::query(sql).execute(&self.runtime).await.unwrap();
    }

    async fn not_made(&self, draft: &Value, status: StatusCode, why: &str) {
        let (got, body) = self.test_draft(&self.save(draft).await).await;
        assert_eq!((got, body["code"].as_str()), (status, Some(why)), "{draft}");
    }

    async fn not_done(&self, test: &Value, what: &str, why: &str) {
        let (status, body) = self.act(test, what).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some(why))
        );
    }

    async fn stopped(&self, test: &Value) {
        let (status, body) = self.act(test, "stop").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
}

fn page(sections: &[Value]) -> Value {
    json!({ "hero": {}, "sections": sections })
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_shoppers_would_not_see_as_different_is_not_tested(db: PgPool) {
    let c = setup(&db, "home-ab-same").await;
    c.ready_for_tests().await;
    c.theme_with("hero,products,text_picture").await;
    c.publish(&page(&[story("s-story")])).await;

    let mut hidden = story("s-hidden");
    hidden["hidden"] = json!(true);
    let tiles = json!({"id": "categories", "type": "categories", "layout": "large"});
    let empty = json!({"id": "s-e", "type": "products", "layout": "row",
                       "source": {"kind": "collection", "id": c.collection().await}});
    c.sql(
        "UPDATE collections SET product_ids = '{}' WHERE id = $1",
        serde_json::from_value(empty["source"]["id"].clone()).unwrap(),
    )
    .await;
    for same in [
        page(&[story("s-story")]),
        page(&[story("s-story"), hidden]),
        page(&[tiles, story("s-story")]),
        page(&[story("s-story"), empty]),
    ] {
        c.not_made(&same, StatusCode::CONFLICT, "nothing_to_test")
            .await;
    }

    c.sql(
        "UPDATE markets SET locales = '{cs,en}' WHERE id = $1",
        c.shop.cz,
    )
    .await;
    let mut english = story("s-story");
    for field in ["heading", "text"] {
        english[field]["en"] = json!("In English");
    }
    let (status, body) = c.test_draft(&c.save(&page(&[english])).await).await;
    assert_eq!(status, StatusCode::CREATED, "one language differs: {body}");

    let offers = |source: Value| {
        json!({"id": "s-offers", "type": "products", "layout": "row",
               "heading": {"cs": "Nabídka", "sk": "Ponuka"}, "source": source})
    };
    c.publish(&page(&[offers(json!({"kind": "automatic"}))]))
        .await;
    let same_product = offers(json!({"kind": "category", "id": c.shop.category}));
    let (status, body) = c.test_draft(&c.save(&page(&[same_product])).await).await;
    assert_eq!(status, StatusCode::CREATED, "another source: {body}");

    let button = json!({"label": {"cs": "Zpět", "sk": "Späť"}, "href": "/#s-story"});
    let mut linked = story("s-back");
    linked["button"] = button;
    c.publish(&page(&[story("s-story"), linked.clone()])).await;
    let (status, body) = c
        .test_draft(&c.save(&page(&[story("s-another"), linked])).await)
        .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "a link loses its target: {body}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_that_could_not_be_published_is_not_tested(db: PgPool) {
    let c = setup(&db, "home-ab-refused").await;
    c.ready_for_tests().await;
    let mut bare = story("s-story");
    bare["image"] = json!({ "asset_id": c.asset(c.shop.tenant, "ready").await });
    c.not_made(
        &page(&[bare]),
        StatusCode::UNPROCESSABLE_ENTITY,
        "home_picture_undescribed",
    )
    .await;

    let mine = c.save(&title("Moje")).await;
    c.save(&title("Jejich")).await;
    let (status, body) = c.test_draft(&mine).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("home_draft_changed"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_running_home_test_locks_the_live_page_and_leaves_drafts_open(db: PgPool) {
    let c = setup(&db, "home-ab-lock").await;
    c.ready_for_tests().await;
    c.publish(&title("Jaro")).await;
    let old_page = c.started(&title("Starší stránka")).await;
    c.stopped(&old_page).await;
    let change = json!({"kind": "hero", "hero": {"title": {"cs": "Starší", "sk": "Starší"}}});
    let (_, old_text) = c
        .boss(Call::post(
            TESTS,
            json!({ "name": "text", "change": change }),
        ))
        .await;
    assert_eq!(c.act(&old_text, "start").await.0, StatusCode::NO_CONTENT);
    c.not_done(&old_page, "promote", "hero_test_running").await;
    c.stopped(&old_text).await;

    let test = c.started(&title("Léto")).await;
    assert_eq!(
        c.editor().await["home_test"],
        json!({ "id": test["id"], "name": "home" })
    );
    let next = c.save(&title("Podzim")).await;
    c.refused(Call::post(PUBLISH, next), "home_test_running")
        .await;
    let first = c.versions().await[1]["id"].as_str().unwrap().to_owned();
    let restore = format!("{VERSIONS}/{first}/restore");
    c.refused(Call::post(&restore, json!({})), "home_test_running")
        .await;
    for old in [&old_page, &old_text] {
        c.not_done(old, "promote", "home_test_running").await;
    }
    assert_eq!(c.hero(c.shop.cz).await["title"], "Jaro");

    let (status, body) = c.act(&test, "promote").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.hero(c.shop.cz).await["title"], "Léto");
    let editor = c.editor().await;
    assert_eq!(editor["home_test"], Value::Null);
    assert_eq!(editor["draft"]["hero"]["title"]["cs"], "Podzim");
    assert_eq!(editor["draft"]["live_changed"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_home_test_starts_only_beside_the_page_it_was_made_beside(db: PgPool) {
    let c = setup(&db, "home-ab-stale").await;
    c.ready_for_tests().await;
    let changed = async |test: &Value| {
        let uri = format!("{TESTS}/{}", test["id"].as_str().unwrap());
        c.boss(Call::get(&uri)).await.1["home_changed"].clone()
    };
    let (_, test) = c.test_draft(&c.save(&title("Léto")).await).await;
    assert_eq!(changed(&test).await, false);
    c.publish(&title("Jaro")).await;
    assert_eq!(changed(&test).await, true);
    c.not_done(&test, "start", "home_changed").await;

    let again = c.started(&title("Léto")).await;
    assert_eq!(again["version"], 2);
    c.stopped(&again).await;
    c.publish(&title("Podzim")).await;
    assert_eq!(changed(&again).await, true, "the late winner replaces it");
    let (status, body) = c.act(&again, "promote").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(changed(&again).await, false, "its own change");
    assert_eq!(c.hero(c.shop.cz).await["title"], "Léto");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_tested_page_loses_what_the_shop_deletes_like_the_live_one(db: PgPool) {
    let c = setup(&db, "home-ab-gone").await;
    c.ready_for_tests().await;
    c.theme_with("hero,products,text_picture").await;
    let picture = c.asset(c.shop.tenant, "ready").await;
    let mut told = story("s-story");
    told["image"] = json!({ "asset_id": picture, "decorative": true });
    let sections = [told, picked(&[c.shop.product])[0].clone()];
    let test = c.started(&page(&sections)).await;
    let before = c.seen(c.shop.cz, &test, "variant").await;
    assert_eq!(outline(&before).len(), 3);
    assert_ne!(before["sections"][1]["image"], Value::Null);

    c.sql(
        "UPDATE products SET status = 'archived' WHERE id = $1",
        c.shop.product,
    )
    .await;
    c.sql("DELETE FROM assets WHERE id = $1", picture).await;
    let after = c.seen(c.shop.cz, &test, "variant").await;
    assert_eq!(outline(&after), [("hero", ""), ("text_picture", "")]);
    assert_eq!(after["sections"][1]["image"], Value::Null);

    assert_eq!(c.act(&test, "promote").await.0, StatusCode::OK);
    assert_eq!(c.home(c.shop.cz).await["sections"], after["sections"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishing_waits_for_a_home_test_that_is_starting(db: PgPool) {
    let c = setup(&db, "home-ab-race").await;
    c.ready_for_tests().await;
    let saved = c.save(&title("Léto")).await;
    let (_, test) = c.test_draft(&saved).await;
    let id = serde_json::from_value(test["id"].clone()).unwrap();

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
        c.refused(Call::post(PUBLISH, saved), "home_test_running")
    );
}
