use axum::http::StatusCode;
use serde_json::json;
use sqlx::{Connection, PgPool};

use crate::common::*;
use crate::lists;

const PAGES: [&str; 16] = [
    "todo",
    "analytics/dashboard?from=2026-01-01&to=2026-01-31",
    "orders?to_ship=true",
    "customers?currency=CZK&spent_min=1",
    "subscribers?q=a",
    "products?status=active&stock=low&allow_backorder=false",
    "inventory?state=low",
    "bank-transactions?q=1",
    "payment-exceptions",
    "withdrawals?state=to_refund",
    "archived-orders?q=a",
    "coupons?state=running",
    "sales?state=ended",
    "reviews?status=pending",
    "audit-log?q=a",
    "emails?to=a",
];

const EXPORTS: [&str; 14] = [
    "orders",
    "customers",
    "subscribers",
    "products",
    "inventory",
    "bank-transactions",
    "payment-exceptions",
    "withdrawals",
    "archived-orders",
    "coupons",
    "sales",
    "reviews",
    "audit-log",
    "emails",
];

async fn reuses_plans(pool: &PgPool) -> bool {
    let mut connection = pool.acquire().await.unwrap();
    let reused = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM pg_prepared_statements
             WHERE generic_plans > 0 AND cardinality(parameter_types) > 0
               AND statement NOT LIKE '%set_config%'
               AND statement NOT LIKE '%platform.staff_membership%')",
    )
    .fetch_one(&mut *connection)
    .await
    .unwrap();
    connection.clear_cached_statements().await.unwrap();
    reused
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_admin_plans_lists_and_exports_for_the_shop_that_asks(db: PgPool) {
    let mut lists = lists::setup(db.clone()).await;
    let one = testkit::runtime_pool(&db, 1).await;
    lists.s.db = one.clone();
    let boss = sign(&claims("boss"));
    let mut planned_for_another_shop = Vec::new();
    for page in PAGES {
        for _ in 0..6 {
            let (status, body, _) = Call::get(&format!("/admin/v1/{page}"))
                .tenant(lists.shop.tenant)
                .token(&boss)
                .send(&lists.s)
                .await;
            assert_eq!(status, StatusCode::OK, "{page}: {body}");
        }
        if reuses_plans(&one).await {
            planned_for_another_shop.push(page.to_owned());
        }
    }
    for list in EXPORTS {
        for _ in 0..6 {
            let filter = json!({});
            let body = match list {
                "orders" => json!({ "locale": "cs", "orders": { "filter": filter } }),
                _ => json!({ "locale": "cs", "filter": filter }),
            };
            let (status, text) = lists.export(&claims("boss"), list, body).await;
            assert_eq!(status, StatusCode::OK, "{list}: {text}");
        }
        if reuses_plans(&one).await {
            planned_for_another_shop.push(format!("{list}/export"));
        }
    }
    assert_eq!(planned_for_another_shop, Vec::<String>::new());
    let mut storefront = platform::db::tenant_tx(&one, lists.shop.tenant)
        .await
        .unwrap();
    let mode: String = sqlx::query_scalar("SELECT current_setting('plan_cache_mode')")
        .fetch_one(&mut *storefront)
        .await
        .unwrap();
    assert_eq!(mode, "auto", "the next shopper keeps cached plans");
}
