use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use api::auth::scopes_from_openapi;
use axum::http::StatusCode;
use commerce::api_keys::Scope;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;

const PATH: &str = "/admin/v1/api-keys";

const STAFF_ONLY: &[&str] = &[
    "GET /admin/v1/ad-platforms",
    "GET /admin/v1/ad-platforms/deliveries",
    "PATCH /admin/v1/ad-platforms/{platform}",
    "POST /admin/v1/ad-platforms/{platform}/test",
    "POST /admin/v1/ai/alt-texts/backfill",
    "POST /admin/v1/ai/bulk-plans",
    "GET /admin/v1/ai/bulk-plans/{id}",
    "POST /admin/v1/ai/bulk-plans/{id}/apply",
    "POST /admin/v1/ai/bulk-plans/{id}/discard",
    "GET /admin/v1/ai/conversations",
    "POST /admin/v1/ai/conversations",
    "GET /admin/v1/ai/conversations/{id}",
    "POST /admin/v1/ai/conversations/{id}/messages",
    "GET /admin/v1/ai/glossary",
    "PUT /admin/v1/ai/glossary",
    "GET /admin/v1/ai/marks",
    "POST /admin/v1/ai/proposals",
    "GET /admin/v1/ai/proposals/{id}",
    "POST /admin/v1/ai/proposals/{id}/accept",
    "POST /admin/v1/ai/proposals/{id}/discard",
    "GET /admin/v1/ai/settings",
    "PUT /admin/v1/ai/settings",
    "GET /admin/v1/ai/shop-start",
    "POST /admin/v1/ai/shop-start",
    "POST /admin/v1/ai/shop-start/{id}/approve",
    "GET /admin/v1/ai/usage",
    "GET /admin/v1/analytics/dashboard",
    "GET /admin/v1/api-keys",
    "POST /admin/v1/api-keys",
    "DELETE /admin/v1/api-keys/{id}",
    "GET /admin/v1/apps",
    "GET /admin/v1/apps/{slug}",
    "DELETE /admin/v1/apps/{slug}/installation",
    "POST /admin/v1/apps/{slug}/installation",
    "POST /admin/v1/archived-orders/export",
    "DELETE /admin/v1/assets/{id}",
    "GET /admin/v1/assistant-access",
    "PUT /admin/v1/assistant-access",
    "GET /admin/v1/audit-log",
    "POST /admin/v1/audit-log/export",
    "GET /admin/v1/bank-accounts",
    "POST /admin/v1/bank-accounts/{id}/statements",
    "GET /admin/v1/bank-transactions",
    "POST /admin/v1/bank-transactions/export",
    "POST /admin/v1/bank-transactions/{id}/resolve",
    "GET /admin/v1/billing",
    "POST /admin/v1/billing/checkout",
    "POST /admin/v1/billing/portal",
    "POST /admin/v1/billing/refresh",
    "GET /admin/v1/brand",
    "PUT /admin/v1/brand/logo",
    "PUT /admin/v1/brand/name",
    "GET /admin/v1/campaigns",
    "POST /admin/v1/campaigns",
    "POST /admin/v1/campaigns/preview",
    "DELETE /admin/v1/campaigns/{id}",
    "GET /admin/v1/campaigns/{id}",
    "PUT /admin/v1/campaigns/{id}",
    "POST /admin/v1/campaigns/{id}/cancel",
    "POST /admin/v1/campaigns/{id}/preview",
    "POST /admin/v1/campaigns/{id}/schedule",
    "POST /admin/v1/campaigns/{id}/test",
    "GET /admin/v1/checkout-origins",
    "POST /admin/v1/checkout-origins/history",
    "POST /admin/v1/checkout-origins/mode",
    "POST /admin/v1/cod-reports",
    "POST /admin/v1/coupons/export",
    "GET /admin/v1/customer-sign-in",
    "PUT /admin/v1/customer-sign-in",
    "POST /admin/v1/customers/export",
    "GET /admin/v1/data-exports",
    "POST /admin/v1/data-exports",
    "GET /admin/v1/data-exports/{id}",
    "POST /admin/v1/data-exports/{id}/download",
    "GET /admin/v1/data-imports",
    "POST /admin/v1/data-imports",
    "GET /admin/v1/data-imports/{id}",
    "POST /admin/v1/data-imports/{id}/analyze",
    "POST /admin/v1/data-imports/{id}/apply",
    "GET /admin/v1/dispatch-calendar",
    "PUT /admin/v1/dispatch-calendar",
    "GET /admin/v1/domains",
    "POST /admin/v1/domains",
    "DELETE /admin/v1/domains/{hostname}",
    "POST /admin/v1/domains/{hostname}/check",
    "POST /admin/v1/domains/{hostname}/main",
    "DELETE /admin/v1/ecomail",
    "GET /admin/v1/ecomail",
    "PATCH /admin/v1/ecomail",
    "DELETE /admin/v1/ecomail/by-hand/{id}",
    "POST /admin/v1/ecomail/check",
    "DELETE /admin/v1/email-suppressions",
    "GET /admin/v1/email-suppressions",
    "POST /admin/v1/email-suppressions",
    "GET /admin/v1/email-templates",
    "PUT /admin/v1/email-templates/{template}/{locale}",
    "GET /admin/v1/emails",
    "POST /admin/v1/emails/export",
    "GET /admin/v1/emails/{id}",
    "GET /admin/v1/experiments",
    "POST /admin/v1/experiments",
    "GET /admin/v1/experiments/estimate",
    "GET /admin/v1/experiments/{id}",
    "POST /admin/v1/experiments/{id}/promote",
    "POST /admin/v1/experiments/{id}/start",
    "POST /admin/v1/experiments/{id}/stop",
    "GET /admin/v1/feeds",
    "POST /admin/v1/feeds/regenerate",
    "GET /admin/v1/flows",
    "GET /admin/v1/flows/runs",
    "GET /admin/v1/flows/runs/{id}",
    "POST /admin/v1/flows/runs/{id}/cancel",
    "POST /admin/v1/flows/test-clock/advance",
    "PUT /admin/v1/flows/{kind}",
    "GET /admin/v1/go-live",
    "GET /admin/v1/heureka",
    "PUT /admin/v1/heureka/{country}",
    "GET /admin/v1/home",
    "DELETE /admin/v1/home/draft",
    "PUT /admin/v1/home/draft",
    "POST /admin/v1/home/preview",
    "POST /admin/v1/home/publish",
    "GET /admin/v1/home/versions",
    "POST /admin/v1/home/versions/{id}/restore",
    "GET /admin/v1/imports",
    "POST /admin/v1/imports",
    "GET /admin/v1/imports/{id}",
    "POST /admin/v1/imports/{id}/analyze",
    "POST /admin/v1/imports/{id}/apply",
    "POST /admin/v1/imports/{id}/brand",
    "GET /admin/v1/insights",
    "POST /admin/v1/insights/{id}/dismiss",
    "POST /admin/v1/insights/{id}/experiments",
    "POST /admin/v1/inventory/export",
    "POST /admin/v1/invoices/pohoda",
    "GET /admin/v1/legal-entity",
    "PUT /admin/v1/legal-entity",
    "POST /admin/v1/legal/publish",
    "POST /admin/v1/legal/templates/install",
    "POST /admin/v1/markets",
    "PATCH /admin/v1/markets/{id}",
    "GET /admin/v1/markets/{id}/bank-account",
    "PUT /admin/v1/markets/{id}/bank-account",
    "GET /admin/v1/markets/{id}/payment-methods",
    "PUT /admin/v1/markets/{id}/payment-methods/{kind}",
    "GET /admin/v1/me",
    "GET /admin/v1/modules",
    "DELETE /admin/v1/modules/{key}/account",
    "PUT /admin/v1/modules/{key}/account",
    "POST /admin/v1/modules/{key}/check",
    "PUT /admin/v1/modules/{key}/enabled",
    "GET /admin/v1/my-apps",
    "POST /admin/v1/my-apps",
    "PUT /admin/v1/my-apps/{id}",
    "POST /admin/v1/my-apps/{id}/secrets",
    "POST /admin/v1/my-apps/{id}/submit",
    "POST /admin/v1/orders/export",
    "POST /admin/v1/orders/{id}/cancel",
    "POST /admin/v1/orders/{id}/cod/collect",
    "POST /admin/v1/orders/{id}/cod/deliver",
    "POST /admin/v1/orders/{id}/cod/remit",
    "POST /admin/v1/orders/{id}/edits",
    "POST /admin/v1/orders/{id}/edits/preview",
    "DELETE /admin/v1/orders/{id}/edits/{edit}",
    "POST /admin/v1/orders/{id}/exception/refund",
    "POST /admin/v1/orders/{id}/exception/resolve",
    "POST /admin/v1/orders/{id}/refunds",
    "POST /admin/v1/orders/{id}/refunds/preview",
    "POST /admin/v1/pages/from-template",
    "PATCH /admin/v1/pages/{id}",
    "GET /admin/v1/pages/{id}/sections",
    "DELETE /admin/v1/pages/{id}/sections/draft",
    "PUT /admin/v1/pages/{id}/sections/draft",
    "POST /admin/v1/pages/{id}/sections/preview",
    "POST /admin/v1/pages/{id}/sections/publish",
    "POST /admin/v1/pages/{id}/sections/take-down",
    "GET /admin/v1/pages/{id}/sections/versions",
    "POST /admin/v1/pages/{id}/sections/versions/{version}/restore",
    "GET /admin/v1/payment-exceptions",
    "POST /admin/v1/payment-exceptions/export",
    "GET /admin/v1/payments/stripe",
    "POST /admin/v1/payments/stripe/onboarding",
    "POST /admin/v1/payments/stripe/refresh",
    "POST /admin/v1/payments/stripe/simulate",
    "GET /admin/v1/plan",
    "GET /admin/v1/platform/apps",
    "POST /admin/v1/platform/apps/{id}/decision",
    "PUT /admin/v1/platform/apps/{id}/suspension",
    "GET /admin/v1/platform/jobs",
    "POST /admin/v1/platform/jobs/{id}/requeue",
    "POST /admin/v1/privacy/access",
    "POST /admin/v1/privacy/erasure",
    "GET /admin/v1/products/export",
    "POST /admin/v1/products/export",
    "GET /admin/v1/recommendations/explain",
    "GET /admin/v1/recommendations/settings",
    "PUT /admin/v1/recommendations/settings",
    "POST /admin/v1/refunds/{id}/retry",
    "GET /admin/v1/reviews",
    "POST /admin/v1/reviews/export",
    "PUT /admin/v1/reviews/{id}/reply",
    "PUT /admin/v1/reviews/{id}/status",
    "POST /admin/v1/sales/export",
    "GET /admin/v1/saved-views",
    "POST /admin/v1/saved-views",
    "DELETE /admin/v1/saved-views/{id}",
    "PATCH /admin/v1/saved-views/{id}",
    "DELETE /admin/v1/search-console",
    "GET /admin/v1/search-console",
    "PUT /admin/v1/search-console",
    "POST /admin/v1/search/rebuild",
    "GET /admin/v1/search/status",
    "GET /admin/v1/search/synonyms",
    "PUT /admin/v1/search/synonyms",
    "GET /admin/v1/segments",
    "POST /admin/v1/segments",
    "POST /admin/v1/segments/preview",
    "DELETE /admin/v1/segments/{id}",
    "GET /admin/v1/segments/{id}",
    "PUT /admin/v1/segments/{id}",
    "POST /admin/v1/shipping-methods",
    "DELETE /admin/v1/shipping-methods/{id}",
    "PUT /admin/v1/shipping-methods/{id}",
    "GET /admin/v1/staff",
    "GET /admin/v1/staff-emails",
    "PUT /admin/v1/staff-emails/limit",
    "PATCH /admin/v1/staff-emails/{id}",
    "POST /admin/v1/staff/invitations",
    "DELETE /admin/v1/staff/{id}",
    "PATCH /admin/v1/staff/{id}",
    "GET /admin/v1/storefront-token",
    "POST /admin/v1/storefront-token/rotate",
    "POST /admin/v1/stores",
    "GET /admin/v1/stores/address",
    "GET /admin/v1/subscribers",
    "POST /admin/v1/subscribers/export",
    "POST /admin/v1/subscribers/{id}/unsubscribe",
    "GET /admin/v1/tax-profile",
    "PUT /admin/v1/tax-profile",
    "POST /admin/v1/themes/ai-pictures",
    "GET /admin/v1/themes/ai-runs",
    "POST /admin/v1/themes/ai-runs",
    "GET /admin/v1/themes/ai-runs/{id}",
    "POST /admin/v1/themes/ai-runs/{id}/accept",
    "POST /admin/v1/themes/ai-runs/{id}/cancel",
    "POST /admin/v1/themes/ai-runs/{id}/discard",
    "POST /admin/v1/themes/ai-wishes",
    "POST /admin/v1/themes/direct-changes",
    "POST /admin/v1/themes/direct-changes/undo",
    "DELETE /admin/v1/themes/github",
    "GET /admin/v1/themes/github",
    "PUT /admin/v1/themes/github",
    "POST /admin/v1/themes/github/return",
    "POST /admin/v1/themes/github/start",
    "POST /admin/v1/themes/github/sync",
    "POST /admin/v1/themes/look",
    "GET /admin/v1/themes/look/usage",
    "GET /admin/v1/themes/look/versions",
    "POST /admin/v1/themes/look/versions/{id}/restore",
    "POST /admin/v1/themes/revisions/{id}/publish",
    "GET /admin/v1/todo",
    "GET /admin/v1/webhooks",
    "POST /admin/v1/webhooks",
    "GET /admin/v1/webhooks/deliveries",
    "POST /admin/v1/webhooks/deliveries/{id}/redeliver",
    "DELETE /admin/v1/webhooks/{id}",
    "PATCH /admin/v1/webhooks/{id}",
    "POST /admin/v1/webhooks/{id}/rotate-secret",
    "POST /admin/v1/withdrawals/export",
    "POST /admin/v1/withdrawals/{id}/refund",
    "GET /admin/v1/moves",
    "POST /admin/v1/moves",
    "GET /admin/v1/moves/{id}",
    "POST /admin/v1/moves/{id}/files/{kind}",
    "DELETE /admin/v1/moves/{id}/files/{kind}",
    "POST /admin/v1/moves/{id}/files/{kind}/check",
    "GET /admin/v1/moves/{id}/old-shop",
    "PUT /admin/v1/moves/{id}/access",
    "POST /admin/v1/moves/{id}/read",
    "POST /admin/v1/moves/{id}/write",
    "POST /admin/v1/moves/{id}/resume",
    "POST /admin/v1/moves/{id}/cancel",
    "POST /admin/v1/moves/{id}/pictures/retry",
];

