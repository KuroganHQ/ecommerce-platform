use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::{Shop, raw_order};
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    runtime: PgPool,
    clerk: String,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "todo").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        runtime,
        clerk: sign(&claims("clerk")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn get(&self, uri: &str) -> Value {
        let (status, body, _) = Call::get(uri)
            .token(&self.clerk)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    async fn sql(&self, shop: &Shop, statement: &str, id: Uuid) {
        let mut tx = platform::db::tenant_tx(&self.runtime, shop.tenant)
            .await
            .unwrap();
        let done = sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1, "{statement}");
        tx.commit().await.unwrap();
    }

    async fn order(&self, shop: &Shop, status: &str, payment: &str) -> Uuid {
        let id = raw_order(&self.runtime, shop, shop.cz, "CZK", 12_900, 1, status).await;
        let statement = format!("UPDATE orders SET payment_status = '{payment}' WHERE id = $1");
        self.sql(shop, &statement, id).await;
        id
    }

    async fn withdrawal(&self, shop: &Shop, status: &str, due: &str) {
        let order = self.order(shop, "delivered", "paid").await;
        let statement = format!(
            "INSERT INTO withdrawals (tenant_id, order_id, email, locale, channel, status,
                                      declaration, refund_due_at)
             SELECT tenant_id, id, email, 'cs', 'web', '{status}', 'I withdraw', '{due}'
             FROM orders WHERE id = $1"
        );
        self.sql(shop, &statement, order).await;
        self.sql(
            shop,
            "INSERT INTO return_lines (tenant_id, withdrawal_id, order_line_id, quantity, status)
             SELECT w.tenant_id, w.id, l.id, 1, 'requested'
             FROM withdrawals w JOIN order_lines l ON l.order_id = w.order_id
             WHERE w.order_id = $1",
            order,
        )
        .await;
    }

    async fn review(&self, shop: &Shop, status: &str, written: &str) {
        let statement = format!(
            "INSERT INTO reviews (tenant_id, product_id, customer_name, rating, body, verified,
                                  locale, status, published_at, created_at)
             SELECT tenant_id, id, 'Jana', 5, 'Hezké', true, 'cs', '{status}', now(), '{written}'
             FROM products WHERE id = $1"
        );
        self.sql(shop, &statement, shop.product).await;
    }

    async fn bank_transactions(&self, shop: &Shop, statuses: &[&str]) {
        self.sql(
            shop,
            "INSERT INTO bank_accounts (tenant_id, market_id, currency, iban, account_name)
             SELECT tenant_id, id, 'CZK', 'CZ6508000000192000145399', 'Shop'
             FROM markets WHERE id = $1",
            shop.cz,
        )
        .await;
        for status in statuses {
            let statement = format!(
                "INSERT INTO bank_transactions (tenant_id, bank_account_id, bank_tx_id, booked_on,
                                                amount_minor, currency, source, raw, status)
                 SELECT tenant_id, id, '{status}', '2026-12-01', 100, 'CZK', 'gpc', '{{}}',
                        '{status}'
                 FROM bank_accounts WHERE market_id = $1"
            );
            self.sql(shop, &statement, shop.cz).await;
        }
    }
}

fn len(list: &Value) -> usize {
    list.as_array().unwrap().len()
}

