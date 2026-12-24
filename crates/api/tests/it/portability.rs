//! Data portability through the router (WP13b): roles, fresh sign-in for downloads and
//! privacy requests (A9), the import lifecycle, exports and GDPR access/erasure.

use std::time::Duration;

use axum::http::StatusCode;
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use serde_json::json;
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    runtime: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "port").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        runtime,
        _jwks: jwks,
    }
}

fn stale(user: &str) -> String {
    let mut c = claims(user);
    c["auth_time"] = json!(now() - 3600);
    sign(&c)
}

#[sqlx::test(migrations = "../../migrations")]
async fn csv_import_lifecycle_through_the_api(db: PgPool) {
    let c = setup(db).await;
    let (boss, clerk) = (sign(&claims("boss")), sign(&claims("clerk")));
    let csv =
        "order_number;placed_at;e-mail;currency;total\nA-1;2024-01-02;a@example.com;CZK;10,50\n";
    let body = json!({
        "kind": "orders", "market_id": c.shop.cz, "upload_size": csv.len(),
        "mapping": { "email": "e-mail" }
    });
    let (status, _, _) = Call::post("/admin/v1/data-imports", body.clone())
        .tenant(c.shop.tenant)
        .token(&clerk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, err, _) = Call::post(
        "/admin/v1/data-imports",
        json!({"kind": "orders", "market_id": c.shop.cz, "upload_size": 21 * 1024 * 1024}),
    )
    .tenant(c.shop.tenant)
    .token(&boss)
    .send(&c.s)
    .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("file_too_large"))
    );
    let (status, created, _) = Call::post("/admin/v1/data-imports", body)
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["upload"]["headers"]["content-type"], "text/csv");
    let id: Uuid = created["import"]["id"].as_str().unwrap().parse().unwrap();
    let key = Path::from(format!("data-import-uploads/{}/{id}.csv", c.shop.tenant));
    c.s.storage
        .private
        .put(&key, PutPayload::from(csv.as_bytes().to_vec()))
        .await
        .unwrap();

    let uri = format!("/admin/v1/data-imports/{id}/analyze");
    let (status, err, _) = Call::post(&uri, json!({"mapping": {"password": "x"}}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_mapping"))
    );
    let (status, _, _) = Call::post(&uri, json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    commerce::portability::imports::run_step(
        &c.runtime,
        &c.s.storage,
        c.shop.tenant,
        id,
        "analyze",
    )
    .await
    .unwrap();
    let get = format!("/admin/v1/data-imports/{id}");
    let (_, run, _) = Call::get(&get)
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(run["status"], "analyzed", "{run}");
    assert_eq!(run["report"]["records"], 1);

    let (status, _, _) = Call::post(&format!("/admin/v1/data-imports/{id}/apply"), json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    commerce::portability::imports::run_step(&c.runtime, &c.s.storage, c.shop.tenant, id, "apply")
        .await
        .unwrap();
    let (_, run, _) = Call::get(&get)
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(run["status"], "applied", "{run}");

    // Staff may read the archive.
    let (status, page, _) = Call::get("/admin/v1/archived-orders?q=A-1")
        .tenant(c.shop.tenant)
        .token(&clerk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["total_minor"], 1050);
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE archived_orders SET name = 'Jana Nováková'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for (q, found) in [("nov%C3%A1k", 1), ("A-1", 1), ("A-", 0)] {
        let (_, page, _) = Call::get(&format!("/admin/v1/archived-orders?q={q}"))
            .tenant(c.shop.tenant)
            .token(&clerk)
            .send(&c.s)
            .await;
        assert_eq!(page["items"].as_array().unwrap().len(), found, "q={q}");
    }
    let (status, list, _) = Call::get("/admin/v1/data-imports")
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, list["items"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn exports_and_privacy_requests_need_a_fresh_sign_in(db: PgPool) {
    let c = setup(db).await;
    let (boss, clerk) = (sign(&claims("boss")), sign(&claims("clerk")));
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("INSERT INTO customers (tenant_id, email, name, locale) VALUES ($1, 'anna@example.com', 'Anna', 'cs')")
        .bind(c.shop.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Export: admin only, one at a time, download needs a fresh sign-in.
    let (status, _, _) = Call::post("/admin/v1/data-exports", json!({}))
        .tenant(c.shop.tenant)
        .token(&clerk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, err, _) = Call::post("/admin/v1/data-exports", json!({}))
        .tenant(c.shop.tenant)
        .token(&stale("boss"))
        .send(&c.s)
        .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("reauth_required"))
    );
    let (status, e, _) = Call::post("/admin/v1/data-exports", json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, err, _) = Call::post("/admin/v1/data-exports", json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::CONFLICT, Some("export_busy"))
    );
    let id: Uuid = e["id"].as_str().unwrap().parse().unwrap();
    let download = format!("/admin/v1/data-exports/{id}/download");
    let (status, _, _) = Call::post(&download, json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not ready yet");
    commerce::portability::export::run(&c.runtime, &c.s.storage, c.shop.tenant, id)
        .await
        .unwrap();
    let (status, err, _) = Call::post(&download, json!({}))
        .tenant(c.shop.tenant)
        .token(&stale("boss"))
        .send(&c.s)
        .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("reauth_required"))
    );
    let (status, link, _) = Call::post(&download, json!({}))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        link["url"]
            .as_str()
            .unwrap()
            .contains(&format!("exports/{}/{id}.zip", c.shop.tenant))
    );

    // Access: fresh sign-in, a JSON attachment.
    let (status, _, _) = Call::post(
        "/admin/v1/privacy/access",
        json!({"email": "anna@example.com"}),
    )
    .tenant(c.shop.tenant)
    .token(&stale("boss"))
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, doc, res) = Call::post(
        "/admin/v1/privacy/access",
        json!({"email": "Anna@example.com"}),
    )
    .tenant(c.shop.tenant)
    .token(&boss)
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["customer"]["name"], "Anna");
    assert!(
        res.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );

    // Erasure: staff cannot; the confirmation must match; then it is gone.
    let body = json!({"email": "anna@example.com", "confirm_email": "anna@example.com"});
    let (status, _, _) = Call::post("/admin/v1/privacy/erasure", body.clone())
        .tenant(c.shop.tenant)
        .token(&clerk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, err, _) = Call::post(
        "/admin/v1/privacy/erasure",
        json!({"email": "anna@example.com", "confirm_email": "x@example.com"}),
    )
    .tenant(c.shop.tenant)
    .token(&boss)
    .send(&c.s)
    .await;
    assert_eq!(
        (status, err["code"].as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("confirmation_mismatch")
        )
    );
    let (status, report, _) = Call::post("/admin/v1/privacy/erasure", body)
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert!(report["customer_id"].is_string());
    let (_, doc, _) = Call::post(
        "/admin/v1/privacy/access",
        json!({"email": "anna@example.com"}),
    )
    .tenant(c.shop.tenant)
    .token(&boss)
    .send(&c.s)
    .await;
    assert!(doc["customer"].is_null());
}

