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
        let mut tx = platform::db::tenant_tx(&self.s.db, self.shop.tenant)
            .await
            .unwrap();
        commerce::audit::record(&mut tx, actor, action, entity, id.as_deref(), &json!({}))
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
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