#[sqlx::test(migrations = "../../migrations")]
async fn orders_to_ship_are_the_ones_staff_still_have_to_send(db: PgPool) {
    let c = setup(db).await;
    let mut waiting = Vec::new();
    for (status, payment) in [
        ("confirmed", "paid"),
        ("confirmed", "unpaid"),
        ("processing", "paid"),
        ("processing", "partially_refunded"),
    ] {
        waiting.push(c.order(&c.shop, status, payment).await.to_string());
    }
    for (status, payment) in [
        ("pending", "unpaid"),
        ("pending", "failed"),
        ("confirmed", "refunded"),
        ("shipped", "paid"),
        ("delivered", "paid"),
        ("cancelled", "expired"),
        ("returned", "refunded"),
    ] {
        c.order(&c.shop, status, payment).await;
    }
    let oldest = waiting[0].parse().unwrap();
    c.sql(
        &c.shop,
        "UPDATE orders SET placed_at = '2026-12-18T09:00:00Z' WHERE id = $1",
        oldest,
    )
    .await;

    let list = c.get("/admin/v1/orders?to_ship=true").await;
    let listed: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, waiting);
    let todo = c.get("/admin/v1/todo").await;
    assert_eq!(todo["orders_to_ship"], 4);
    assert_eq!(todo["oldest_order_at"], "2026-12-18T09:00:00Z");
    assert_eq!(len(&c.get("/admin/v1/orders").await["items"]), 11);
}