/// Uploads `csv` as a product import, runs the dry run and, when asked, applies it.
async fn import_products(c: &Ctx, token: &str, csv: &str, apply: bool) -> serde_json::Value {
    let (status, created, _) = Call::post(
        "/admin/v1/data-imports",
        json!({"kind": "products", "market_id": c.shop.cz, "upload_size": csv.len()}),
    )
    .tenant(c.shop.tenant)
    .token(token)
    .send(&c.s)
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id: Uuid = created["import"]["id"].as_str().unwrap().parse().unwrap();
    let key = Path::from(format!("data-import-uploads/{}/{id}.csv", c.shop.tenant));
    c.s.storage
        .private
        .put(&key, PutPayload::from(csv.as_bytes().to_vec()))
        .await
        .unwrap();
    for step in if apply {
        &["analyze", "apply"][..]
    } else {
        &["analyze"]
    } {
        let (status, body, _) =
            Call::post(&format!("/admin/v1/data-imports/{id}/{step}"), json!({}))
                .tenant(c.shop.tenant)
                .token(token)
                .send(&c.s)
                .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        commerce::portability::imports::run_step(&c.runtime, &c.s.storage, c.shop.tenant, id, step)
            .await
            .unwrap();
    }
    let (_, run, _) = Call::get(&format!("/admin/v1/data-imports/{id}"))
        .tenant(c.shop.tenant)
        .token(token)
        .send(&c.s)
        .await;
    run
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_file_goes_out_and_comes_back_with_new_prices_and_stock(db: PgPool) {
    let c = setup(db).await;
    let (boss, clerk) = (sign(&claims("boss")), sign(&claims("clerk")));
    let export = "/admin/v1/products/export?format=semicolon";
    let (status, csv, res) = Call::get(export)
        .tenant(c.shop.tenant)
        .token(&boss)
        .send_text(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{csv}");
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    let (status, _, _) = Call::get(export)
        .tenant(c.shop.tenant)
        .token(&clerk)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(csv.contains(";129,00;5,20;10;10"), "{csv}");

    // The merchant's edit in the spreadsheet, and one piece sold in the meantime.
    let edited = csv.replace(";129,00;5,20;10;10", ";139,00;5,50;15;10");
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let sale = commerce::inventory::MovementRef {
        ref_type: "order",
        ref_id: "sold-in-between",
    };
    let sold = c.shop.variants[0];
    commerce::inventory::reserve(&mut tx, &sale, sold, 1)
        .await
        .unwrap();
    commerce::inventory::commit(&mut tx, &sale, sold, 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let run = import_products(&c, &boss, &edited, true).await;
    assert_eq!(run["status"], "applied", "{run}");
    assert_eq!(run["progress"]["updated"], 1, "{run}");
    let (_, prices, _) = Call::get(&format!("/admin/v1/price-lists/{}/prices", c.shop.czk))
        .tenant(c.shop.tenant)
        .token(&boss)
        .send(&c.s)
        .await;
    let price = |id: Uuid| {
        prices["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["variant_id"] == json!(id))
            .unwrap()["amount_minor"]
            .clone()
    };
    assert_eq!(price(sold), 13_900);
    assert_eq!(price(c.shop.variants[1]), 14_900);
    let on_hand = async || {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        commerce::inventory::get(&mut tx, sold)
            .await
            .unwrap()
            .on_hand
    };
    assert_eq!(on_hand().await, 14, "nine left, five more counted in");

    let again = import_products(&c, &boss, &edited, true).await;
    assert_eq!(again["report"]["records"], 0, "{again}");
    assert_eq!(on_hand().await, 14, "the same file again changes nothing");
}
