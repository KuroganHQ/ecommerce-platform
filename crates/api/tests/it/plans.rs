use std::time::Duration;

use crate::common::*;
use axum::http::StatusCode;
use commerce::plans::{PLANS, PlanLimits};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::catalog::{fill, product_input};
use uuid::Uuid;

const LAUNCH: PlanLimits = PLANS[0].limits;

async fn leave_room(c: &Ctx, places: i64) {
    fill(&c.s.db, c.tenant, (LAUNCH.products - places) as i32).await;
}

struct Ctx {
    s: api::AppState,
    tenant: Uuid,
    owner: String,
    _jwks: Jwks,
}

async fn setup(db: &PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(db, 6).await;
    let s = state(runtime, &jwks, Duration::from_secs(30));
    let (tenant, _) = testkit::tenant(&s.db, "limited").await;
    testkit::subscribed(&s.db, tenant, "launch").await;
    testkit::staff(&s.db, tenant, "owner", "owner").await;
    Ctx {
        s,
        tenant,
        owner: sign(&claims("owner")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.owner).tenant(self.tenant);
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn active(&self) -> i64 {
        let mut tx = tenant_tx(&self.s.db, self.tenant).await.unwrap();
        sqlx::query_scalar("SELECT count(*) FROM products WHERE status = 'active'")
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }

    async fn create(&self, sku: &str, status: &str) -> (StatusCode, Value) {
        self.call(Call::post("/admin/v1/products", document(sku, status)))
            .await
    }
}

fn document(sku: &str, status: &str) -> Value {
    let mut input = serde_json::to_value(product_input(sku, 1)).unwrap();
    input["status"] = json!(status);
    input
}

fn refusal(what: &str, used: i64, allowed: i64, plan: &str) -> Value {
    json!({ "what": what, "used": used, "allowed": allowed, "needed": 1, "plan": plan })
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_one_more_active_product_is_refused(db: PgPool) {
    let c = setup(&db).await;
    leave_room(&c, 1).await;
    let (status, draft) = c.create("draft", "draft").await;
    assert_eq!(status, StatusCode::CREATED, "{draft}");
    let (status, last) = c.create("last", "active").await;
    assert_eq!(status, StatusCode::CREATED, "{last}");

    let (status, body) = c.create("over", "active").await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["code"], "plan_limit_reached");
    assert_eq!(
        body["plan"],
        refusal("products", LAUNCH.products, LAUNCH.products, "grow")
    );

    let one = |id: &Value| format!("/admin/v1/products/{}", id.as_str().unwrap());
    let (status, body) = c
        .call(Call::put(&one(&draft["id"]), document("draft-1", "active")))
        .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "a draft: {body}");
    let (status, body) = c.create("another-draft", "draft").await;
    assert_eq!(status, StatusCode::CREATED, "drafts are free: {body}");
    let (status, body) = c
        .call(Call::put(&one(&last["id"]), document("last-1", "active")))
        .await;
    assert_eq!(status, StatusCode::OK, "what is published: {body}");
    let (status, _) = c
        .call(Call::put(&one(&last["id"]), document("last-2", "archived")))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = c
        .call(Call::put(&one(&draft["id"]), document("draft-1", "active")))
        .await;
    assert_eq!(status, StatusCode::OK, "room again: {body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_smaller_plan_takes_nothing_away(db: PgPool) {
    let c = setup(&db).await;
    let (_, product) = c.create("kept", "active").await;
    leave_room(&c, -200).await;
    let path = format!("/admin/v1/products/{}", product["id"].as_str().unwrap());
    let (status, body) = c.call(Call::put(&path, document("kept-1", "active"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.active().await, LAUNCH.products + 201);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_people_cannot_take_the_last_place(db: PgPool) {
    let c = setup(&db).await;
    leave_room(&c, 1).await;
    let create = async |sku| c.create(sku, "active").await.0;
    let answers = tokio::join!(create("a"), create("b"), create("c"), create("d"));
    let answers: [StatusCode; 4] = answers.into();
    let created = answers.iter().filter(|s| **s == StatusCode::CREATED);
    assert_eq!(created.count(), 1, "{answers:?}");
    assert_eq!(c.active().await, LAUNCH.products);
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishing_many_says_which_ones_did_not_fit(db: PgPool) {
    let c = setup(&db).await;
    leave_room(&c, 2).await;
    let mut ids = Vec::new();
    for sku in ["a", "b", "c"] {
        ids.push(c.create(sku, "draft").await.1["id"].clone());
    }
    let body = json!({ "ids": ids, "status": "active" });
    let (status, body) = c.call(Call::post("/admin/v1/products/status", body)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["error"], Value::Null);
    assert_eq!(body["items"][1]["error"], Value::Null);
    let error = &body["items"][2]["error"];
    assert_eq!(error["code"], "plan_limit_reached");
    assert_eq!(
        error["plan"],
        refusal("products", LAUNCH.products, LAUNCH.products, "grow")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_api_key_gets_the_same_answer(db: PgPool) {
    let c = setup(&db).await;
    leave_room(&c, 0).await;
    let body = json!({ "name": "ERP", "scopes": ["products:write"] });
    let (status, key) = c.call(Call::post("/admin/v1/api-keys", body)).await;
    assert_eq!(status, StatusCode::CREATED, "{key}");
    let (status, body, _) = Call::post("/admin/v1/products", document("erp", "active"))
        .token(key["key"].as_str().unwrap())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(
        body["plan"],
        refusal("products", LAUNCH.products, LAUNCH.products, "grow")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn people_count_with_the_owner_and_those_invited(db: PgPool) {
    let c = setup(&db).await;
    let invite = |email: &str| {
        let body = json!({ "email": email, "role": "staff" });
        c.call(Call::post("/admin/v1/staff/invitations", body))
    };
    for n in 2..=LAUNCH.staff {
        let (status, body) = invite(&format!("person{n}@example.test")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = invite("late@example.test").await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(
        body["plan"],
        refusal("staff", LAUNCH.staff, LAUNCH.staff, "grow")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_market_more_than_the_plan_is_refused(db: PgPool) {
    let c = setup(&db).await;
    let create = |code: &str, country: &str| {
        let body = json!({
            "code": code, "name": code, "country_codes": [country], "currency": "EUR",
            "default_locale": "sk", "locales": ["sk"],
        });
        c.call(Call::post("/admin/v1/markets", body))
    };
    for country in ["SK", "DE", "HU", "PL"]
        .iter()
        .take(LAUNCH.markets as usize - 1)
    {
        let (status, body) = create(&country.to_lowercase(), country).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = create("at", "AT").await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(
        body["plan"],
        refusal("markets", LAUNCH.markets, LAUNCH.markets, "grow")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_ai_allowance_comes_from_the_plan(db: PgPool) {
    let c = setup(&db).await;
    let quota = async || {
        let (status, body) = c.call(Call::get("/admin/v1/ai/usage")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["tokens_quota"].as_i64().unwrap()
    };
    sqlx::query("UPDATE platform.tenants SET ai_monthly_tokens = 7 WHERE id = $1")
        .bind(c.tenant)
        .execute(&c.s.db)
        .await
        .unwrap();
    assert_eq!(quota().await, 2_000_000, "an override is not for plans");
    testkit::subscribed(&c.s.db, c.tenant, "scale").await;
    assert_eq!(quota().await, 20_000_000);
    sqlx::query(
        "UPDATE platform.tenants SET plan = 'standard', trial_ends_at = NULL WHERE id = $1",
    )
    .bind(c.tenant)
    .execute(&c.s.db)
    .await
    .unwrap();
    assert_eq!(quota().await, 7);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_of_the_platform_has_no_limit(db: PgPool) {
    let c = setup(&db).await;
    sqlx::query(
        "UPDATE platform.tenants SET plan = 'standard', trial_ends_at = NULL WHERE id = $1",
    )
    .bind(c.tenant)
    .execute(&c.s.db)
    .await
    .unwrap();
    fill(&c.s.db, c.tenant, 600).await;
    let (status, body) = c.create("more", "active").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, plan) = c.call(Call::get("/admin/v1/plan")).await;
    assert_eq!(
        plan,
        json!({ "shop": { "state": "managed" }, "limits": null })
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn everybody_on_the_staff_sees_how_the_shop_stands(db: PgPool) {
    let c = setup(&db).await;
    testkit::staff(&c.s.db, c.tenant, "clerk", "staff").await;
    let (status, plan, _) = Call::get("/admin/v1/plan")
        .tenant(c.tenant)
        .token(&sign(&claims("clerk")))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["shop"],
        json!({ "state": "subscribed", "plan": "launch" })
    );
    assert_eq!(plan["limits"]["experiments"], json!(LAUNCH.experiments));

    let (other, _) = testkit::tenant(&c.s.db, "other").await;
    let (status, _, _) = Call::get("/admin/v1/plan")
        .tenant(other)
        .token(&sign(&claims("clerk")))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another shop");
}