#[sqlx::test(migrations = "../../migrations")]
async fn payment_exceptions_count_open_transfers_and_orders_with_money_to_return(db: PgPool) {
    let c = setup(db).await;
    c.bank_transactions(
        &c.shop,
        &["matched", "unmatched", "partial", "overpaid", "dismissed"],
    )
    .await;
    let open = c.order(&c.shop, "cancelled", "paid").await;
    let settled = c.order(&c.shop, "cancelled", "paid").await;
    let refunded = c.order(&c.shop, "cancelled", "paid").await;
    for id in [open, settled, refunded] {
        let flag = "UPDATE orders SET exception = 'late_payment' WHERE id = $1";
        c.sql(&c.shop, flag, id).await;
        let paid =
            "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor,
                                                  currency)
                    SELECT tenant_id, id, 'fake', 'succeeded', total_minor, currency
                    FROM orders WHERE id = $1";
        c.sql(&c.shop, paid, id).await;
    }
    let sent_back = "INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency,
                                          status, created_by)
                     SELECT tenant_id, order_id, id, amount_minor, currency, 'succeeded', 't'
                     FROM payment_attempts WHERE order_id = $1";
    c.sql(&c.shop, sent_back, refunded).await;
    let settle = "UPDATE orders SET exception_resolved_at = now() WHERE id = $1";
    c.sql(&c.shop, settle, settled).await;

    let list = c.get("/admin/v1/payment-exceptions").await;
    assert_eq!(len(&list["bank_transactions"]) + len(&list["orders"]), 5);
    assert_eq!(
        c.get("/admin/v1/todo").await["payment_exceptions"],
        4,
        "the order whose money went back only has to be closed"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn withdrawals_count_until_they_are_refunded(db: PgPool) {
    let c = setup(db).await;
    c.withdrawal(&c.shop, "open", "2026-12-30T00:00:00Z").await;
    c.withdrawal(&c.shop, "open", "2026-12-28T00:00:00Z").await;
    c.withdrawal(&c.shop, "refunded", "2026-12-01T00:00:00Z")
        .await;

    let list = c.get("/admin/v1/withdrawals?open=true").await;
    assert_eq!(len(&list["items"]), 2);
    let todo = c.get("/admin/v1/todo").await;
    assert_eq!(todo["withdrawals"], 2);
    assert_eq!(todo["next_refund_due_at"], "2026-12-28T00:00:00Z");

    let orders = c.get("/admin/v1/orders").await;
    let due: Vec<&Value> = orders["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| &o["return_due_at"])
        .collect();
    assert_eq!(
        due,
        [
            &Value::Null,
            &json!("2026-12-28T00:00:00Z"),
            &json!("2026-12-30T00:00:00Z")
        ],
        "newest order first, a refunded return is no longer open"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn reviews_count_until_they_are_moderated(db: PgPool) {
    let c = setup(db).await;
    c.review(&c.shop, "pending", "2026-12-20T00:00:00Z").await;
    c.review(&c.shop, "pending", "2026-12-19T00:00:00Z").await;
    for status in ["published", "rejected", "hidden"] {
        c.review(&c.shop, status, "2026-12-01T00:00:00Z").await;
    }

    let list = c.get("/admin/v1/reviews?status=pending").await;
    assert_eq!(len(&list["items"]), 2);
    let todo = c.get("/admin/v1/todo").await;
    assert_eq!(todo["reviews"], 2);
    assert_eq!(todo["oldest_review_at"], "2026-12-19T00:00:00Z");
}

#[sqlx::test(migrations = "../../migrations")]
async fn products_to_restock_are_the_ones_home_opens(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.runtime, "todo-other").await;
    let mut wanted = Vec::new();
    for (sku, stock, set, counts) in [
        ("LOW", 5, "track = true", true),
        ("OUT", 0, "track = true", true),
        ("ENOUGH", 6, "track = true", false),
        ("FREE", 0, "track = false", false),
        ("LATER", 0, "allow_backorder = true", false),
    ] {
        let product = testkit::catalog::product(&c.runtime, c.shop.tenant, sku, 2).await;
        for (variant, on_hand) in [(0, 50), (1, stock)] {
            let level = format!(
                "INSERT INTO inventory_levels (tenant_id, variant_id, on_hand)
                 SELECT tenant_id, id, {on_hand} FROM variants WHERE id = $1"
            );
            let id = product.variants[variant].id;
            c.sql(&c.shop, &level, id).await;
            let set = format!("UPDATE inventory_levels SET {set} WHERE variant_id = $1");
            c.sql(&c.shop, &set, id).await;
        }
        if counts {
            wanted.push(product.id.to_string());
        }
    }
    for status in ["draft", "archived"] {
        let product = testkit::catalog::product(&c.runtime, c.shop.tenant, status, 1).await;
        let set = format!("UPDATE products SET status = '{status}' WHERE id = $1");
        c.sql(&c.shop, &set, product.id).await;
    }
    testkit::catalog::product(&c.runtime, other.tenant, "THEIRS", 1).await;

    let list = c
        .get("/admin/v1/products?status=active&stock=low&allow_backorder=false")
        .await;
    let listed: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, wanted);
    assert_eq!(list["total"], 2);
    assert_eq!(c.get("/admin/v1/todo").await["products_to_restock"], 2);

    let sold_out = "/admin/v1/products?q=OUT&status=active&stock=out";
    let row = &c.get(sold_out).await["items"][0];
    assert_eq!(
        (&row["low_variants"], &row["sold_out_variants"]),
        (&json!(1), &json!(1))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shops_rows_never_count(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.runtime, "todo-other").await;
    let order = c.order(&other, "confirmed", "paid").await;
    let flag = "UPDATE orders SET exception = 'duplicate_payment' WHERE id = $1";
    c.sql(&other, flag, order).await;
    c.bank_transactions(&other, &["unmatched"]).await;
    c.withdrawal(&other, "open", "2026-12-28T00:00:00Z").await;
    c.review(&other, "pending", "2026-12-19T00:00:00Z").await;
    testkit::catalog::product(&c.runtime, other.tenant, "GONE", 1).await;

    assert_eq!(
        c.get("/admin/v1/todo").await,
        json!({
            "orders_to_ship": 0, "oldest_order_at": null,
            "payment_exceptions": 0,
            "withdrawals": 0, "next_refund_due_at": null,
            "products_to_restock": 0,
            "reviews": 0, "oldest_review_at": null,
            "new_shop": true,
        })
    );
    let (status, _, _) = Call::get("/admin/v1/todo")
        .token(&c.clerk)
        .tenant(other.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_is_new_until_it_has_a_product_and_an_order(db: PgPool) {
    let c = setup(db).await;
    assert_eq!(c.get("/admin/v1/todo").await["new_shop"], true);
    c.order(&c.shop, "delivered", "paid").await;
    assert_eq!(c.get("/admin/v1/todo").await["new_shop"], false);
}
