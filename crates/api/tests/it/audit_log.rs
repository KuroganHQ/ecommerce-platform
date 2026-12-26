use crate::common::*;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::Duration;
use testkit::storefront::Shop;
use uuid::Uuid;

struct Log {
    s: api::AppState,
    shop: Shop,
    _jwks: Jwks,
}

impl Log {
    async fn new(db: &PgPool, slug: &str) -> Self {
        let jwks = jwks_server(json!([jwk("a", X_A)])).await;
        let s = state(
            testkit::runtime_pool(db, 4).await,
            &jwks,
            Duration::from_secs(30),
        );
        let shop = testkit::storefront::shop(&s.db, slug).await;
        for (user, role) in [("anna", "owner"), ("petr", "admin"), ("clerk", "staff")] {
            testkit::staff(&s.db, shop.tenant, user, role).await;
        }
        Self {
            s,
            shop,
            _jwks: jwks,
        }
    }

    async fn write(&self, actor: &str, action: &str, entity: &str, id: Option<String>) {
        self.write_change(actor, action, entity, id, json!({}))
            .await;
    }

    async fn write_change(
        &self,
        actor: &str,
        action: &str,
        entity: &str,
        id: Option<String>,
        diff: Value,
    ) {
        let mut tx = platform::db::tenant_tx(&self.s.db, self.shop.tenant)
            .await
            .unwrap();
        commerce::audit::record(&mut tx, actor, action, entity, id.as_deref(), &diff)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn get(&self, user: &str, query: &str) -> (StatusCode, Value) {
        let (status, body, _) = Call::get(&format!("/admin/v1/audit-log?{query}"))
            .tenant(self.shop.tenant)
            .token(&sign(&claims(user)))
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn actions(&self, query: &str) -> Vec<String> {
        let (status, body) = self.get("anna", query).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_filters_by_person_and_by_area(db: PgPool) {
    let log = Log::new(&db, "log").await;
    for (actor, action, entity) in [
        ("anna", "campaign.create", "campaign"),
        ("petr", "review.replied", "review"),
        ("petr", "webhook.created", "webhook_subscription"),
        ("anna", "campaign.delete", "campaign"),
    ] {
        log.write(actor, action, entity, None).await;
    }

    assert_eq!(
        log.actions("actor=petr").await,
        ["webhook.created", "review.replied"]
    );
    assert_eq!(
        log.actions("area=marketing").await,
        ["campaign.delete", "review.replied", "campaign.create"]
    );
    assert_eq!(
        log.actions("area=marketing&actor=petr").await,
        ["review.replied"]
    );

    let (_, first) = log.get("anna", "area=marketing&limit=2").await;
    let cursor = first["next_cursor"].as_str().unwrap();
    assert_eq!(
        log.actions(&format!("area=marketing&limit=2&cursor={cursor}"))
            .await,
        ["campaign.create"]
    );

    let (status, body) = log.get("anna", "area=nonsense").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_query");
    let (status, body) = log.get("clerk", "actor=petr").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "insufficient_role");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_names_people_and_records_of_its_own_shop_only(db: PgPool) {
    let log = Log::new(&db, "log").await;
    let other = Log::new(&db, "other").await;
    let order = testkit::storefront::raw_order(
        &log.s.db,
        &log.shop,
        log.shop.cz,
        "CZK",
        100,
        1,
        "confirmed",
    )
    .await;
    let foreign = other.shop.product;
    let id = |id: Uuid| Some(id.to_string());
    log.write("petr", "order.cancelled", "order", id(order))
        .await;
    log.write("petr", "product.updated", "product", id(log.shop.product))
        .await;
    log.write(
        "gone",
        "inventory.adjusted",
        "variant",
        id(log.shop.variants[0]),
    )
    .await;
    log.write("anna", "product.updated", "product", id(foreign))
        .await;
    log.write(
        "anna",
        "domain.added",
        "domain",
        Some("shop.example".into()),
    )
    .await;

    let (_, body) = log.get("anna", "limit=5").await;
    let [domain, foreign, variant, product, order] = body["items"].as_array().unwrap().as_slice()
    else {
        panic!("{body}");
    };
    assert_eq!(order["actor_email"], "petr@example.test");
    assert_eq!(order["record"]["label"], "1");
    assert_eq!(product["record"]["label"], "Product TEE");
    assert_eq!(variant["actor_email"], Value::Null);
    assert_eq!(
        variant["record"]["product_id"],
        log.shop.product.to_string()
    );
    assert!(
        variant["record"]["label"]
            .as_str()
            .unwrap()
            .starts_with("Product TEE · ")
    );
    assert_eq!(foreign["record"], Value::Null);
    assert_eq!(domain["record"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_names_pages_and_offers_everyone_who_has_entries(db: PgPool) {
    let log = Log::new(&db, "log").await;
    let other = Log::new(&db, "other").await;
    let mut tx = platform::db::tenant_tx(&log.s.db, log.shop.tenant)
        .await
        .unwrap();
    let page: Uuid = sqlx::query_scalar(
        "WITH p AS (INSERT INTO pages (tenant_id, kind) VALUES ($1, 'blog_post') RETURNING id)
         INSERT INTO page_translations (tenant_id, page_id, locale, title, slug)
         SELECT $1, id, 'cs', 'Jak vybrat mikinu', 'jak-vybrat-mikinu' FROM p RETURNING page_id",
    )
    .bind(log.shop.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    log.write("petr", "page.updated", "page", Some(page.to_string()))
        .await;
    log.write("gone", "sale.created", "sale", None).await;
    other.write("stranger", "sale.created", "sale", None).await;

    let (_, body) = log.get("anna", "limit=2").await;
    assert_eq!(body["items"][1]["record"]["label"], "Jak vybrat mikinu");
    assert_eq!(body["items"][1]["record"]["page_kind"], "blog_post");
    assert_eq!(body["items"][0]["record"], Value::Null);
    assert_eq!(body["people"], Value::Null, "only when asked");

    let (_, body) = log.get("anna", "with_people=true&actor=petr").await;
    let people: Vec<(&str, Option<&str>)> = body["people"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["actor"] != testkit::catalog::ACTOR)
        .map(|p| (p["actor"].as_str().unwrap(), p["actor_email"].as_str()))
        .collect();
    assert_eq!(
        people,
        [("petr", Some("petr@example.test")), ("gone", None)]
    );
    assert!(body["people"][0]["last_at"].is_string());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_finds_entries_by_order_number_name_and_changed_text(db: PgPool) {
    let log = Log::new(&db, "log").await;
    let other = Log::new(&db, "other").await;
    let order = testkit::storefront::raw_order(
        &log.s.db,
        &log.shop,
        log.shop.cz,
        "CZK",
        100,
        1,
        "confirmed",
    )
    .await;
    let mut tx = platform::db::tenant_tx(&log.s.db, log.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET number = 100171 WHERE id = $1")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let id = |id: Uuid| Some(id.to_string());
    log.write("petr", "order.cancelled", "order", id(order))
        .await;
    log.write(
        "petr",
        "inventory.adjusted",
        "variant",
        id(log.shop.variants[0]),
    )
    .await;
    log.write_change(
        "anna",
        "coupon.deleted",
        "coupon",
        id(Uuid::nil()),
        json!({ "before": { "code": "ZIMA_10%", "asset_id": "01a2a5ea-0000-7000-8000-000000100171" } }),
    )
    .await;
    log.write(
        "anna",
        "email_suppression.add",
        "email_suppression",
        Some("jana@example.test".into()),
    )
    .await;
    other
        .write_change(
            "anna",
            "coupon.created",
            "coupon",
            None,
            json!({ "after": { "code": "ZIMA_10%" } }),
        )
        .await;

    assert_eq!(log.actions("q=100171").await, ["order.cancelled"]);
    assert_eq!(
        log.actions("q=product%20tee&actor=petr").await,
        ["inventory.adjusted"]
    );
    assert_eq!(log.actions("q=zima_10%25").await, ["coupon.deleted"]);
    assert_eq!(
        log.actions("q=jana@example").await,
        ["email_suppression.add"]
    );
    assert!(log.actions("q=code").await.is_empty(), "keys are not text");
    assert!(
        log.actions("q=zimax10").await.is_empty(),
        "wildcards match literally"
    );
    assert_eq!(
        log.actions("q=zima&actor=petr").await,
        Vec::<String>::new(),
        "the filters add up"
    );
    let (status, body) = log.get("anna", &format!("q={}", "x".repeat(101))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_query");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_filters_by_time(db: PgPool) {
    let log = Log::new(&db, "log").await;
    let mut tx = platform::db::tenant_tx(&log.s.db, log.shop.tenant)
        .await
        .unwrap();
    for (action, at) in [
        ("sale.created", "2026-12-01T22:59:59Z"),
        ("sale.updated", "2026-12-01T23:00:00Z"),
        ("sale.deleted", "2026-12-02T23:00:00Z"),
    ] {
        sqlx::query(
            "INSERT INTO audit_log (tenant_id, actor, action, entity, at)
             VALUES ($1, 'anna', $2, 'sale', $3::timestamptz)",
        )
        .bind(log.shop.tenant)
        .bind(action)
        .bind(at)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();

    let day = "from=2026-12-01T23:00:00Z&to=2026-12-02T23:00:00Z";
    assert_eq!(log.actions(day).await, ["sale.updated"]);
    assert_eq!(
        log.actions("area=discounts&to=2026-12-02T23:00:00Z")
            .await
            .len(),
        2
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_sku_finds_its_variant_and_a_name_finds_all_of_them(db: PgPool) {
    let log = Log::new(&db, "log").await;
    let mut tx = platform::db::tenant_tx(&log.s.db, log.shop.tenant)
        .await
        .unwrap();
    for sku in ["LN-1-S", "LN-1-SM"] {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO variants (tenant_id, product_id, sku, position, option_values)
             VALUES ($1, $2, $3, 90, jsonb_build_object('size', $3::text)) RETURNING id",
        )
        .bind(log.shop.tenant)
        .bind(log.shop.product)
        .bind(sku)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        commerce::audit::record(
            &mut tx,
            "petr",
            "inventory.adjusted",
            "variant",
            Some(&id.to_string()),
            &json!({ "note": sku.to_lowercase().replace('-', " ") }),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let notes = async |q: &str| {
        let (status, body) = log.get("anna", &format!("actor=petr&q={q}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["diff"]["note"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    assert_eq!(notes("ln-1-s").await, ["ln 1 s"], "the exact SKU");
    assert_eq!(notes("LN-1-SM").await, ["ln 1 sm"]);
    assert_eq!(notes("LN-1").await, ["ln 1 sm", "ln 1 s"], "a part of it");
    assert_eq!(notes("product%20tee").await, ["ln 1 sm", "ln 1 s"]);
}
