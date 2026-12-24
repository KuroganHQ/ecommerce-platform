use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::{Shop, raw_order, shop};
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
    let shop = shop(&runtime, "flows").await;
    for (user, role) in [("boss", "owner"), ("deputy", "admin"), ("clerk", "staff")] {
        testkit::staff(&runtime, shop.tenant, user, role).await;
    }
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        runtime,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn send(&self, user: &str, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&sign(&claims(user)))
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn run(&self, kind: &str, source: &str, source_id: Uuid) -> Uuid {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO flow_runs (tenant_id, definition_id, source_kind, source_id, due_at)
             SELECT $1, id, $3, $4, now() + interval '1 day' FROM flow_definitions WHERE kind = $2
             RETURNING id",
        )
        .bind(self.shop.tenant)
        .bind(kind)
        .bind(source)
        .bind(source_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_admins_see_the_addresses_automated_emails_go_to(db: PgPool) {
    let c = setup(db).await;
    let (status, _) = c.send("boss", Call::get("/admin/v1/flows")).await;
    assert_eq!(status, StatusCode::OK);
    let order = raw_order(&c.runtime, &c.shop, c.shop.cz, "CZK", 100, 1, "delivered").await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let customer: Uuid = sqlx::query_scalar(
        "INSERT INTO customers (tenant_id, email, name, locale)
         VALUES ($1, 'jana@example.test', 'Jana Nováková', 'cs') RETURNING id",
    )
    .bind(c.shop.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE orders SET customer_id = $1, email = 'jana@example.test' WHERE id = $2")
        .bind(customer)
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO shipments (tenant_id, order_id, carrier, status, delivered_at, created_by)
         VALUES ($1, $2, 'personal_pickup', 'delivered', '2026-12-01T10:00:00Z', 't')",
    )
    .bind(c.shop.tenant)
    .bind(order)
    .execute(&mut *tx)
    .await
    .unwrap();
    let watch: Uuid = sqlx::query_scalar(
        "INSERT INTO flow_watches (tenant_id, market_id, variant_id, kind, email, locale, unsubscribe_hash)
         VALUES ($1, $2, $3, 'back_in_stock', 'visitor@example.test', 'cs', $4) RETURNING id",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.cz)
    .bind(c.shop.variants[0])
    .bind(vec![1_u8; 32])
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let alert = c.run("watchdog", "watch", watch).await.to_string();
    let invite = c.run("review_invite", "order", order).await.to_string();

    for (user, visitor, buyer) in [
        (
            "boss",
            json!("visitor@example.test"),
            json!("jana@example.test"),
        ),
        (
            "deputy",
            json!("visitor@example.test"),
            json!("jana@example.test"),
        ),
        ("clerk", Value::Null, Value::Null),
    ] {
        let (status, list) = c.send(user, Call::get("/admin/v1/flows/runs")).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let listed = |id: &str| {
            let items = list["items"].as_array().unwrap();
            items.iter().find(|r| r["id"] == id).unwrap().clone()
        };
        let mut shown = Vec::new();
        for id in [&alert, &invite] {
            let uri = format!("/admin/v1/flows/runs/{id}");
            let (status, detail) = c.send(user, Call::get(&uri)).await;
            assert_eq!(status, StatusCode::OK, "{detail}");
            assert_eq!(
                detail["run"],
                listed(id),
                "{user}: both endpoints say the same"
            );
            shown.push(detail["run"].clone());
        }
        assert_eq!(shown[0]["email"], visitor, "{user}");
        assert_eq!(shown[0]["customer_id"], Value::Null, "{user}");
        assert_eq!(shown[1]["email"], buyer, "{user}");
        assert_eq!(shown[1]["customer_id"], customer.to_string(), "{user}");
        assert_eq!(shown[1]["customer_name"], "Jana Nováková", "{user}");
        assert_eq!(shown[1]["source_at"], "2026-12-01T10:00:00Z", "{user}");
        if user == "clerk" {
            assert!(!list.to_string().contains("example.test"), "{list}");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_names_the_emails_it_sent_and_why_one_failed(db: PgPool) {
    let c = setup(db).await;
    c.send("boss", Call::get("/admin/v1/flows")).await;
    let order = raw_order(&c.runtime, &c.shop, c.shop.cz, "CZK", 100, 1, "delivered").await;
    let run = c.run("review_invite", "order", order).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let message: Uuid = sqlx::query_scalar(
        "INSERT INTO email_messages (tenant_id, stream, template, idempotency_key, to_email,
                                     locale, subject, status, last_error, attempts)
         VALUES ($1, 'marketing', 'abandoned_cart', 'k', 'jana@example.test', 'cs',
                 'Jano, čeká na vás košík', 'failed', '550 no such user', 3) RETURNING id",
    )
    .bind(c.shop.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO flow_steps (tenant_id, run_id, step_number, status, message_id)
         VALUES ($1, $2, 0, 'sent', $3)",
    )
    .bind(c.shop.tenant)
    .bind(run)
    .bind(message)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let uri = format!("/admin/v1/flows/runs/{run}");
    let (_, boss) = c.send("boss", Call::get(&uri)).await;
    let step = &boss["steps"][0];
    assert_eq!(step["message_id"], message.to_string());
    assert_eq!(
        step["email_status"], "failed",
        "the step was carried out, the email was not"
    );
    assert_eq!(step["subject"], "Jano, čeká na vás košík");
    assert_eq!(step["email_error"], "550 no such user");
    assert_eq!(step["email_attempts"], 3);
    let (_, clerk) = c.send("clerk", Call::get(&uri)).await;
    let step = &clerk["steps"][0];
    assert_eq!(step["email_status"], "failed");
    assert_eq!(
        (&step["subject"], &step["email_error"]),
        (&Value::Null, &Value::Null),
        "like the log of sent emails"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_flow_change_leaves_alone_what_it_does_not_name(db: PgPool) {
    let c = setup(db).await;
    let uri = "/admin/v1/flows/abandoned_cart";
    let two = json!({ "delays_hours": [2, 48], "coupon_percent": 10 });
    let (status, body) = c
        .send("boss", Call::put(uri, json!({ "enabled": false })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    assert_eq!(body["config"]["delays_hours"], json!([1, 24, 72]));
    let (status, body) = c
        .send("boss", Call::put(uri, json!({ "config": two })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["enabled"], false,
        "changing the times does not switch it on"
    );
    assert_eq!(body["config"], two);
    let (_, body) = c
        .send(
            "boss",
            Call::put(uri, json!({ "enabled": true, "config": two })),
        )
        .await;
    assert_eq!((&body["enabled"], &body["config"]), (&json!(true), &two));
    let (status, _) = c
        .send("clerk", Call::put(uri, json!({ "enabled": false })))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