struct Ctx {
    s: api::AppState,
    shop: Uuid,
    other: Uuid,
    _jwks: Jwks,
}

async fn setup(db: &PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "keys").await.tenant;
    let other = testkit::storefront::shop(&runtime, "neighbour")
        .await
        .tenant;
    for (tenant, user, role) in [
        (shop, "boss", "admin"),
        (shop, "clerk", "staff"),
        (other, "stranger", "owner"),
    ] {
        testkit::staff(&runtime, tenant, user, role).await;
    }
    Ctx {
        s: state(runtime, &jwks, Duration::from_secs(30)),
        shop,
        other,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn as_staff(&self, user: &str, call: Call<'_>) -> (StatusCode, Value) {
        let token = sign(&claims(user));
        let (status, body, _) = call.token(&token).tenant(self.shop).send(&self.s).await;
        (status, body)
    }

    async fn create(&self, name: &str, scopes: &[&str]) -> (String, String) {
        let body = json!({"name": name, "scopes": scopes});
        let (status, body) = self.as_staff("boss", Call::post(PATH, body)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        (text(&body["key"]), text(&body["api_key"]["id"]))
    }

    async fn with(&self, key: &str, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call.token(key).send(&self.s).await;
        (status, body)
    }
}

fn admin_routes() -> BTreeSet<String> {
    let spec = serde_json::to_value(api::openapi()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    paths
        .iter()
        .filter(|(path, _)| path.starts_with("/admin/"))
        .flat_map(|(path, item)| {
            let methods = item.as_object().unwrap().keys();
            methods.map(move |m| format!("{} {path}", m.to_uppercase()))
        })
        .collect()
}

fn scoped_routes() -> BTreeSet<String> {
    scopes_from_openapi(&api::openapi())
        .keys()
        .map(|(method, path)| format!("{method} {path}"))
        .collect()
}

#[test]
fn every_admin_route_names_a_scope_or_is_listed_as_staff_only() {
    let staff_only: BTreeSet<String> = STAFF_ONLY.iter().map(|r| (*r).to_owned()).collect();
    let decided: BTreeSet<String> = scoped_routes().union(&staff_only).cloned().collect();
    let undecided: Vec<_> = admin_routes().difference(&decided).cloned().collect();
    assert_eq!(
        undecided, [""; 0],
        "name a scope under api_key and take a Caller, or add the route to STAFF_ONLY: people, \
         the audit log, money, integrations and secrets, paid AI, bulk exports, settings and what \
         the live shop looks like stay with staff"
    );
    assert_eq!(admin_routes(), decided);
    let both: Vec<_> = scoped_routes().intersection(&staff_only).cloned().collect();
    assert_eq!(both, [""; 0]);
}

#[test]
fn only_staff_have_to_send_the_shop() {
    let spec = serde_json::to_value(api::openapi()).unwrap();
    let scoped = scoped_routes();
    let mut wrong = Vec::new();
    for route in admin_routes() {
        let (method, path) = route.split_once(' ').unwrap();
        let operation = &spec["paths"][path][method.to_lowercase()];
        let mut parameters = operation["parameters"].as_array().into_iter().flatten();
        let shop = parameters.find(|p| p["name"] == "X-Tenant-Id");
        let open = scoped.contains(&route);
        if open && shop.is_none() || shop.is_some_and(|s| s["required"] != json!(!open)) {
            wrong.push(route);
        }
    }
    assert_eq!(wrong, [""; 0]);
}

#[test]
fn every_scope_a_route_names_exists_and_every_scope_opens_a_route() {
    let spec = serde_json::to_value(api::openapi()).unwrap();
    let mut named = BTreeSet::new();
    for item in spec["paths"].as_object().unwrap().values() {
        for operation in item.as_object().unwrap().values() {
            for way in operation["security"].as_array().into_iter().flatten() {
                for scope in way["api_key"].as_array().into_iter().flatten() {
                    named.insert(scope.as_str().unwrap().to_owned());
                }
            }
        }
    }
    let all: BTreeSet<String> = Scope::ALL.iter().map(|s| s.as_str().to_owned()).collect();
    assert_eq!(named, all);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_key_reaches_the_routes_of_its_scopes_and_no_other(db: PgPool) {
    let c = setup(&db).await;
    let all: Vec<&str> = Scope::ALL.iter().map(|s| s.as_str()).collect();
    let (everything, _) = c.create("Everything", &all).await;
    let mut one_scope = BTreeMap::new();
    for scope in Scope::ALL {
        let key = c.create(scope.as_str(), &[scope.as_str()]).await.0;
        one_scope.insert(scope, key);
    }
    let scopes = scopes_from_openapi(&api::openapi());
    for route in admin_routes() {
        let (method, path) = route.split_once(' ').unwrap();
        let uri = path
            .split('/')
            .map(|part| match part {
                "{country}" => "cz".to_owned(),
                part if part.starts_with('{') => Uuid::nil().to_string(),
                part => part.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("/");
        let call = || match method {
            "GET" => Call::get(&uri),
            "DELETE" => Call::delete(&uri),
            "POST" => Call::post(&uri, json!({})),
            "PUT" => Call::put(&uri, json!({})),
            "PATCH" => Call::patch(&uri, json!({})),
            other => panic!("{other}"),
        };
        let (status, body) = c.with(&everything, call()).await;
        let asked = scopes.get(&(method.to_owned(), path.to_owned()));
        let Some(asked) = asked else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{route}: {body}");
            assert_eq!(body["code"], "not_for_apps", "{route}");
            continue;
        };
        let refused = [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN];
        assert!(!refused.contains(&status), "{route}: {status} {body}");
        for scope in asked {
            let (status, body) = c.with(&one_scope[scope], call()).await;
            assert!(!refused.contains(&status), "{route} {scope:?}: {body}");
        }
        let powerless = Scope::ALL.into_iter().filter(|s| {
            let same_area = asked[0].as_str().split(':').next();
            s.as_str().split(':').next() == same_area || *s == Scope::ThemesWrite
        });
        for scope in powerless.filter(|s| !asked.iter().any(|a| s.grants(*a))) {
            let (_, body) = c.with(&one_scope[&scope], call()).await;
            assert_eq!(body["code"], "missing_scope", "{route} {scope:?}");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_admin_with_a_fresh_login_creates_a_key_that_is_shown_once(db: PgPool) {
    let c = setup(&db).await;
    let body = json!({"name": " Warehouse ", "scopes": ["orders:write", "orders:read"]});
    let (status, refused) = c.as_staff("clerk", Call::post(PATH, body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    let (status, refused, _) = Call::post(PATH, body.clone())
        .token(&sign(&stale))
        .tenant(c.shop)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(refused["code"], "reauth_required");

    let (status, created) = c.as_staff("boss", Call::post(PATH, body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let key = created["key"].as_str().unwrap();
    assert!(key.starts_with("ecp_") && key.len() == 4 + 64, "{key}");
    assert_eq!(created["api_key"]["name"], "Warehouse");
    assert_eq!(created["api_key"]["last_used_at"], Value::Null);

    let (_, listed) = c.as_staff("boss", Call::get(PATH)).await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["hint"], key[key.len() - 4..]);
    assert!(!listed.to_string().contains(&key[4..60]));
    let (status, _) = c.as_staff("clerk", Call::get(PATH)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut tx = platform::db::tenant_tx(&c.s.db, c.shop).await.unwrap();
    let kept: String = sqlx::query_scalar(
        "SELECT (SELECT string_agg(k::text, '') FROM api_keys k)
             || (SELECT string_agg(a::text, '') FROM audit_log a)",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(kept.contains("Warehouse") && !kept.contains(&key[4..]));

    for (body, code) in [
        (
            json!({"name": " ", "scopes": ["orders:read"]}),
            "invalid_name",
        ),
        (json!({"name": "a", "scopes": []}), "invalid_scopes"),
        (
            json!({"name": "a", "scopes": ["staff:write"]}),
            "invalid_body",
        ),
    ] {
        let (status, refused) = c.as_staff("boss", Call::post(PATH, body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(refused["code"], code);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_revoked_or_unknown_key_is_refused_with_its_next_request(db: PgPool) {
    let c = setup(&db).await;
    let (key, id) = c.create("Shop sync", &["products:read"]).await;
    let products = || Call::get("/admin/v1/products");
    assert_eq!(c.with(&key, products()).await.0, StatusCode::OK);
    let (_, listed) = c.as_staff("boss", Call::get(PATH)).await;
    assert!(listed["items"][0]["last_used_at"].is_string());

    let revoke = format!("{PATH}/{id}");
    let (status, _) = c.as_staff("clerk", Call::delete(&revoke)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = Call::delete(&revoke)
        .token(&sign(&claims("stranger")))
        .tenant(c.other)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(c.with(&key, products()).await.0, StatusCode::OK);

    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    let (status, _, _) = Call::delete(&revoke)
        .token(&sign(&stale))
        .tenant(c.shop)
        .send(&c.s)
        .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "a leaked key stops without a new login"
    );
    for dead in [key.as_str(), "ecp_", &format!("ecp_{}", "0".repeat(64))] {
        let (status, refused) = c.with(dead, products()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(refused["code"], "invalid_api_key");
    }
    let (_, listed) = c.as_staff("boss", Call::get(PATH)).await;
    assert_eq!(listed["items"], json!([]));
    let (status, _) = c.as_staff("boss", Call::delete(&revoke)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_key_works_in_its_own_shop_only_and_not_in_a_suspended_one(db: PgPool) {
    let c = setup(&db).await;
    let (key, _) = c.create("Sync", &["orders:read"]).await;
    let orders = || Call::get("/admin/v1/orders");
    assert_eq!(
        c.with(&key, orders().tenant(c.shop)).await.0,
        StatusCode::OK
    );
    let (status, refused) = c.with(&key, orders().tenant(c.other)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["code"], "key_of_another_shop");

    sqlx::query("UPDATE platform.tenants SET status = 'suspended' WHERE id = $1")
        .bind(c.shop)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(c.with(&key, orders()).await.0, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn at_most_twenty_keys_work_at_a_time(db: PgPool) {
    let c = setup(&db).await;
    let mut last = String::new();
    for n in 0..19 {
        last = c.create(&format!("Key {n}"), &["content:read"]).await.1;
    }
    let body = json!({"name": "One too many", "scopes": ["content:read"]});
    let input = serde_json::from_value(body.clone()).unwrap();
    let mut twentieth = platform::db::tenant_tx(&c.s.db, c.shop).await.unwrap();
    commerce::api_keys::create(&mut twentieth, "boss", &input)
        .await
        .unwrap();
    let (at_the_same_time, ()) =
        tokio::join!(c.as_staff("boss", Call::post(PATH, body.clone())), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            twentieth.commit().await.unwrap();
        });
    assert_eq!(at_the_same_time.0, StatusCode::CONFLICT);
    assert_eq!(at_the_same_time.1["code"], "too_many_api_keys");
    let revoke = format!("{PATH}/{last}");
    c.as_staff("boss", Call::delete(&revoke)).await;
    let (status, _) = c.as_staff("boss", Call::post(PATH, body)).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn each_key_has_a_rate_limit_of_its_own(db: PgPool) {
    let mut c = setup(&db).await;
    c.s.api_keys = std::sync::Arc::new(api::rate_limit::StorefrontLimiter::new(1, 2));
    let (busy, _) = c.create("Busy", &["inventory:read"]).await;
    let (calm, _) = c.create("Calm", &["inventory:read"]).await;
    let levels = || Call::get("/admin/v1/inventory");
    assert_eq!(c.with(&busy, levels()).await.0, StatusCode::OK);
    assert_eq!(c.with(&busy, levels()).await.0, StatusCode::OK);
    let (status, body, res) = levels().token(&busy).send(&c.s).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "rate_limited");
    assert_eq!(res.headers()["retry-after"], "1");
    assert_eq!(c.with(&calm, levels()).await.0, StatusCode::OK);
    let (status, _) = c.as_staff("clerk", levels()).await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_names_the_key_that_changed_it_also_after_it_is_revoked(db: PgPool) {
    let phone = crate::manual_orders::setup(db).await;
    let (s, shop) = (&phone.s, phone.shop.tenant);
    testkit::staff(&s.db, shop, "boss", "admin").await;
    let boss = sign(&claims("boss"));
    let input = json!({"name": "Warehouse", "scopes": ["orders:write"]});
    let new_key = Call::post(PATH, input).token(&boss).tenant(shop);
    let (_, created, _) = new_key.send(s).await;
    let key = created["key"].as_str().unwrap();
    let id = created["api_key"]["id"].as_str().unwrap();

    let order = phone.order("cod");
    let total =
        phone.preview(&order).await.1["checkout"]["totals"]["total"]["amount_minor"].clone();
    let body = json!({"order": order, "total_minor": total, "currency": "CZK"});
    let (status, order, _) = Call::post("/admin/v1/orders", body)
        .key("from-the-till")
        .token(key)
        .send(s)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{order}");
    let order = format!("/admin/v1/orders/{}", order["order_id"].as_str().unwrap());
    let (status, _, _) = Call::post(&format!("{order}/notes"), json!({"note": "Shelf 4"}))
        .token(key)
        .send(s)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let revoke = format!("{PATH}/{id}");
    let (status, _, _) = Call::delete(&revoke)
        .token(&boss)
        .tenant(shop)
        .send(s)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, detail, _) = phone.admin(Call::get(&order)).await;
    let noted = detail["events"].as_array().unwrap().last().unwrap();
    assert_eq!(noted["data"]["note"], "Shelf 4", "{detail}");
    assert_eq!(noted["actor"], format!("key:{id}"));
    assert_eq!(noted["actor_key"], "Warehouse");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_log_and_its_file_name_the_key_that_made_a_change(db: PgPool) {
    let c = setup(&db).await;
    let (key, id) = c.create("Price robot", &["products:write"]).await;
    let list = json!({"code": "wholesale", "name": "Wholesale", "currency": "CZK"});
    let (status, body) = c
        .with(&key, Call::post("/admin/v1/price-lists", list))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = "/admin/v1/audit-log?with_people=true";
    let (_, log) = c.as_staff("boss", Call::get(path)).await;
    let made = &log["items"][0];
    assert_eq!(made["action"], "price_list.created");
    assert_eq!(made["actor"], format!("key:{id}"));
    assert_eq!(made["actor_key"], "Price robot");
    assert_eq!(made["actor_email"], Value::Null);
    let people = log["people"].as_array().unwrap();
    assert!(people.iter().any(|p| p["actor_key"] == "Price robot"));

    let export = Call::post(
        "/admin/v1/audit-log/export",
        json!({"locale": "en", "filter": {}}),
    );
    let token = sign(&claims("boss"));
    let (_, csv, _) = export.token(&token).tenant(c.shop).send_text(&c.s).await;
    assert!(csv.contains("Price robot (API key)"), "{csv}");

    let revoke = format!("{PATH}/{id}");
    c.as_staff("boss", Call::delete(&revoke)).await;
    let (_, log) = c.as_staff("boss", Call::get(path)).await;
    let revoked = &log["items"][0];
    assert_eq!(revoked["action"], "api_key.revoked");
    assert_eq!(revoked["actor_key"], Value::Null);
    assert_eq!(revoked["record"]["label"], "Price robot");
}
