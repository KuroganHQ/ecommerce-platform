use std::sync::Arc;
use std::time::Duration;

use crate::common::*;
use axum::http::StatusCode;
use chrono::Utc;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn setup(db: &PgPool) -> (api::AppState, Jwks) {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let s = state(
        testkit::runtime_pool(db, 4).await,
        &jwks,
        Duration::from_secs(30),
    );
    (s, jwks)
}

fn off(s: &api::AppState) -> api::AppState {
    api::AppState {
        self_signup: None,
        billing: None,
        ..s.clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn signup_routes_are_404_unless_enabled(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let (status, body, _) = Call::get("/signup").send(&s).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["trial_days"], 30);
    let plans: Vec<_> = body["plans"].as_array().unwrap().iter().collect();
    let names: Vec<_> = plans.iter().map(|p| p["plan"].as_str().unwrap()).collect();
    assert_eq!(names, ["launch", "grow", "scale"]);
    assert_eq!(plans[0]["czk"], json!({ "month": 59_000, "year": 590_000 }));
    assert_eq!(body["shop_domain"], "localhost");
    let countries = body["countries"].as_array().unwrap();
    let country = |code: &str| countries.iter().find(|c| c["country"] == code);
    assert_eq!(countries.len(), 27);
    assert_eq!(
        country("PL"),
        Some(&json!({ "country": "PL", "name": "Polska", "currency": "PLN", "locale": "en" }))
    );
    let unpaid = api::AppState {
        billing: None,
        ..s.clone()
    };
    let (_, body, _) = Call::get("/signup").send(&unpaid).await;
    assert_eq!(body["plans"], json!([]), "nothing is sold here");

    let off = off(&s);
    let token = sign(&claims("someone"));
    for call in [
        Call::get("/signup"),
        Call::post("/signup", json!({ "email": "a@example.test" })),
        Call::post("/admin/v1/stores", json!({ "name": "A", "slug": "a" })).token(&token),
        Call::get("/admin/v1/stores/address?slug=a").token(&token),
    ] {
        let (status, _, _) = call.send(&off).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn signup_answers_alike_for_new_and_known_emails(db: PgPool) {
    let (s, jwks) = setup(&db).await;
    let mut bodies = Vec::new();
    for email in [
        "  New@Example.test ",
        "new@example.test",
        "other@example.test",
    ] {
        let (status, body, _) = Call::post("/signup", json!({ "email": email }))
            .send(&s)
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        bodies.push(body);
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "{bodies:?}");

    let calls = jwks.auth_requests.read().await;
    let paths: Vec<&str> = calls.iter().map(|(p, _, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/internal/users",
            "/internal/users/invite",
            "/internal/users",
            "/internal/users/invite",
            "/internal/users",
            "/internal/users/invite",
        ]
    );
    assert_eq!(calls[0].2["email"], "new@example.test");
    assert_eq!(calls[1].2["callback_url"], ADMIN_ORIGIN);

    let (status, body, _) = Call::post("/signup", json!({ "email": "not-an-email" }))
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_email");
    let long = format!("{}@example.test", "a".repeat(250));
    let (status, _, _) = Call::post("/signup", json!({ "email": long }))
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let no_auth = api::AppState {
        auth_service: None,
        ..s.clone()
    };
    let (status, _, _) = Call::post("/signup", json!({ "email": "a@example.test" }))
        .send(&no_auth)
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrations = "../../migrations")]
async fn signup_is_rate_limited_per_client_ip(db: PgPool) {
    let (s, jwks) = setup(&db).await;
    let s = api::AppState {
        self_signup: Some(Arc::new(api::rate_limit::StorefrontLimiter::per_hour(2))),
        ..s
    };
    let from = |ip: &'static str| {
        Call::post("/signup", json!({ "email": "a@example.test" })).header("x-client-ip", ip)
    };
    for _ in 0..2 {
        assert_eq!(from("203.0.113.1").send(&s).await.0, StatusCode::ACCEPTED);
    }
    let (status, body, res) = from("203.0.113.1").send(&s).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(res.headers().contains_key("retry-after"));
    assert_eq!(from("203.0.113.2").send(&s).await.0, StatusCode::ACCEPTED);
    assert_eq!(
        jwks.auth_requests.read().await.len(),
        6,
        "a limited request sends nothing"
    );
}

async fn create_store(s: &api::AppState, token: &str, slug: &str) -> (StatusCode, Value) {
    let (status, body, _) = Call::post(
        "/admin/v1/stores",
        json!({ "name": format!("Shop {slug}"), "slug": slug, "country": "CZ" }),
    )
    .token(token)
    .send(s)
    .await;
    (status, body)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_user_creates_one_store_and_owns_it(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let token = sign(&claims("merchant"));
    let (status, body) = create_store(&s, &token, "first-shop").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let tenant: Uuid = body["tenant_id"].as_str().unwrap().parse().unwrap();

    let (_, me, _) = Call::get("/admin/v1/me").token(&token).send(&s).await;
    assert_eq!(me["memberships"][0]["tenant_id"], tenant.to_string());
    assert_eq!(me["memberships"][0]["role"], "owner");
    let (host, created): (String, i64) = sqlx::query_as(
        "SELECT (SELECT hostname FROM platform.domains WHERE tenant_id = $1),
                (SELECT count(*) FROM platform.storefront_tokens WHERE tenant_id = $1)",
    )
    .bind(tenant)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((host.as_str(), created), ("first-shop.localhost", 1));
    let (_, plan, _) = Call::get("/admin/v1/plan")
        .tenant(tenant)
        .token(&token)
        .send(&s)
        .await;
    assert_eq!(plan["shop"]["state"], "trial");
    assert_eq!(plan["limits"]["products"], commerce::plans::TRIAL.products);
    let ends: chrono::DateTime<Utc> = plan["shop"]["ends_at"].as_str().unwrap().parse().unwrap();
    assert_eq!((ends - Utc::now()).num_hours(), 30 * 24 - 1);

    let (status, body) = create_store(&s, &token, "second-shop").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "store_limit_reached");

    let (status, body) = create_store(&s, &sign(&claims("other")), "first-shop").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "already_exists");
    let (status, body) = create_store(&s, &sign(&claims("other")), "admin").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "reserved_slug");
}

