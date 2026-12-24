use std::time::Duration;

use axum::http::StatusCode;
use commerce::payments::{MethodKind, PaymentMethodInput};
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    runtime: PgPool,
    pickup: Uuid,
    employee: String,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "phone").await;
    let s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let pickup = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PacketaPickup,
            name_i18n: [("cs".to_owned(), "Zásilkovna".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 7900,
            free_over_minor: None,
            weight_tiers: vec![],
            cod_allowed: true,
            cod_fee_minor: 3900,
            active: true,
            position: 0,
            counter_recording_confirmed: false,
        },
    )
    .await
    .unwrap()
    .id;
    for kind in [
        MethodKind::Stripe,
        MethodKind::BankTransfer,
        MethodKind::Cod,
    ] {
        commerce::payments::configure(
            &mut tx,
            "t",
            &s.checkout.payments,
            shop.cz,
            kind,
            &PaymentMethodInput {
                enabled: Some(true),
                position: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    testkit::staff(&runtime, shop.tenant, "employee", "staff").await;
    Ctx {
        s,
        shop,
        runtime,
        pickup,
        employee: sign(&claims("employee")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        call.token(&self.employee)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await
    }

    fn order(&self, payment: &str) -> Value {
        json!({
            "market_id": self.shop.cz,
            "lines": [{"variant_id": self.shop.variants[0], "quantity": 2}],
            "contact": {"email": "jana@example.test", "phone": "+420 777 123 456"},
            "addresses": {"billing": {"name": "Jana Nováková", "street": "Dlouhá 12",
                "city": "Praha", "postal_code": "110 00", "country": "CZ"}},
            "shipping": {"method_id": self.pickup, "pickup_point": {"id": "1234",
                "name": "Z-BOX Praha 1", "street": "Dlouhá 1", "city": "Praha",
                "zip": "110 00", "country": "CZ"}},
            "payment": {"method": payment},
        })
    }

    async fn create(
        &self,
        order: &Value,
        total_minor: i64,
        key: &str,
    ) -> (StatusCode, Value, axum::response::Response) {
        let body = json!({"order": order, "total_minor": total_minor, "currency": "CZK"});
        self.admin(Call::post("/admin/v1/orders", body).key(key))
            .await
    }

    async fn detail(&self, created: &Value) -> Value {
        let path = format!("/admin/v1/orders/{}", created["order_id"].as_str().unwrap());
        let (status, body, _) = self.admin(Call::get(&path)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_delivery_taken_by_phone_is_confirmed_at_once(db: PgPool) {
    let c = setup(db).await;
    let (status, created, _) = c.create(&c.order("cod"), 37_600, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let detail = c.detail(&created).await;
    let order = &detail["order"];
    assert_eq!(order["status"], "confirmed");
    assert_eq!(order["payment"]["expires_at"], Value::Null);
    assert_eq!(order["total"]["amount_minor"], 37_600);
    assert_eq!(order["shipping"]["pickup_point"]["id"], "1234");
    assert_eq!(order["email"], "jana@example.test");
}
