//! Buying for a company through the checkout API: the identity on the order and the VAT
//! decision.

use std::time::Duration;

use axum::http::StatusCode;
use commerce::payments::{MethodKind, PaymentMethodInput};
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

/// A Czech VAT payer selling to Slovakia in EUR.
struct Ctx {
    s: api::AppState,
    shop: Shop,
    home: Uuid,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let home = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.sk,
            carrier: Carrier::Ppl,
            name_i18n: [("sk".to_owned(), "PPL".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 390,
            free_over_minor: None,
            weight_tiers: vec![],
            cod_allowed: false,
            cod_fee_minor: 0,
            active: true,
            position: 0,
        },
    )
    .await
    .unwrap()
    .id;
    commerce::payments::configure(
        &mut tx,
        "t",
        &s.checkout.payments,
        shop.sk,
        MethodKind::Fake,
        &PaymentMethodInput {
            enabled: true,
            name_i18n: Default::default(),
            timeout_minutes: None,
            position: 0,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Ctx {
        s,
        shop,
        home,
        _jwks: jwks,
    }
}

fn slovak_company() -> Value {
    json!({"registration_number": "50123456", "tax_number": "2120123456",
           "vat_number": "SK2120123456"})
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        call.header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.sk.to_string())
            .header("x-shop-origin", self.shop.sk_origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.s)
            .await
    }

    async fn checkout_cart(&self, quantity: i32) -> String {
        let (_, _, res) = self
            .call(Call::post("/storefront/v1/cart", json!({})))
            .await;
        let shop_token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        let (status, body, _) = self
            .call(
                Call::post(
                    "/storefront/v1/cart/lines",
                    json!({"variant_id": self.shop.variants[0], "quantity": quantity}),
                )
                .header("x-cart-token", shop_token.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body, _) = self
            .call(
                Call::post("/storefront/v1/cart/handoff", json!({}))
                    .header("x-cart-token", shop_token),
            )
            .await;
        let (_, body, _) = self
            .call(Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": body["token"]}),
            ))
            .await;
        body["cart_token"].as_str().unwrap().to_owned()
    }

    async fn step(&self, cart: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/storefront/v1/checkout/{path}");
        let (status, body, _) = self
            .call(Call::put(&path, body).header("x-cart-token", cart.to_owned()))
            .await;
        (status, body)
    }

    async fn addresses(&self, cart: &str, company: Option<Value>) -> (StatusCode, Value) {
        let mut body = json!({"billing": {"name": "Eva Kováčová", "company": "Vzor s.r.o.",
            "street": "Hlavná 1", "city": "Bratislava", "postal_code": "811 01",
            "country": "SK"}});
        if let Some(company) = company {
            body["company"] = company;
        }
        self.step(cart, "addresses", body).await
    }

    /// Every step filled in; returns the final view.
    async fn fill(&self, cart: &str, company: Option<Value>) -> Value {
        let (status, body) = self
            .step(cart, "contact", json!({"email": "eva@example.test"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.addresses(cart, company).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .step(cart, "shipping", json!({"method_id": self.home}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.step(cart, "payment", json!({"method": "fake"})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn place(&self, cart: &str, view: &Value, key: &str) -> (StatusCode, Value) {
        let body = json!({
            "version": view["cart"]["version"],
            "total_minor": view["totals"]["total"]["amount_minor"],
            "accept_terms": true,
            "accept_withdrawal": true,
        });
        let (status, body, _) = self
            .call(
                Call::post("/storefront/v1/checkout/place-order", body)
                    .key(key)
                    .header("x-cart-token", cart.to_owned()),
            )
            .await;
        (status, body)
    }

    async fn order(&self, placed: &Value) -> Value {
        let token = placed["confirmation_url"]
            .as_str()
            .unwrap()
            .trim_start_matches("/o/");
        let (status, body, _) = self
            .call(Call::get(&format!("/storefront/v1/orders/{token}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_slovak_company_keeps_its_three_numbers_on_the_order(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(1).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    assert_eq!(
        c.order(&placed).await["company"],
        json!({"country": "SK", "name": "Vzor s.r.o.", "registration_number": "50123456",
               "tax_number": "2120123456", "vat_number": "SK2120123456"})
    );
}