#[sqlx::test(migrations = "../../migrations")]
async fn superadmins_create_any_number_of_stores(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    sqlx::query("INSERT INTO platform.platform_admins (user_id) VALUES ('root')")
        .execute(&db)
        .await
        .unwrap();
    let token = sign(&claims("root"));
    for slug in ["root-one", "root-two"] {
        assert_eq!(create_store(&s, &token, slug).await.0, StatusCode::CREATED);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn creating_a_store_needs_a_verified_staff_token(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let (status, _, _) = Call::post("/admin/v1/stores", json!({ "name": "A", "slug": "a" }))
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut unverified = claims("merchant");
    unverified["email_verified"] = json!(false);
    let (status, body) = create_store(&s, &sign(&unverified), "unverified").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "email_not_verified");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_store_starts_in_the_country_of_its_owner(db: PgPool) {
    let (mut s, _jwks) = setup(&db).await;
    s.domains.shop_domain = "shops.example".into();
    let token = sign(&claims("merchant"));
    let store = |country: Value| {
        let body = json!({ "name": "Sklep", "slug": "sklep", "country": country, "moving_from": "shopify" });
        Call::post("/admin/v1/stores", body).token(&token)
    };
    let (status, body, _) = store(json!("CH")).send(&s).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        (&body["code"], &body["field"]),
        (&json!("unsupported_country"), &json!("country"))
    );
    let (status, body, _) = store(Value::Null).send(&s).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body, _) = store(json!("PL")).send(&s).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["hostname"], "sklep.shops.example");
    let tenant: Uuid = body["tenant_id"].as_str().unwrap().parse().unwrap();
    let shop = |uri| Call::get(uri).token(&token).tenant(tenant);
    let (_, markets, _) = shop("/admin/v1/markets").send(&s).await;
    assert_eq!(markets["items"][0]["currency"], "PLN");
    let (_, billing, _) = shop("/admin/v1/billing").send(&s).await;
    assert_eq!(billing["currency"], "EUR", "plans have no price in PLN");

    let (_, todo, _) = shop("/admin/v1/todo").send(&s).await;
    let first = &todo["first_steps"][0];
    assert_eq!(
        (&first["gap"], &first["moving_from"]),
        (&json!("bring_products"), &json!("shopify"))
    );
    testkit::catalog::create(&s.db, tenant, &testkit::catalog::product_input("MUG", 1)).await;
    let (_, todo, _) = shop("/admin/v1/todo").send(&s).await;
    let first = &todo["first_steps"][0];
    assert_eq!(first["gap"], "product_not_for_sale");
    assert_eq!(first["moving_from"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_free_address_is_found_before_the_store_exists(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let look = async |who: &str, slug: &str| {
        let uri = format!("/admin/v1/stores/address?slug={slug}");
        let (status, body, _) = Call::get(&uri).token(&sign(&claims(who))).send(&s).await;
        (status, body)
    };
    let (status, _, _) = Call::get("/admin/v1/stores/address?slug=mine")
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let free = json!({ "free": true });
    assert_eq!(look("rival", "mine").await, (StatusCode::OK, free));
    let (status, _) = create_store(&s, &sign(&claims("owner")), "mine").await;
    assert_eq!(status, StatusCode::CREATED);
    let taken = json!({ "free": false });
    assert_eq!(look("rival", "mine").await, (StatusCode::OK, taken));
    for (slug, code) in [("checkout", "reserved_slug"), ("No%20Way", "invalid_slug")] {
        let (status, body) = look("rival", slug).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], code);
    }
    let (status, body) = look("owner", "other").await;
    assert_eq!(status, StatusCode::CONFLICT, "only without a store");
    assert_eq!(body["code"], "store_limit_reached");

    let mut refused = false;
    for _ in 0..40 {
        refused |= look("script", "mine").await.0 == StatusCode::TOO_MANY_REQUESTS;
    }
    assert!(refused, "40 looks in a row");
    assert_eq!(look("rival", "another").await.0, StatusCode::OK);
}

