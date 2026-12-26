use std::time::Duration;

use axum::http::StatusCode;
use commerce::catalog::products::{ProductMedia, ProductStatus};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::catalog::{create, product_input};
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
    let shop = testkit::storefront::shop(&runtime, "filters").await;
    let other = testkit::storefront::shop(&runtime, "neighbour").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

struct Goods {
    low: Uuid,
    out: Uuid,
    free: Uuid,
    posters: Uuid,
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value) {
        let token = sign(&claims("clerk"));
        let (status, body, _) = call
            .tenant(self.shop.tenant)
            .token(&token)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn skus(&self, list: &str, key: &str, query: &str) -> Vec<String> {
        let (status, body) = self
            .call(Call::get(&format!("/admin/v1/{list}?{query}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(
            body["total"],
            items.len(),
            "{query}: the count agrees with the list"
        );
        items
            .iter()
            .map(|i| i[key].as_str().unwrap().to_owned())
            .collect()
    }

    async fn products(&self, query: &str) -> Vec<String> {
        self.skus("products", "default_sku", query).await
    }

    async fn levels(&self, query: &str) -> Vec<String> {
        self.skus("inventory", "sku", query).await
    }

    async fn level(&self, variant: Uuid, on_hand: i32, track: bool, allow_backorder: bool) {
        let (status, body) = self
            .call(Call::post(
                &format!("/admin/v1/inventory/{variant}/adjustments"),
                json!({ "on_hand": on_hand }),
            ))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = self
            .call(Call::put(
                &format!("/admin/v1/inventory/{variant}"),
                json!({ "track": track, "allow_backorder": allow_backorder }),
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Beside the shop's TEE (active, brand Testkit, 2 x 10 pieces, from 129 CZK or 5.20 EUR):
    /// LOW-1/LOW-2 with 5 and 6 pieces, OUT-1 sold out but sold on, FREE-1 without stock keeping.
    async fn goods(&self) -> Goods {
        let posters = testkit::catalog::category(
            &self.runtime,
            self.shop.tenant,
            "plagaty",
            Some(self.shop.category),
        )
        .await
        .id;
        let mut low = product_input("LOW", 2);
        low.brand = Some("Žabka & syn".into());
        low.category_ids = vec![posters];
        let low = create(&self.runtime, self.shop.tenant, &low).await;
        let mut out = product_input("OUT", 1);
        out.status = ProductStatus::Draft;
        out.brand = None;
        let out = create(&self.runtime, self.shop.tenant, &out).await;
        let mut free = product_input("FREE", 1);
        free.status = ProductStatus::Archived;
        free.media = vec![ProductMedia {
            asset_id: self
                .asset(
                    "ready",
                    json!([{ "key": "free.webp", "width": 160, "height": 200, "format": "webp", "bytes": 1 }]),
                )
                .await,
            variant_sku: None,
            alt_i18n: Default::default(),
        }];
        let free = create(&self.runtime, self.shop.tenant, &free).await;
        testkit::pricing::set_prices(
            &self.runtime,
            self.shop.tenant,
            self.shop.czk,
            &[
                (low.variants[0].id, 50_000),
                (low.variants[1].id, 9_900),
                (out.variants[0].id, 12_901),
            ],
        )
        .await;
        self.level(low.variants[0].id, 5, true, false).await;
        self.level(low.variants[1].id, 6, true, false).await;
        self.level(out.variants[0].id, 0, true, true).await;
        self.level(free.variants[0].id, 0, false, false).await;
        Goods {
            low: low.id,
            out: out.id,
            free: free.id,
            posters,
        }
    }

    async fn asset(&self, status: &str, variants: Value) -> Uuid {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO assets (tenant_id, key, status, variants)
             VALUES ($1, 'original', $2, $3) RETURNING id",
        )
        .bind(self.shop.tenant)
        .bind(status)
        .bind(variants)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    async fn export(&self, user: &str, list: &str, body: Value) -> (StatusCode, String, String) {
        let (status, text, res) = Call::post(&format!("/admin/v1/{list}/export"), body)
            .tenant(self.shop.tenant)
            .token(&sign(&claims(user)))
            .send_text(&self.s)
            .await;
        if status == StatusCode::OK {
            assert_eq!(res.headers()["content-type"], "text/csv; charset=utf-8");
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
        let file = res.headers().get("content-disposition");
        let file = file.map_or("", |v| v.to_str().unwrap()).to_owned();
        (status, text, file)
    }

    async fn rows(&self, list: &str, locale: &str, mut body: Value) -> Vec<String> {
        body["locale"] = json!(locale);
        let (status, csv, _) = self.export("boss", list, body).await;
        assert_eq!(status, StatusCode::OK, "{csv}");
        assert!(csv.starts_with('\u{feff}'), "Excel reads it as UTF-8");
        csv.trim_start_matches('\u{feff}')
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn products_are_filtered_by_what_they_are_and_what_they_cost(db: PgPool) {
    let c = setup(db).await;
    let g = c.goods().await;
    let (cz, sk) = (c.shop.cz, c.shop.sk);

    let all = ["FREE-1", "OUT-1", "LOW-1", "TEE-1"];
    assert_eq!(c.products("").await, all);
    for (query, want) in [
        ("status=active".to_owned(), &["LOW-1", "TEE-1"][..]),
        ("status=draft&status=archived".into(), &["FREE-1", "OUT-1"]),
        (format!("category_id={}", c.shop.category), &["TEE-1"]),
        (
            format!("category_id={}&category_id={}", c.shop.category, g.posters),
            &["LOW-1", "TEE-1"],
        ),
        ("brand=Testkit".into(), &["FREE-1", "TEE-1"]),
        (
            "brand=Testkit&brand=%C5%BDabka+%26+syn".into(),
            &["FREE-1", "LOW-1", "TEE-1"],
        ),
        ("missing_picture=true".into(), &["OUT-1", "LOW-1", "TEE-1"]),
        ("missing_picture=false".into(), &all),
        (
            format!("market_id={cz}&price_max=12900"),
            &["LOW-1", "TEE-1"],
        ),
        (
            format!("market_id={cz}&price_min=12900"),
            &["OUT-1", "TEE-1"],
        ),
        (
            format!("market_id={cz}&price_min=9901&price_max=12900"),
            &["TEE-1"],
        ),
        (format!("market_id={sk}&price_min=520"), &["TEE-1"]),
        (format!("market_id={}&price_min=0", c.other.cz), &[]),
        ("status=active&brand=Testkit&q=tee".to_owned(), &["TEE-1"]),
    ] {
        assert_eq!(c.products(&query).await, want, "{query}");
    }

    let (_, page) = c.call(Call::get("/admin/v1/products?limit=1")).await;
    assert_eq!(page["total"], 4, "all matching products, not one page");
    let next = format!(
        "/admin/v1/products?limit=1&cursor={}",
        page["next_cursor"].as_str().unwrap()
    );
    assert_eq!(c.call(Call::get(&next)).await.1["total"], Value::Null);

    let (_, page) = c
        .call(Call::get(&format!(
            "/admin/v1/products?market_id={sk}&price_min=1"
        )))
        .await;
    assert_eq!(
        (
            &page["items"][0]["price_from"],
            &page["items"][0]["currency"]
        ),
        (&json!(520), &json!("EUR")),
        "the list shows the prices it filters by"
    );

    let (status, body) = c.call(Call::get("/admin/v1/products?price_min=1")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "market_required");
    let many = vec!["brand=x"; 51].join("&");
    for refused in ["status=sold", "stock=gone", "category_id=1", &many] {
        let (status, body) = c
            .call(Call::get(&format!("/admin/v1/products?{refused}")))
            .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{refused}: {body}"
        );
    }
    let (_, brands) = c.call(Call::get("/admin/v1/products/brands")).await;
    assert_eq!(brands, json!({ "items": ["Testkit", "Žabka & syn"] }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn running_low_means_the_same_for_products_and_for_stock(db: PgPool) {
    let c = setup(db).await;
    c.goods().await;

    for (level, products, variants) in [
        ("out", &["OUT-1"][..], &["OUT-1"][..]),
        ("low", &["OUT-1", "LOW-1"], &["LOW-1", "OUT-1"]),
        (
            "enough",
            &["FREE-1", "TEE-1"],
            &["TEE-1", "TEE-2", "LOW-2", "FREE-1"],
        ),
    ] {
        assert_eq!(
            c.products(&format!("stock={level}")).await,
            products,
            "{level}"
        );
        assert_eq!(
            c.levels(&format!("state={level}")).await,
            variants,
            "{level}"
        );
    }
    assert_eq!(
        c.products("stock=enough&stock=out").await,
        ["FREE-1", "OUT-1", "TEE-1"]
    );
    assert_eq!(c.levels("state=low&state=enough").await.len(), 6);

    assert_eq!(c.levels("allow_backorder=true").await, ["OUT-1"]);
    assert_eq!(c.levels("allow_backorder=false").await.len(), 5);
    assert_eq!(c.products("allow_backorder=true").await, ["OUT-1"]);
    assert_eq!(c.levels("state=low&allow_backorder=false").await, ["LOW-1"]);
    assert_eq!(
        c.products("stock=low&allow_backorder=false").await,
        ["LOW-1"]
    );
    assert_eq!(c.levels("state=low&q=out").await, ["OUT-1"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_export_holds_the_filtered_or_the_chosen_products_in_plain_words(db: PgPool) {
    let c = setup(db).await;
    let g = c.goods().await;
    let foreign = c.other.product;

    assert_eq!(
        c.rows("products", "en", json!({ "filter": {} })).await,
        [
            "Name;Code (SKU);Status;Brand;Categories;Variants;Available;Stock level;Lowest price;Regular price;Currency;Picture",
            "Product FREE;FREE-1;Archived;Testkit;;1;;Not tracked;;;CZK;Yes",
            "Product OUT;OUT-1;Draft;;;1;0;Out of stock;129,01;;CZK;No",
            "Product LOW;LOW-1;Active;Žabka & syn;plagaty;2;11;Running low;99,00;;CZK;No",
            "Product TEE;TEE-1;Active;Testkit;trika;2;20;Enough;129,00;;CZK;No",
        ]
    );
    let filtered = json!({ "filter": {
        "stock": ["low"], "status": ["active", "draft"], "market_id": c.shop.cz, "price_max": 12_900
    } });
    let rows = c.rows("products", "cs", filtered).await;
    assert_eq!(
        rows,
        [
            "Název;Kód (SKU);Stav;Značka;Kategorie;Varianty;K dispozici;Zásoba;Nejnižší cena;Běžná cena;Měna;Obrázek",
            "Product LOW;LOW-1;Aktivní;Žabka & syn;plagaty;2;11;Dochází;99,00;;CZK;Ne",
        ]
    );
    let chosen = json!({ "filter": {}, "ids": [g.out, foreign, g.free] });
    let rows = c.rows("products", "sk", chosen).await;
    assert_eq!(rows.len(), 3, "never another shop's product: {rows:?}");
    assert!(rows[1].contains("Archivovaný;"), "{}", rows[1]);
    let none = c
        .rows("products", "en", json!({ "filter": {}, "ids": [] }))
        .await;
    assert_eq!(none.len(), 1, "nothing chosen is nothing, not everything");

    let body = json!({ "locale": "sk", "filter": {} });
    let (_, _, file) = c.export("boss", "products", body.clone()).await;
    assert!(
        file.starts_with("attachment; filename=\"produkty-20") && file.ends_with(".csv\""),
        "{file}"
    );
    assert_eq!(
        c.export("clerk", "products", body).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, log) = c.log().await;
    assert_eq!(log[0]["action"], "product.exported");
    assert_eq!(log[0]["diff"], json!({ "rows": 4 }));
    assert_ne!(g.low, g.out);
}

#[sqlx::test(migrations = "../../migrations")]
async fn chosen_rows_come_out_as_the_filtered_list_shows_them(db: PgPool) {
    let c = setup(db).await;
    let g = c.goods().await;

    let slovak = json!({ "market_id": c.shop.sk, "price_max": 520 });
    let chosen = json!({ "filter": slovak, "ids": [c.shop.product, g.low] });
    let rows = c.rows("products", "en", chosen).await;
    assert_eq!(rows.len(), 2, "LOW has no Slovak price: {rows:?}");
    assert_eq!(
        rows[1],
        "Product TEE;TEE-1;Active;Testkit;trika;2;20;Enough;5,20;;EUR;No"
    );

    let (first, second) = (c.shop.variants[0], c.shop.variants[1]);
    c.level(first, 3, true, false).await;
    let chosen = json!({ "filter": { "state": ["low"] }, "ids": [first, second] });
    let rows = c.rows("inventory", "en", chosen).await;
    assert_eq!(rows.len(), 2, "TEE-2 does not run low: {rows:?}");
    assert!(rows[1].contains(";TEE-1;3;"), "{}", rows[1]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_that_cannot_be_shown_is_missing(db: PgPool) {
    let c = setup(db).await;
    c.goods().await;
    for (sku, status) in [("BROKEN", "failed"), ("WAITING", "processing")] {
        let mut product = product_input(sku, 1);
        product.media = vec![ProductMedia {
            asset_id: c.asset(status, json!([])).await,
            variant_sku: None,
            alt_i18n: Default::default(),
        }];
        create(&c.runtime, c.shop.tenant, &product).await;
    }

    let missing = ["WAITING-1", "BROKEN-1", "OUT-1", "LOW-1", "TEE-1"];
    assert_eq!(c.products("missing_picture=true").await, missing);
    let rows = c
        .rows(
            "products",
            "en",
            json!({ "filter": { "missing_picture": true } }),
        )
        .await;
    assert_eq!(rows.len(), 1 + missing.len());
    assert!(rows[1..].iter().all(|row| row.ends_with(";No")), "{rows:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_stock_export_has_one_row_for_each_variant(db: PgPool) {
    let c = setup(db).await;
    c.goods().await;

    assert_eq!(
        c.rows("inventory", "en", json!({ "filter": { "state": ["low"] } }))
            .await,
        [
            "Product;Variant;Code (SKU);In stock;Reserved;Available;Stock level;Sold even when out of stock",
            "Product LOW;V1;LOW-1;5;0;5;Running low;No",
            "Product OUT;;OUT-1;0;0;0;Out of stock;Yes",
        ]
    );
    let rows = c
        .rows(
            "inventory",
            "cs",
            json!({ "filter": {}, "ids": [c.shop.variants[1], c.other.variants[0]] }),
        )
        .await;
    assert_eq!(
        rows,
        [
            "Produkt;Varianta;Kód (SKU);Skladem;Rezervováno;K dispozici;Zásoba;Prodává se i po vyprodání",
            "Product TEE;V2;TEE-2;10;0;10;Dost kusů;Ne",
        ]
    );
    let all = c.rows("inventory", "sk", json!({ "filter": {} })).await;
    assert_eq!(all.len(), 7);
    assert!(all[6].ends_with(";;Nesleduje sa;Nie"), "{}", all[6]);

    let body = json!({ "locale": "en", "filter": {} });
    let (_, _, file) = c.export("boss", "inventory", body.clone()).await;
    assert!(
        file.starts_with("attachment; filename=\"stock-20"),
        "{file}"
    );
    assert_eq!(
        c.export("clerk", "inventory", body).await.0,
        StatusCode::FORBIDDEN
    );
    let (_, log) = c.log().await;
    assert_eq!(log[0]["action"], "inventory.exported");
    assert_eq!(log[0]["diff"], json!({ "rows": 6 }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_export_is_not_cut_at_a_page_and_not_held_to_a_batch(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "WITH p AS (INSERT INTO products (tenant_id, brand)
             SELECT $1, 'Bulk' FROM generate_series(1, 1100) RETURNING id)
         INSERT INTO variants (tenant_id, product_id, sku, position, is_default)
         SELECT $1, id, 'BULK-' || id, 0, true FROM p",
    )
    .bind(c.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let all = c
        .rows("products", "en", json!({ "filter": { "brand": ["Bulk"] } }))
        .await;
    assert_eq!(all.len(), 1101);
    let all = c
        .rows("inventory", "en", json!({ "filter": { "q": "bulk-" } }))
        .await;
    assert_eq!(all.len(), 1101);
}

impl Ctx {
    async fn log(&self) -> (StatusCode, Value) {
        let (status, body, _) = Call::get("/admin/v1/audit-log?area=products")
            .tenant(self.shop.tenant)
            .token(&sign(&claims("boss")))
            .send(&self.s)
            .await;
        (status, body["items"].clone())
    }
}
