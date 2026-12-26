use std::time::Duration;

use axum::http::StatusCode;
use commerce::catalog::products::ProductStatus;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::raw_order;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    runtime: PgPool,
    tenant: Uuid,
    owner: String,
    _jwks: Jwks,
}

async fn staffed(runtime: PgPool, tenant: Uuid) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    testkit::staff(&runtime, tenant, "owner", "owner").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        runtime,
        tenant,
        owner: sign(&claims("owner")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> Value {
        let (status, body, _) = call
            .token(&self.owner)
            .tenant(self.tenant)
            .send(&self.s)
            .await;
        assert!(status.is_success(), "{status}: {body}");
        body
    }

    async fn steps(&self) -> Vec<Value> {
        let todo = self.call(Call::get("/admin/v1/todo")).await;
        todo["first_steps"].as_array().unwrap().clone()
    }

    async fn gap(&self, kind: &str) -> Value {
        let steps = self.steps().await;
        let step = steps.iter().find(|s| s["kind"] == kind);
        step.unwrap_or_else(|| panic!("no step {kind}: {steps:?}"))["gap"].clone()
    }

    async fn sql(&self, statement: &str, id: Uuid) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.tenant)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn offer(&self, market: Uuid, method: &str) {
        let uri = format!("/admin/v1/markets/{market}/payment-methods/{method}");
        self.call(Call::put(&uri, json!({ "enabled": true }))).await;
    }

    async fn deliver(&self, market: Uuid, carrier: &str, cash: bool) -> Uuid {
        let method = json!({
            "market_id": market, "carrier": carrier, "name_i18n": { "cs": carrier },
            "price_minor": 0, "cod_allowed": cash, "counter_recording_confirmed": true,
        });
        let made = self.call(Call::post("/admin/v1/shipping-methods", method));
        made.await["id"].as_str().unwrap().parse().unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_empty_shop_is_led_step_by_step_until_it_can_sell(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, cz) = testkit::tenant(&runtime, "empty").await;
    let c = staffed(runtime, tenant).await;

    let shape: Vec<_> = c
        .steps()
        .await
        .iter()
        .map(|s| json!([s["kind"], s["need"], s["gap"]]))
        .collect();
    assert_eq!(
        shape,
        [
            json!(["product", "checkout", "price_list"]),
            json!(["payment", "checkout", "payment"]),
            json!(["delivery", "checkout", "delivery"]),
            json!(["company", "law", "company"]),
            json!(["legal_pages", "law", "legal_pages"]),
            json!(["brand", "recommended", "logo"]),
            json!(["domain", "recommended", "domain"]),
        ]
    );

    let list = json!({ "code": "cz", "name": "Ceny", "currency": "CZK", "market_ids": [cz] });
    let list = c.call(Call::post("/admin/v1/price-lists", list)).await;
    let list: Uuid = list["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(c.gap("product").await, "product");

    let mut draft = testkit::catalog::product_input("MUG", 1);
    draft.status = ProductStatus::Draft;
    let product = testkit::catalog::create(&c.runtime, tenant, &draft).await;
    let variant = product.variants[0].id;
    let step = c.steps().await[0].clone();
    assert_eq!(step["gap"], "product_draft");
    assert_eq!(step["product_id"], json!(product.id));

    let publish = json!({ "ids": [product.id], "status": "active" });
    c.call(Call::post("/admin/v1/products/status", publish))
        .await;
    assert_eq!(c.gap("product").await, "product_not_for_sale", "no price");
    testkit::pricing::set_prices(&c.runtime, tenant, list, &[(variant, 25_000)]).await;
    assert_eq!(c.gap("product").await, "product_not_for_sale", "no stock");
    let stock = format!("/admin/v1/inventory/{variant}/adjustments");
    c.call(Call::post(&stock, json!({ "on_hand": 3 })).key("first"))
        .await;
    let step = c.steps().await[0].clone();
    assert_eq!(step["gap"], "manufacturer");
    assert_eq!(step["product_id"], json!(product.id));
    c.sql(
        r#"UPDATE products SET gpsr = '{"manufacturer": {"name": "Dílna", "address": "Brno"}}'
           WHERE id = $1"#,
        product.id,
    )
    .await;
    assert_eq!(c.gap("product").await, Value::Null);

    c.offer(cz, "fake").await;
    assert_eq!(c.gap("payment").await, "payment_test_only");
    c.offer(cz, "cod").await;
    assert_eq!(c.gap("payment").await, "cash_without_delivery");
    let parcel = c.deliver(cz, "ppl", true).await;
    assert_eq!(c.gap("delivery").await, "carrier_off");
    assert_eq!(c.gap("payment").await, "cash_without_delivery");
    c.sql(
        "INSERT INTO enabled_carriers (tenant_id, carrier)
         SELECT tenant_id, carrier FROM shipping_methods WHERE id = $1",
        parcel,
    )
    .await;
    assert_eq!(c.gap("delivery").await, Value::Null);
    assert_eq!(c.gap("payment").await, Value::Null);

    let company = json!({
        "company_name": "Dílna s.r.o.", "company_id": "12345678", "street": "Dlouhá 1",
        "city": "Brno", "postal_code": "602 00", "country": "CZ", "email": "info@dilna.test",
    });
    c.call(Call::put("/admin/v1/legal-entity", company)).await;
    assert_eq!(c.gap("company").await, "tax");
    let tax = json!({
        "establishment_country": "CZ", "vat_payer": false, "vat_id": null, "sk_ic_dph": null,
        "distance_sales_mode": "destination",
    });
    c.call(Call::put("/admin/v1/tax-profile", tax)).await;
    assert_eq!(c.gap("company").await, Value::Null);

    c.call(Call::post("/admin/v1/legal/templates/install", json!({})))
        .await;
    assert_eq!(c.gap("legal_pages").await, "legal_pages_draft");
    assert_eq!(c.steps().await.len(), 7, "nothing to try out yet");
    c.sql(
        "UPDATE pages SET status = 'published', published_at = now() WHERE tenant_id = $1",
        tenant,
    )
    .await;

    let left: Vec<_> = c
        .steps()
        .await
        .into_iter()
        .filter(|s| !s["gap"].is_null())
        .map(|s| json!([s["kind"], s["need"], s["gap"]]))
        .collect();
    assert_eq!(
        left,
        [
            json!(["brand", "recommended", "logo"]),
            json!(["domain", "recommended", "domain"]),
            json!(["test_order", "recommended", "test_order"]),
        ]
    );

    c.sql(
        "INSERT INTO assets (tenant_id, status, key) VALUES ($1, 'ready', 'logo')",
        tenant,
    )
    .await;
    c.sql(
        "INSERT INTO email_settings (tenant_id, logo_asset_id, logo_in_shop)
         SELECT tenant_id, id, true FROM assets WHERE tenant_id = $1",
        tenant,
    )
    .await;
    assert_eq!(c.gap("brand").await, Value::Null);

    c.sql(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id)
         SELECT 'www.dilna.test', tenant_id, id FROM markets WHERE id = $1",
        cz,
    )
    .await;
    assert_eq!(c.gap("domain").await, "domain_waiting");
    c.sql(
        "UPDATE platform.domains SET verified_at = now(), certificate_at = now()
         WHERE market_id = $1",
        cz,
    )
    .await;
    assert_eq!(c.gap("domain").await, Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_test_order_ticks_its_step_and_a_real_order_ends_the_steps_for_good(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "orders").await;
    let c = staffed(runtime, shop.tenant).await;
    let paid_with = async |method: &str| {
        let id = raw_order(&c.runtime, &shop, shop.cz, "CZK", 12_900, 1, "confirmed").await;
        let statement = format!("UPDATE orders SET payment_method = '{method}' WHERE id = $1");
        c.sql(&statement, id).await;
        id
    };

    paid_with("fake").await;
    paid_with("stripe").await;
    assert!(
        !c.steps().await.is_empty(),
        "the simulated gateways take no money"
    );

    let real = paid_with("bank_transfer").await;
    assert_eq!(c.steps().await, Vec::<Value>::new());
    c.sql("UPDATE orders SET status = 'cancelled' WHERE id = $1", real)
        .await;
    assert_eq!(c.steps().await, Vec::<Value>::new());
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_market_has_to_sell_and_the_step_names_the_one_that_does_not(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "markets").await;
    let other = testkit::storefront::shop(&runtime, "markets-other").await;
    let c = staffed(runtime, shop.tenant).await;
    c.offer(shop.cz, "cod").await;
    c.deliver(shop.cz, "personal_pickup", true).await;
    for kind in ["payment", "delivery"] {
        let steps = c.steps().await;
        let step = steps.iter().find(|s| s["kind"] == kind).unwrap();
        assert_eq!(step["gap"], kind);
        assert_eq!(
            step["market"],
            json!({ "id": shop.sk, "name": "Slovensko" })
        );
    }
    c.deliver(shop.sk, "personal_pickup", true).await;
    c.offer(shop.sk, "cod").await;
    assert_eq!(c.gap("payment").await, Value::Null);
    assert_eq!(c.gap("delivery").await, Value::Null);

    let (status, _, _) = Call::get("/admin/v1/todo")
        .token(&c.owner)
        .tenant(other.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    testkit::staff(&c.runtime, other.tenant, "owner", "owner").await;
    let (_, theirs, _) = Call::get("/admin/v1/todo")
        .token(&c.owner)
        .tenant(other.tenant)
        .send(&c.s)
        .await;
    let gaps: Vec<_> = theirs["first_steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["gap"].clone())
        .collect();
    assert_eq!(gaps[1..3], [json!("payment"), json!("delivery")]);
}