const CHOICE: &str = r#"{ "plan": "grow", "interval": "month", "currency": "CZK" }"#;

fn choice() -> Value {
    serde_json::from_str(CHOICE).unwrap()
}

async fn store_with_staff(s: &api::AppState) -> Uuid {
    let (tenant, _) = testkit::tenant(&s.db, "billed").await;
    testkit::on_trial(&s.db, tenant).await;
    testkit::staff(&s.db, tenant, "owner", "owner").await;
    testkit::staff(&s.db, tenant, "admin", "admin").await;
    tenant
}

#[sqlx::test(migrations = "../../migrations")]
async fn billing_is_for_owners(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let tenant = store_with_staff(&s).await;
    let (status, body, _) = Call::get("/admin/v1/billing")
        .tenant(tenant)
        .token(&sign(&claims("owner")))
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["shop"]["state"], "trial");
    assert_eq!(body["shop"]["ends_at"], body["first_payment_at"]);
    assert_eq!(body["subscription"], Value::Null);
    assert_eq!(body["currency"], "CZK", "a Czech shop");
    assert_eq!(body["fits"], "launch");
    assert_eq!(body["plans"].as_array().unwrap().len(), 3);
    assert_eq!(
        body["usage"],
        json!({
            "products": 0, "staff": 2, "markets": 1, "emails": 0, "ai_tokens": 0,
            "experiments": 0, "theme_code": false,
        })
    );
    let admin = sign(&claims("admin"));
    for call in [
        Call::get("/admin/v1/billing"),
        Call::post("/admin/v1/billing/checkout", choice()),
        Call::post("/admin/v1/billing/portal", json!({})),
        Call::post("/admin/v1/billing/refresh", json!({})),
    ] {
        let (status, body, _) = call.tenant(tenant).token(&admin).send(&s).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["code"], "insufficient_role");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn checkout_and_portal_open_stripe_for_the_store(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let tenant = store_with_staff(&s).await;
    let owner = sign(&claims("owner"));

    let (status, body, _) = Call::post("/admin/v1/billing/portal", json!({}))
        .tenant(tenant)
        .token(&owner)
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "no_billing_account");

    let (status, body, _) = Call::post(
        "/admin/v1/billing/checkout",
        json!({ "plan": "gold", "interval": "month", "currency": "CZK" }),
    )
    .tenant(tenant)
    .token(&owner)
    .send(&s)
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_body");

    let (status, body, _) = Call::post("/admin/v1/billing/checkout", choice())
        .tenant(tenant)
        .token(&owner)
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["url"].as_str().unwrap().starts_with("https://"),
        "{body}"
    );
    let customer: String = sqlx::query_scalar(
        "SELECT stripe_customer_id FROM platform.subscriptions WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(customer.starts_with("cus_"));

    Call::post("/admin/v1/billing/checkout", choice())
        .tenant(tenant)
        .token(&owner)
        .send(&s)
        .await;
    let customers: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.subscriptions WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(customers, 1);

    let mut stale = claims("owner");
    stale["auth_time"] = json!(now() - 3600);
    let (status, body, _) = Call::post("/admin/v1/billing/portal", json!({}))
        .tenant(tenant)
        .token(&sign(&stale))
        .send(&s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "reauth_required");
}

