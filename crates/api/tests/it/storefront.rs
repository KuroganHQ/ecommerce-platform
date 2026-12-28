//! Storefront API through the router: authorization matrix (A4), page models, cart and the
//! checkout handoff (A1), SEO files, redirects, storefront tokens, artifacts (real Postgres as
//! the runtime role).

use std::time::Duration;

use axum::http::StatusCode;
use chrono::Utc;
use commerce::promotions::coupons::{self, CouponInput};
use commerce::promotions::sales::{self, SaleDiscount, SaleInput, SaleTargets};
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
    owner: String,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        owner: sign(&claims("boss")),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

/// A call as the edge makes it for `shop`'s market `market`.
fn sf<'a>(call: Call<'a>, shop: &Shop, market: Uuid) -> Call<'a> {
    call.header("x-storefront-token", shop.token.clone())
        .header("x-market", market.to_string())
        .header("x-shop-origin", shop.origin_of(market).as_str())
}

impl Ctx {
    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        let (s, b, _) = sf(Call::get(uri), &self.shop, self.shop.cz)
            .send(&self.s)
            .await;
        (s, b)
    }

    async fn new_cart(&self, market: Uuid) -> String {
        let (status, _, res) = sf(
            Call::post("/storefront/v1/cart", json!({})),
            &self.shop,
            market,
        )
        .send(&self.s)
        .await;
        assert_eq!(status, StatusCode::CREATED);
        res.headers()["x-cart-token"].to_str().unwrap().to_owned()
    }

    async fn cart(&self, call: Call<'_>, market: Uuid, token: &str) -> (StatusCode, Value) {
        let (s, b, _) = sf(call, &self.shop, market)
            .header("x-cart-token", token)
            .send(&self.s)
            .await;
        (s, b)
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn storefront_calls_need_a_token_whose_tenant_owns_the_market(db: PgPool) {
    let c = setup(db).await;
    let (status, body, _) = Call::get("/storefront/v1/shop").send(&c.s).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("missing_storefront_token"))
    );
    let (status, body, _) = Call::get("/storefront/v1/shop")
        .header("x-storefront-token", format!("sf_{}", "f".repeat(64)))
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_storefront_token"))
    );
    // Our token with the other tenant's market: the market is invisible under our RLS scope.
    let (status, body, _) = sf(Call::get("/storefront/v1/shop"), &c.shop, c.other.cz)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("market_mismatch"))
    );
    // A forged tenant header that disagrees with the token.
    let (status, body, _) = sf(Call::get("/storefront/v1/shop"), &c.shop, c.shop.cz)
        .header("x-tenant", c.other.tenant.to_string())
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("tenant_mismatch"))
    );
    let (status, _, _) = Call::get("/storefront/v1/shop")
        .header("x-storefront-token", c.shop.token.clone())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "market required");
    // The Admin API never accepts a storefront token.
    let (status, _, _) = Call::get("/admin/v1/markets")
        .token(&c.shop.token)
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn page_models_carry_seo_and_cache_hints(db: PgPool) {
    let c = setup(db).await;
    let (status, shop) = c.get("/storefront/v1/shop").await;
    assert_eq!(status, StatusCode::OK, "{shop}");
    assert_eq!(shop["locale"], "cs");
    assert_eq!(shop["currency"], "CZK");
    assert_eq!(shop["messages"]["cart.add"], "Přidat do košíku");
    assert_eq!(shop["menus"]["main"][0]["href"], "/c/trika");
    assert_eq!(shop["cache"]["public"], true);
    assert_eq!(shop["markets"].as_array().unwrap().len(), 2);
    assert_eq!(shop["seo"]["canonical"], "http://shop.localhost:8080/");
    assert_eq!(shop["checkout_url"], "http://checkout.shop.localhost:8080");
    assert_eq!(shop["base_path"], "");

    let (status, home) = c.get("/storefront/v1/pages/home").await;
    assert_eq!(status, StatusCode::OK, "{home}");
    assert_eq!(home["featured"][0]["slug"], "tee-cs");
    assert_eq!(home["featured"][0]["price"]["formatted"], "129,00\u{a0}Kč");
    assert_eq!(home["featured"][0]["price_varies"], true);

    let (status, page) = c.get("/storefront/v1/pages/product/tee-cs").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["product"]["variants"].as_array().unwrap().len(), 2);
    assert_eq!(page["product"]["variants"][0]["stock"], "in_stock");
    assert_eq!(
        page["product"]["variants"][0]["reference_price"],
        Value::Null
    );
    assert_eq!(
        page["seo"]["canonical"],
        "http://shop.localhost:8080/p/tee-cs"
    );
    assert_eq!(
        page["cache"]["tags"][0],
        format!("product:{}", c.shop.product)
    );
    let types: Vec<&str> = page["seo"]["json_ld"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["@type"].as_str().unwrap())
        .collect();
    assert_eq!(types, ["Product", "BreadcrumbList"]);
    assert_eq!(page["seo"]["json_ld"][0]["offers"][0]["price"], "129.00");
    assert_eq!(page["breadcrumbs"][1]["href"], "/c/trika");

    // The same product in the SK market: EUR, Slovak messages, its own canonical host.
    let (status, sk, _) = sf(
        Call::get("/storefront/v1/pages/product/tee-cs"),
        &c.shop,
        c.shop.sk,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        sk["product"]["variants"][0]["price"]["formatted"],
        "5,20\u{a0}€"
    );
    assert_eq!(
        sk["seo"]["canonical"],
        "http://shop-sk.localhost:8080/p/tee-cs"
    );

    let (status, _) = c.get("/storefront/v1/pages/product/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Another tenant's product is not reachable with our token.
    let (status, _, _) = sf(
        Call::get("/storefront/v1/pages/product/tee-cs"),
        &c.other,
        c.other.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK, "its own product with the same slug");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_second_market_locale_gets_prefixed_hrefs_and_alternates(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE markets SET locales = ARRAY['sk', 'cs'] WHERE id = $1")
        .bind(c.shop.sk)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let get = async |uri: &str, locale: &str| {
        let (status, body, _) = sf(Call::get(uri), &c.shop, c.shop.sk)
            .header("x-locale", locale)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };

    let shop = get("/storefront/v1/shop", "cs").await;
    assert_eq!(shop["locale"], "cs");
    assert_eq!(shop["base_path"], "/cs");
    assert_eq!(shop["messages"]["cart.add"], "Přidat do košíku");
    assert_eq!(shop["menus"]["main"][0]["href"], "/cs/c/trika");
    assert_eq!(shop["seo"]["canonical"], "http://shop-sk.localhost:8080/cs");
    let locales: Vec<(&str, &str)> = shop["locales"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["locale"].as_str().unwrap(), l["href"].as_str().unwrap()))
        .collect();
    assert_eq!(
        locales,
        [
            ("sk", "http://shop-sk.localhost:8080/"),
            ("cs", "http://shop-sk.localhost:8080/cs")
        ]
    );

    let page = get("/storefront/v1/pages/product/tee-cs", "cs").await;
    assert_eq!(
        page["seo"]["canonical"],
        "http://shop-sk.localhost:8080/cs/p/tee-cs"
    );
    assert_eq!(page["breadcrumbs"][0]["href"], "/cs");
    assert_eq!(page["breadcrumbs"][1]["href"], "/cs/c/trika");
    assert_eq!(
        page["seo"]["json_ld"][1]["itemListElement"][1]["item"],
        "http://shop-sk.localhost:8080/cs/c/trika"
    );
    let alts: Vec<(&str, &str)> = page["seo"]["alternates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["locale"].as_str().unwrap(), a["href"].as_str().unwrap()))
        .collect();
    assert_eq!(
        alts,
        [
            ("cs-CZ", "http://shop.localhost:8080/p/tee-cs"),
            ("x-default", "http://shop.localhost:8080/p/tee-cs"),
            ("cs-SK", "http://shop-sk.localhost:8080/cs/p/tee-cs"),
        ]
    );

    let listing = get("/storefront/v1/pages/category/trika", "cs").await;
    assert_eq!(
        listing["seo"]["canonical"],
        "http://shop-sk.localhost:8080/cs/c/trika"
    );
    assert!(
        listing["sort"][1]["href"]
            .as_str()
            .unwrap()
            .starts_with("/cs/c/trika?"),
        "{}",
        listing["sort"]
    );

    // The SK sitemap lists the product in the locale it exists in (Czech only here).
    let (_, chunk, _) = sf(
        Call::get("/storefront/v1/files/sitemap-1.xml"),
        &c.shop,
        c.shop.sk,
    )
    .send_text(&c.s)
    .await;
    assert!(
        chunk.contains("<loc>http://shop-sk.localhost:8080/cs/p/tee-cs</loc>"),
        "{chunk}"
    );
    assert!(!chunk.contains("<loc>http://shop-sk.localhost:8080/p/tee-cs</loc>"));
    assert!(chunk.contains("<loc>http://shop-sk.localhost:8080/cs</loc>"));

    // (No sk-SK alternate: the product has no Slovak translation.) The default locale stays
    // unprefixed.
    let sk = get("/storefront/v1/shop", "sk").await;
    assert_eq!(sk["base_path"], "");
    assert_eq!(sk["menus"]["main"][0]["href"], "/c/trika");
}

#[sqlx::test(migrations = "../../migrations")]
async fn sales_show_the_omnibus_reference_only_with_a_claim(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sales::create(
        &mut tx,
        "test",
        &SaleInput {
            name: "Sleva".into(),
            discount: SaleDiscount::Percent { basis_points: 2000 },
            starts_at: Some(Utc::now() + chrono::Duration::milliseconds(300)),
            ends_at: None,
            targets: SaleTargets {
                all: true,
                ..SaleTargets::default()
            },
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let (_, page) = c.get("/storefront/v1/pages/product/tee-cs").await;
    let v = &page["product"]["variants"][0];
    assert_eq!(v["price"]["amount_minor"], 10_320);
    assert_eq!(v["reference_price"]["amount_minor"], 12_900);
    assert_eq!(v["discount_percent"], 20);
    let (_, listing) = c.get("/storefront/v1/pages/category/trika").await;
    assert_eq!(listing["products"][0]["badges"][0], "sale");
}

#[sqlx::test(migrations = "../../migrations")]
async fn category_listing_filters_sorts_and_marks_filtered_urls_noindex(db: PgPool) {
    let c = setup(db).await;
    let (status, page) = c.get("/storefront/v1/pages/category/trika").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 1);
    assert_eq!(page["seo"]["robots"], Value::Null);
    let size = page["facets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "opt.size")
        .unwrap();
    assert_eq!(size["values"][0]["href"], "/c/trika?f.opt.size=v1");
    let (_, filtered) = c
        .get("/storefront/v1/pages/category/trika?f.opt.size=v2&sort=price_desc")
        .await;
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["seo"]["robots"], "noindex,follow");
    assert_eq!(
        filtered["seo"]["canonical"],
        "http://shop.localhost:8080/c/trika"
    );
    let (_, none) = c
        .get("/storefront/v1/pages/category/trika?f.opt.size=nope")
        .await;
    assert_eq!(
        none["total"], 0,
        "an unknown value restricts (matches nothing), like search"
    );
    let (status, _) = c.get("/storefront/v1/pages/category/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Oversized or odd filter URLs are trimmed to the engine's limits, never a 422.
    let many: String = (0..30)
        .map(|i| format!("f.opt.k{i}=v&f.opt.size=x{i}"))
        .collect::<Vec<_>>()
        .join("&");
    let (status, page) = c
        .get(&format!(
            "/storefront/v1/pages/category/trika?{many}&f.opt._x=1&page=999"
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 0, "restrictions are never dropped");
    let (_, search) = c.get("/storefront/v1/pages/search?q=product%20tee").await;
    assert_eq!(search["total"], 1);
    assert_eq!(search["seo"]["robots"], "noindex,follow");
    // Typeahead is the search engine's (WP7); it is down in this harness: 503, pages still work.
    let (status, _) = c.get("/storefront/v1/search/suggest?q=produ").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrations = "../../migrations")]
async fn carts_are_priced_with_the_markets_vat(db: PgPool) {
    let c = setup(db).await;
    let token = c.new_cart(c.shop.cz).await;
    let (status, cart) = c
        .cart(
            Call::post(
                "/storefront/v1/cart/lines",
                json!({ "variant_id": c.shop.variants[0], "quantity": 2 }),
            ),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{cart}");
    assert_eq!(cart["total"]["amount_minor"], 25_800);
    assert_eq!(cart["vat"][0]["rate"], "21");
    assert_eq!(cart["vat"][0]["vat"]["amount_minor"], 4_478); // round(25800 × 21 / 121)
    assert_eq!(cart["item_count"], 2);
    let version = cart["version"].as_i64().unwrap();

    let line = cart["lines"][0]["id"].as_str().unwrap().to_owned();
    let uri = format!("/storefront/v1/cart/lines/{line}");
    let (_, cart) = c
        .cart(
            Call::patch(&uri, json!({ "quantity": 3 })),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(cart["total"]["amount_minor"], 38_700);
    assert!(cart["version"].as_i64().unwrap() > version);
    let (status, body) = c
        .cart(
            Call::patch(&uri, json!({ "quantity": 11 })),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("insufficient_stock"))
    );

    // Coupon: published, 10 %.
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    coupons::create(
        &mut tx,
        "test",
        &CouponInput {
            code: "VITEJTE10".into(),
            discount: commerce::pricing::cart::CouponDiscount::Percent { basis_points: 1000 },
            currency: None,
            min_subtotal_minor: None,
            starts_at: None,
            ends_at: None,
            usage_limit: None,
            per_customer_limit: None,
            published: true,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (status, body) = c
        .cart(
            Call::post("/storefront/v1/cart/coupons", json!({ "code": "nope" })),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("coupon_not_found"))
    );
    let (_, cart) = c
        .cart(
            Call::post(
                "/storefront/v1/cart/coupons",
                json!({ "code": "vitejte10" }),
            ),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(cart["coupon"]["applied"], true);
    assert_eq!(cart["discount"]["amount_minor"], 3_870);
    assert_eq!(cart["total"]["amount_minor"], 34_830);
    let (_, cart) = c
        .cart(
            Call::delete("/storefront/v1/cart/coupons/VITEJTE10"),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(cart["coupon"], Value::Null);

    // The SK market: EUR prices and Slovak VAT (OSS, destination), 23 %.
    let sk = c.new_cart(c.shop.sk).await;
    let (_, cart) = c
        .cart(
            Call::post(
                "/storefront/v1/cart/lines",
                json!({ "variant_id": c.shop.variants[1] }),
            ),
            c.shop.sk,
            &sk,
        )
        .await;
    assert_eq!(cart["currency"], "EUR");
    assert_eq!(cart["vat"][0]["rate"], "23");
    assert_eq!(cart["ship_to_country"], "SK");
    assert_eq!(cart["total"]["formatted"], "6,00\u{a0}€");
    // A cart is bound to its market.
    let (status, _) = c
        .cart(Call::get("/storefront/v1/cart"), c.shop.cz, &sk)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cart_capabilities_are_tenant_bound_and_rotated_at_handoff(db: PgPool) {
    let c = setup(db).await;
    let token = c.new_cart(c.shop.cz).await;
    // Another tenant's storefront token cannot use our capability.
    let (status, _, _) = sf(Call::get("/storefront/v1/cart"), &c.other, c.other.cz)
        .header("x-cart-token", token.clone())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = c
        .cart(
            Call::post("/storefront/v1/cart/handoff", json!({})),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("cart_empty"))
    );
    c.cart(
        Call::post(
            "/storefront/v1/cart/lines",
            json!({ "variant_id": c.shop.variants[0] }),
        ),
        c.shop.cz,
        &token,
    )
    .await;
    let (status, body) = c
        .cart(
            Call::post("/storefront/v1/cart/handoff", json!({})),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let handoff = body["token"].as_str().unwrap().to_owned();
    // The shop capability is dead now.
    let (status, _) = c
        .cart(Call::get("/storefront/v1/cart"), c.shop.cz, &token)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Redeeming for another market (or tenant) fails without burning the token.
    let (status, _, _) = sf(
        Call::post(
            "/storefront/v1/checkout/handoff",
            json!({ "token": handoff }),
        ),
        &c.shop,
        c.shop.sk,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = sf(
        Call::post(
            "/storefront/v1/checkout/handoff",
            json!({ "token": handoff }),
        ),
        &c.other,
        c.other.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body, _) = sf(
        Call::post(
            "/storefront/v1/checkout/handoff",
            json!({ "token": handoff }),
        ),
        &c.shop,
        c.shop.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let checkout = body["cart_token"].as_str().unwrap().to_owned();
    assert_ne!(checkout, token);
    // Single use.
    let (status, body, _) = sf(
        Call::post(
            "/storefront/v1/checkout/handoff",
            json!({ "token": handoff }),
        ),
        &c.shop,
        c.shop.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_handoff"))
    );
    // The checkout capability reads the same cart but cannot edit it (until WP10).
    let (status, cart) = c
        .cart(Call::get("/storefront/v1/cart"), c.shop.cz, &checkout)
        .await;
    assert_eq!(
        (status, cart["item_count"].as_i64()),
        (StatusCode::OK, Some(1))
    );
    let (status, _) = c
        .cart(
            Call::post(
                "/storefront/v1/cart/lines",
                json!({ "variant_id": c.shop.variants[0] }),
            ),
            c.shop.cz,
            &checkout,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn expired_handoffs_are_refused(db: PgPool) {
    let c = setup(db).await;
    let token = c.new_cart(c.shop.cz).await;
    c.cart(
        Call::post(
            "/storefront/v1/cart/lines",
            json!({ "variant_id": c.shop.variants[0] }),
        ),
        c.shop.cz,
        &token,
    )
    .await;
    let (_, body) = c
        .cart(
            Call::post("/storefront/v1/cart/handoff", json!({})),
            c.shop.cz,
            &token,
        )
        .await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE checkout_handoffs SET expires_at = now() - interval '1 second'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (status, _, _) = sf(
        Call::post(
            "/storefront/v1/checkout/handoff",
            json!({ "token": body["token"] }),
        ),
        &c.shop,
        c.shop.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../../migrations")]
async fn seo_files_per_market(db: PgPool) {
    let c = setup(db).await;
    let text = async |name: &str, market: Uuid| {
        let uri = format!("/storefront/v1/files/{name}");
        let (status, body, _) = sf(Call::get(&uri), &c.shop, market).send_text(&c.s).await;
        (status, body)
    };
    let (_, robots) = text("robots.txt", c.shop.cz).await;
    assert!(
        robots.contains("Sitemap: http://shop.localhost:8080/sitemap.xml"),
        "{robots}"
    );
    let (_, index) = text("sitemap.xml", c.shop.cz).await;
    assert!(
        index.contains("<loc>http://shop.localhost:8080/sitemap-1.xml</loc>"),
        "{index}"
    );
    let (_, chunk) = text("sitemap-1.xml", c.shop.cz).await;
    assert!(
        chunk.contains("<loc>http://shop.localhost:8080/p/tee-cs</loc>"),
        "{chunk}"
    );
    assert!(chunk.contains("<loc>http://shop.localhost:8080/c/trika</loc>"));
    assert!(chunk.contains("hreflang=\"x-default\""));
    let (status, _) = text("sitemap-2.xml", c.shop.cz).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, llms) = text("llms.txt", c.shop.cz).await;
    assert!(llms.starts_with("# shop"), "{llms}");
    let (status, _) = text("secrets.txt", c.shop.cz).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The SK sitemap lists only what has a Slovak URL (the test product has cs/en only).
    let (_, sk) = text("sitemap-1.xml", c.shop.sk).await;
    assert!(!sk.contains("/p/tee-cs"), "{sk}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn redirects_admin_crud_and_resolution(db: PgPool) {
    let c = setup(db).await;
    let admin = async |call: Call<'_>| {
        let (s, b, _) = call.token(&c.owner).tenant(c.shop.tenant).send(&c.s).await;
        (s, b)
    };
    let (status, r) = admin(Call::post(
        "/admin/v1/redirects",
        json!({ "from_path": "/stary-produkt/", "to_path": "/p/tee-cs" }),
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    assert_eq!(r["from_path"], "/stary-produkt");
    let (status, _) = admin(Call::post(
        "/admin/v1/redirects",
        json!({ "from_path": "/x", "to_path": "//evil.example" }),
    ))
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = admin(Call::post(
        "/admin/v1/redirects",
        json!({ "from_path": "/stary-produkt", "to_path": "/p/other" }),
    ))
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, hit) = c
        .get("/storefront/v1/redirects/resolve?path=/stary-produkt?utm=1")
        .await;
    assert_eq!(
        (status, hit["to_path"].as_str(), hit["code"].as_i64()),
        (StatusCode::OK, Some("/p/tee-cs"), Some(301))
    );
    // Not visible to another tenant.
    let (status, _, _) = sf(
        Call::get("/storefront/v1/redirects/resolve?path=/stary-produkt"),
        &c.other,
        c.other.cz,
    )
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let uri = format!("/admin/v1/redirects/{}", r["id"].as_str().unwrap());
    let (status, _) = admin(Call::delete(&uri)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = c
        .get("/storefront/v1/redirects/resolve?path=/stary-produkt")
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_language_taken_away_leads_to_the_address_without_it(db: PgPool) {
    let c = setup(db).await;
    let market = format!("/admin/v1/markets/{}", c.shop.cz);
    let languages = async |default: &str, all: &[&str]| {
        let change = json!({ "default_locale": default, "locales": all });
        let (status, body, _) = Call::patch(&market, change)
            .token(&c.owner)
            .tenant(c.shop.tenant)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };
    let target = async |path: &str| {
        let path = path.replace('&', "%26");
        let (_, hit) = c
            .get(&format!("/storefront/v1/redirects/resolve?path={path}"))
            .await;
        hit["to_path"].as_str().map(|to| {
            assert_eq!(hit["code"], 301);
            to.to_owned()
        })
    };

    languages("cs", &["cs", "en"]).await;
    assert_eq!(target("/en/p/tee-en").await, None);
    assert_eq!(target("/cs/p/tee-cs").await.as_deref(), Some("/p/tee-cs"));

    languages("cs", &["cs"]).await;
    for (from, to) in [
        ("/en", "/"),
        ("/en/", "/"),
        ("/en/p/tee-en", "/p/tee-en"),
        ("/en/search?q=tee&page=2", "/search?q=tee&page=2"),
        ("/en/nothing-here?utm=1", "/nothing-here?utm=1"),
    ] {
        assert_eq!(target(from).await.as_deref(), Some(to), "{from}");
    }
    for path in ["/en//evil.example", "/en/checkout", "/english", "/p/tee-en"] {
        assert_eq!(target(path).await, None, "{path}");
    }
    let (status, page) = c.get("/storefront/v1/pages/product/tee-en").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let (_, shop) = c.get("/storefront/v1/shop").await;
    assert_eq!(shop["locales"].as_array().unwrap().len(), 1);

    languages("cs", &["cs", "en"]).await;
    let (_, page, _) = sf(
        Call::get("/storefront/v1/pages/product/tee-en"),
        &c.shop,
        c.shop.cz,
    )
    .header("x-locale", "en")
    .send(&c.s)
    .await;
    assert!(page.to_string().contains("/en/p/tee-en"), "{page}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn redirects_cannot_claim_platform_paths(db: PgPool) {
    let c = setup(db).await;
    let admin = async |call: Call<'_>| {
        let (s, b, _) = call.token(&c.owner).tenant(c.shop.tenant).send(&c.s).await;
        (s, b)
    };
    for from in ["/checkout", "/cs/checkout", "/%63heckout"] {
        let (status, body) = admin(Call::post(
            "/admin/v1/redirects",
            json!({ "from_path": from, "to_path": "/p/tee-cs" }),
        ))
        .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("reserved_from_path")),
            "{from}"
        );
    }
    let (status, r) = admin(Call::post(
        "/admin/v1/redirects",
        json!({ "from_path": "/kosik", "to_path": "/checkout" }),
    ))
    .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    let uri = format!("/admin/v1/redirects/{}", r["id"].as_str().unwrap());
    let (status, body) = admin(Call::put(
        &uri,
        json!({ "from_path": "/consent", "to_path": "/p/tee-cs" }),
    ))
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("reserved_from_path"))
    );

    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO redirects (tenant_id, from_path, to_path) VALUES ($1, '/review', '/p/tee-cs')",
    )
    .bind(c.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (status, _) = c.get("/storefront/v1/redirects/resolve?path=/review").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn storefront_token_rotation_keeps_a_grace_period(db: PgPool) {
    let c = setup(db).await;
    let (status, body, _) = Call::get("/admin/v1/storefront-token")
        .token(&c.owner)
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, body["token"].as_str()),
        (StatusCode::OK, Some(c.shop.token.as_str()))
    );
    let (status, body, _) = Call::post("/admin/v1/storefront-token/rotate", json!({}))
        .token(&c.owner)
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK);
    let new = body["token"].as_str().unwrap().to_owned();
    assert_ne!(new, c.shop.token);
    // Both work during the grace period.
    for t in [&new, &c.shop.token] {
        let (status, _, _) = Call::get("/storefront/v1/shop")
            .header("x-storefront-token", t.clone())
            .header("x-market", c.shop.cz.to_string())
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK);
    }
    // Resolve hands the edge the new one.
    let (_, resolved, _) = Call::get("/internal/v1/resolve?host=shop.localhost")
        .token(SERVICE_TOKEN)
        .send(&c.s)
        .await;
    assert_eq!(resolved["storefront_token"], new);
    // After the grace period the old one is dead.
    sqlx::query("UPDATE platform.storefront_tokens SET expires_at = now() WHERE token = $1")
        .bind(&c.shop.token)
        .execute(&c.runtime)
        .await
        .unwrap();
    let (status, _, _) = Call::get("/storefront/v1/shop")
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn artifacts_are_published_to_tenants_and_served_to_the_edge(db: PgPool) {
    let c = setup(db).await;
    let id = "0123456789abcdef0123456789abcdef";
    commerce::themes::register_artifact(
        &c.runtime,
        &c.s.storage,
        id,
        commerce::themes::ArtifactKind::Theme,
        Some(&json!({ "color": "#000" })),
        vec![
            ("manifest.json".into(), br#"{"id":"x"}"#.to_vec()),
            ("server/entry.mjs".into(), b"export default {}".to_vec()),
        ],
    )
    .await
    .unwrap();
    let changed = commerce::themes::publish_default(&c.runtime, "test", id)
        .await
        .unwrap();
    assert_eq!(changed.len(), 2);
    let (_, resolved, _) = Call::get("/internal/v1/resolve?host=shop-sk.localhost")
        .token(SERVICE_TOKEN)
        .send(&c.s)
        .await;
    assert_eq!(resolved["theme_artifact"], id);
    assert_eq!(resolved["market_id"], c.shop.sk.to_string());
    assert_eq!(resolved["default_locale"], "sk");
    assert_eq!(
        resolved["account_hostname"],
        format!(
            "sk--{}.accounts.localhost",
            resolved["tenant_slug"].as_str().unwrap()
        )
    );

    let uri = format!("/internal/v1/artifacts/{id}/server/entry.mjs");
    let (status, body, _) = Call::get(&uri).token(SERVICE_TOKEN).send_text(&c.s).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "export default {}")
    );
    let (status, _, _) = Call::get(&uri).send_text(&c.s).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for bad in [
        format!("/internal/v1/artifacts/{id}/server/../manifest.json"),
        format!("/internal/v1/artifacts/{id}/etc/passwd"),
        "/internal/v1/artifacts/ffffffffffffffffffffffffffffffff/manifest.json".to_owned(),
    ] {
        let (status, _, _) = Call::get(&bad).token(SERVICE_TOKEN).send_text(&c.s).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{bad}");
    }
    // The shop model exposes the active theme's tokens.
    let (_, shop) = c.get("/storefront/v1/shop").await;
    assert_eq!(shop["tokens"]["color"], "#000");
    // Re-publishing the same artifact changes nothing; a new tenant starts on it.
    assert!(
        commerce::themes::publish_default(&c.runtime, "test", id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn keyed_cart_mutations_run_once(db: PgPool) {
    let c = setup(db).await;
    let token = c.new_cart(c.shop.cz).await;
    let add = |key: &'static str, qty: i64| {
        sf(
            Call::post(
                "/storefront/v1/cart/lines",
                json!({ "variant_id": c.shop.variants[0], "quantity": qty }),
            ),
            &c.shop,
            c.shop.cz,
        )
        .header("x-cart-token", token.clone())
        .header("idempotency-key", key)
    };
    let (status, first, _) = add("add-1", 2).send(&c.s).await;
    assert_eq!(status, StatusCode::OK);
    let (status, again, res) = add("add-1", 2).send(&c.s).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res.headers()["idempotent-replayed"], "true");
    assert_eq!(again["item_count"], first["item_count"]);
    assert_eq!(again["item_count"], 2, "counted once");
    let (status, body, _) = add("add-1", 3).send(&c.s).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("idempotency_conflict"))
    );
    let (_, other, _) = add("add-2", 1).send(&c.s).await;
    assert_eq!(other["item_count"], 3);
    // Line and coupon errors are 422s: 404 is reserved for an unknown cart.
    let (status, body) = c
        .cart(
            Call::delete(&format!("/storefront/v1/cart/lines/{}", Uuid::now_v7())),
            c.shop.cz,
            &token,
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("unknown_line"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_handoff_redemptions_yield_one_capability(db: PgPool) {
    let c = setup(db).await;
    let token = c.new_cart(c.shop.cz).await;
    c.cart(
        Call::post(
            "/storefront/v1/cart/lines",
            json!({ "variant_id": c.shop.variants[0] }),
        ),
        c.shop.cz,
        &token,
    )
    .await;
    let (_, body) = c
        .cart(
            Call::post("/storefront/v1/cart/handoff", json!({})),
            c.shop.cz,
            &token,
        )
        .await;
    let h = body["token"].as_str().unwrap().to_owned();
    let redeem = || {
        sf(
            Call::post("/storefront/v1/checkout/handoff", json!({ "token": h })),
            &c.shop,
            c.shop.cz,
        )
        .send(&c.s)
    };
    let (a, b, d) = tokio::join!(redeem(), redeem(), redeem());
    let ok = [a.0, b.0, d.0]
        .iter()
        .filter(|s| **s == StatusCode::OK)
        .count();
    assert_eq!(ok, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn hreflang_lists_only_markets_that_sell_the_product(db: PgPool) {
    let c = setup(db).await;
    // An sk translation, so an SK URL would exist ...
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO product_translations (tenant_id, product_id, locale, name, slug)
         VALUES ($1, $2, 'sk', 'Tričko', 'tricko-sk')",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.product)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (_, page) = c.get("/storefront/v1/pages/product/tee-cs").await;
    let alts: Vec<&str> = page["seo"]["alternates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["locale"].as_str().unwrap())
        .collect();
    assert_eq!(alts, ["cs-CZ", "x-default", "sk-SK"]);
    // ... but once SK no longer sells it, no SK alternate and no SK sitemap entry.
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    for v in c.shop.variants {
        commerce::pricing::delete_price(&mut tx, "t", c.shop.eur, v)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let (_, page) = c.get("/storefront/v1/pages/product/tee-cs").await;
    let alts: Vec<&str> = page["seo"]["alternates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["locale"].as_str().unwrap())
        .collect();
    assert_eq!(alts, ["cs-CZ", "x-default"]);
    let (_, chunk, _) = sf(
        Call::get("/storefront/v1/files/sitemap-1.xml"),
        &c.shop,
        c.shop.cz,
    )
    .send_text(&c.s)
    .await;
    assert!(chunk.contains("/p/tee-cs"));
    assert!(!chunk.contains("tricko-sk"), "{chunk}");
    let (_, sk, _) = sf(
        Call::get("/storefront/v1/files/sitemap-1.xml"),
        &c.shop,
        c.shop.sk,
    )
    .send_text(&c.s)
    .await;
    assert!(!sk.contains("tricko-sk"), "{sk}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn page_model_has_account_url(db: PgPool) {
    let c = setup(db).await;
    let (status, shop) = c.get("/storefront/v1/shop").await;
    assert_eq!(status, StatusCode::OK, "{shop}");
    assert_eq!(shop["account_url"], "http://shop.accounts.localhost:8080");
    let (status, sk, _) = sf(Call::get("/storefront/v1/shop"), &c.shop, c.shop.sk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{sk}");
    assert_eq!(sk["account_url"], "http://sk--shop.accounts.localhost:8080");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_promises_about_returns_only_what_its_merchant_set(db: PgPool) {
    use commerce::content::LegalType;
    use commerce::content::legal::{self, InstallInput};

    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    legal::install(
        &mut tx,
        "boss",
        &InstallInput {
            locales: vec!["cs".into(), "sk".into(), "en".into()],
            types: vec![LegalType::Withdrawal],
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE pages SET status = 'published', published_at = now()")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let change = async |market: Uuid, body: Value| {
        let uri = format!("/admin/v1/markets/{market}");
        let (status, body, _) = Call::patch(&uri, body)
            .token(&c.owner)
            .tenant(c.shop.tenant)
            .send(&c.s)
            .await;
        (status.as_u16(), body)
    };
    let returns = async |days: Value, free: bool| {
        let body = json!({ "returns": { "days": days, "free": free } });
        change(c.shop.cz, body).await
    };
    let get = async |uri: &str, market: Uuid, locale: &str| {
        let (status, body, _) = sf(Call::get(uri), &c.shop, market)
            .header("x-locale", locale)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    };
    let line = async |market: Uuid, locale: &str| {
        let shop = get("/storefront/v1/shop", market, locale).await;
        shop["trust"]["returns"].as_str().unwrap().to_owned()
    };
    let first_block = async |market: Uuid, locale: &str, slug: &str| {
        let page = get(&format!("/storefront/v1/pages/cms/{slug}"), market, locale).await;
        assert!(
            page["seo"]["description"].as_str().unwrap().contains("14"),
            "{page}"
        );
        page["blocks"][0].clone()
    };
    let (cz, sk) = (c.shop.cz, c.shop.sk);
    let (status, market) = change(cz, json!({ "locales": ["cs", "sk", "en"] })).await;
    assert_eq!(status, 200, "{market}");
    assert_eq!(market["returns"], json!({ "days": null, "free": false }));

    let law = [
        ("cs", "Spotřebitelé mohou odstoupit do 14 dnů od převzetí"),
        ("sk", "Spotrebitelia môžu odstúpiť do 14 dní od prevzatia"),
        ("en", "Consumers can withdraw within 14 days of receipt"),
    ];
    for (locale, text) in law {
        assert_eq!(line(cz, locale).await, text);
        let home = get("/storefront/v1/pages/home", cz, locale).await;
        assert_eq!(home["seo"]["description"], "shop", "{locale}");
    }
    let heading = json!({ "type": "heading", "level": 2, "text": "Poučení o právu na odstoupení" });
    assert_eq!(
        first_block(cz, "cs", "odstoupeni-od-smlouvy").await,
        heading
    );

    for (days, free, texts) in [
        (
            30,
            true,
            [
                "Vrácení do 30 dnů zdarma",
                "Vrátenie do 30 dní zadarmo",
                "Free returns within 30 days",
            ],
        ),
        (
            60,
            false,
            [
                "Vrácení do 60 dnů",
                "Vrátenie do 60 dní",
                "Returns within 60 days",
            ],
        ),
    ] {
        let (status, market) = returns(json!(days), free).await;
        assert_eq!(status, 200, "{market}");
        assert_eq!(market["returns"], json!({ "days": days, "free": free }));
        for (locale, text) in ["cs", "sk", "en"].into_iter().zip(texts) {
            assert_eq!(line(cz, locale).await, text);
        }
        for (locale, slug, who_pays) in [
            (
                "cs",
                "odstoupeni-od-smlouvy",
                ["platí to místo níže uvedené věty", "nesete vy"],
            ),
            (
                "sk",
                "odstupenie-od-zmluvy",
                ["platí to namiesto nižšie uvedenej vety", "znášate vy"],
            ),
            (
                "en",
                "withdrawal",
                ["this replaces the sentence below", "In that case you bear"],
            ),
        ] {
            let html = first_block(cz, locale, slug).await["html"].to_string();
            assert!(html.contains(&days.to_string()), "{html}");
            assert!(html.contains(who_pays[usize::from(!free)]), "{html}");
        }
        assert_eq!(line(sk, "sk").await, law[1].1, "another market of the shop");
    }

    assert_eq!(returns(json!(14), false).await.0, 200);
    assert_eq!(line(cz, "cs").await, "Vrácení do 14 dnů");
    assert_eq!(
        first_block(cz, "cs", "odstoupeni-od-smlouvy").await,
        heading,
        "nothing beyond the law"
    );
    assert_eq!(change(cz, json!({ "name": "Česko" })).await.0, 200);
    assert_eq!(
        line(cz, "cs").await,
        "Vrácení do 14 dnů",
        "another field changed"
    );
    for (days, free) in [(json!(13), false), (json!(366), false), (Value::Null, true)] {
        let (status, refused) = returns(days, free).await;
        assert_eq!(
            (status, refused["code"].as_str()),
            (422, Some("invalid_returns"))
        );
    }
    assert_eq!(returns(Value::Null, false).await.0, 200);
    assert_eq!(line(cz, "cs").await, law[0].1);

    let subtitle = json!({ "cs": "Trička z merina." });
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO home_versions (tenant_id, number, sections, created_by)
         VALUES ($1, 1, $2, 'boss')",
    )
    .bind(c.shop.tenant)
    .bind(json!([{ "id": "hero", "type": "hero", "subtitle": subtitle }]))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let home = get("/storefront/v1/pages/home", cz, "cs").await;
    assert_eq!(home["seo"]["description"], "Trička z merina.");
}
