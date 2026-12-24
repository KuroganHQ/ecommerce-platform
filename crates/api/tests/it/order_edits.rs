//! Staff change the items of an order without an invoice: the money, the stock and the payment
//! request follow.

use std::time::Duration;

use axum::http::StatusCode;
use commerce::payments::bank::{self, BankAccountInput};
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
    home: Uuid,
    staff: String,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "edit").await;
    let s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let home = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PacketaHome,
            name_i18n: [("cs".to_owned(), "Domů".to_owned())].into(),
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
    bank::configure_account(
        &mut tx,
        "t",
        None,
        shop.cz,
        &BankAccountInput {
            iban: Some("CZ6508000000192000145399".into()),
            bic: None,
            account_name: Some("Demo s.r.o.".into()),
            fio_token: None,
            clear_fio_token: false,
            account_id: None,
        },
    )
    .await
    .unwrap();
    for kind in [MethodKind::BankTransfer, MethodKind::Cod] {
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
        home,
        staff: sign(&claims("employee")),
        _jwks: jwks,
    }
}

impl Ctx {
    async fn sf(&self, call: Call<'_>) -> (Value, axum::response::Response) {
        let (status, body, res) = call
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.cz.to_string())
            .header("x-shop-origin", self.shop.origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.s)
            .await;
        assert!(status.is_success(), "{status} {body}");
        (body, res)
    }

    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.staff)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    /// A shopper orders `quantity` pieces of the first variant.
    async fn place(&self, method: &str, quantity: i32) -> Uuid {
        let (_, res) = self.sf(Call::post("/storefront/v1/cart", json!({}))).await;
        let shop_token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        self.sf(Call::post(
            "/storefront/v1/cart/lines",
            json!({"variant_id": self.shop.variants[0], "quantity": quantity}),
        )
        .header("x-cart-token", shop_token.clone()))
            .await;
        let (body, _) = self
            .sf(Call::post("/storefront/v1/cart/handoff", json!({}))
                .header("x-cart-token", shop_token))
            .await;
        let (body, _) = self
            .sf(Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": body["token"]}),
            ))
            .await;
        let cart = body["cart_token"].as_str().unwrap().to_owned();
        let mut view = Value::Null;
        for (path, body) in [
            ("contact", json!({"email": "jana@example.test"})),
            (
                "addresses",
                json!({"billing": {"name": "Jana", "street": "Dlouhá 12", "city": "Praha",
                                   "postal_code": "110 00", "country": "CZ"}}),
            ),
            ("shipping", json!({"method_id": self.home})),
            ("payment", json!({"method": method})),
        ] {
            let path = format!("/storefront/v1/checkout/{path}");
            view = self
                .sf(Call::put(&path, body).header("x-cart-token", cart.clone()))
                .await
                .0;
        }
        self.sf(Call::post(
            "/storefront/v1/checkout/place-order",
            json!({
                "version": view["cart"]["version"],
                "total_minor": view["totals"]["total"]["amount_minor"],
                "accept_terms": true, "accept_withdrawal": true,
            }),
        )
        .header("x-cart-token", cart)
        .key(&Uuid::now_v7().to_string()))
            .await;
        let (_, orders) = self.admin(Call::get("/admin/v1/orders")).await;
        orders["items"][0]["id"].as_str().unwrap().parse().unwrap()
    }

    async fn order(&self, id: Uuid) -> Value {
        let (status, body) = self
            .admin(Call::get(&format!("/admin/v1/orders/{id}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn preview(&self, id: Uuid, changes: &Value) -> (StatusCode, Value) {
        self.admin(Call::post(
            &format!("/admin/v1/orders/{id}/edits/preview"),
            changes.clone(),
        ))
        .await
    }

    /// Confirms `changes` with the totals staff were shown.
    async fn confirm(
        &self,
        id: Uuid,
        changes: &Value,
        shown: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let body = json!({
            "changes": changes,
            "old_total_minor": shown["old_total"]["amount_minor"],
            "new_total_minor": shown["new_total"]["amount_minor"],
        });
        self.admin(Call::post(&format!("/admin/v1/orders/{id}/edits"), body).key(key))
            .await
    }

    /// Reserved pieces of both variants.
    async fn reserved(&self) -> [i32; 2] {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let mut out = [0; 2];
        for (n, v) in out.iter_mut().zip(self.shop.variants) {
            *n = commerce::inventory::get(&mut tx, v).await.unwrap().reserved;
        }
        out
    }
}

/// `[quantity, unit price, total]` of every line of an order.
fn lines(order: &Value) -> Vec<[i64; 3]> {
    order["order"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            [
                l["quantity"].as_i64().unwrap(),
                l["unit_price"]["amount_minor"].as_i64().unwrap(),
                l["total"]["amount_minor"].as_i64().unwrap(),
            ]
        })
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_added_item_raises_the_bank_transfer_and_reserves_stock(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer", 1).await;
    let before = c.order(id).await;
    assert_eq!(c.reserved().await, [1, 0]);

    let changes = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 2}]});
    let (status, shown) = c.preview(id, &changes).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["old_total"]["amount_minor"], 20_800);
    assert_eq!(shown["new_total"]["amount_minor"], 50_600);
    assert_eq!(shown["difference"]["amount_minor"], 29_800);
    assert_eq!(c.order(id).await["order"], before["order"]);
    assert_eq!(c.reserved().await, [1, 0]);

    let (status, body) = c.confirm(id, &changes, &shown, "k1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = c.order(id).await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900], [2, 14_900, 29_800]]);
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(c.reserved().await, [1, 2]);
    let (old, new) = (
        &before["order"]["payment"]["bank_transfer"],
        &after["order"]["payment"]["bank_transfer"],
    );
    assert_eq!(new["amount"]["amount_minor"], 50_600);
    assert_eq!(new["variable_symbol"], old["variable_symbol"]);
    assert_ne!(new["qr_svg"], old["qr_svg"]);
}