/// stripe-mock refuses what Stripe's published API description does not know.
#[sqlx::test(migrations = "../../migrations")]
async fn stripes_api_description_knows_everything_we_send_for_the_plans(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let changed = s.billing.unwrap().sync_plans().await.unwrap();
    assert_eq!(changed.len(), 14, "{changed:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn billing_without_configuration_says_so(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let tenant = store_with_staff(&s).await;
    let off = off(&s);
    let owner = sign(&claims("owner"));
    let (status, body, _) = Call::get("/admin/v1/billing")
        .tenant(tenant)
        .token(&owner)
        .send(&off)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["configured"], false);
    for call in [
        Call::post("/admin/v1/billing/checkout", choice()),
        Call::post("/admin/v1/billing/portal", json!({})),
    ] {
        let (status, body, _) = call.tenant(tenant).token(&owner).send(&off).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], "billing_not_configured");
    }
    let (status, _, _) = Call::post_raw("/webhooks/stripe/billing", "{}", "application/json")
        .header("stripe-signature", "t=1,v1=00")
        .send(&off)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn billing_webhook_verifies_and_stores_events(db: PgPool) {
    let (s, _jwks) = setup(&db).await;
    let raw = json!({
        "id": "evt_billing_1",
        "type": "customer.subscription.updated",
        "livemode": false,
        "data": { "object": { "id": "sub_1", "customer": "cus_1" } },
    })
    .to_string();
    let signer = |secret: &str| {
        commerce::payments::stripe::Stripe::new(
            &platform::config::StripeConfig {
                mode: platform::config::StripeMode::Simulator,
                api_url: "http://127.0.0.1:1".parse().unwrap(),
                secret_key: "sk_test_x".into(),
                publishable_key: None,
                webhook_secret: secret.into(),
            },
            reqwest::Client::new(),
        )
        .sign(raw.as_bytes(), Utc::now())
        .unwrap()
    };
    let (status, body, _) =
        Call::post_raw("/webhooks/stripe/billing", raw.clone(), "application/json")
            .header("stripe-signature", signer(STRIPE_WEBHOOK_SECRET))
            .send(&s)
            .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the Connect secret is not the billing one"
    );
    assert_eq!(body["code"], "invalid_signature");

    let (status, body, _) =
        Call::post_raw("/webhooks/stripe/billing", raw.clone(), "application/json")
            .header("stripe-signature", signer(BILLING_WEBHOOK_SECRET))
            .send(&s)
            .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "received": true, "new": true }));
    let kind: String = sqlx::query_scalar(
        "SELECT j.kind FROM queue.jobs j JOIN platform.provider_events e
           ON j.payload->>'id' = e.id::text WHERE e.event_id = 'evt_billing_1'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(kind, commerce::billing::EVENT_JOB);
}
