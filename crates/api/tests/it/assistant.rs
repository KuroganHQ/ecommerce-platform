use std::time::Duration;

use axum::http::StatusCode;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

const ACCESS: &str = "/admin/v1/assistant-access";
const LINK: &str = "/storefront/v1/cart/link";
const OPENED: &str = "/storefront/v1/flows/assistant-cart?token=";
const RESTORE: &str = "/storefront/v1/flows/restore-cart";

struct Ctx {
    s: api::AppState,
    shop: Shop,
    other: Shop,
    runtime: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    testkit::staff(&runtime, shop.tenant, "boss", "admin").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn at(
        &self,
        shop: &Shop,
        market: Uuid,
        call: Call<'_>,
        cart: Option<&str>,
    ) -> (StatusCode, Value, Option<String>) {
        let mut call = call
            .header("x-storefront-token", shop.token.clone())
            .header("x-market", market.to_string())
            .header("x-shop-origin", shop.origin_of(market).as_str());
        if let Some(cart) = cart {
            call = call.header("x-cart-token", cart.to_owned());
        }
        let (status, body, res) = call.send(&self.s).await;
        let token = res
            .headers()
            .get("x-cart-token")
            .map(|v| v.to_str().unwrap().to_owned());
        (status, body, token)
    }

    async fn cz(&self, call: Call<'_>, cart: &str) -> (StatusCode, Value) {
        let (status, body, _) = self.at(&self.shop, self.shop.cz, call, Some(cart)).await;
        (status, body)
    }

    async fn cart(&self) -> String {
        let new = Call::post("/storefront/v1/cart", json!({}));
        let (status, _, token) = self.at(&self.shop, self.shop.cz, new, None).await;
        assert_eq!(status, StatusCode::CREATED);
        token.unwrap()
    }

    async fn filled(&self) -> String {
        let cart = self.cart().await;
        let line = json!({ "variant_id": self.shop.variants[0], "quantity": 2 });
        let (status, body) = self
            .cz(Call::post("/storefront/v1/cart/lines", line), &cart)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        cart
    }

    async fn link(&self, cart: &str) -> String {
        let (status, body) = self.cz(Call::post(LINK, json!({})), cart).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let url = body["url"].as_str().unwrap();
        url.strip_prefix("http://checkout.shop.localhost:8080/restore-cart?token=")
            .or_else(|| url.strip_prefix("https://checkout.shop.localhost/restore-cart?token="))
            .unwrap_or_else(|| panic!("the shop's own checkout address: {url}"))
            .to_owned()
    }

    async fn staff(&self, user: &str, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&sign(&claims(user)))
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn row(&self, sql: &'static str) -> bool {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let answer = sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        answer
    }

    async fn resolved(&self) -> Value {
        let (status, body, _) = Call::get("/internal/v1/resolve?host=shop.localhost")
            .token(SERVICE_TOKEN)
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["assistant_access"].clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cart_link_opens_a_copy_once_and_tells_the_assistant_nothing(db: PgPool) {
    let c = setup(db).await;
    let cart = c.filled().await;
    let (_, before) = c.cz(Call::get("/storefront/v1/cart"), &cart).await;
    let token = c.link(&cart).await;

    let read = format!("{OPENED}{token}");
    let look = || Call::get(&read);
    let (status, body, _) = c.at(&c.other, c.other.cz, look(), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another shop: {body}");
    for _ in 0..2 {
        let (status, body, _) = c.at(&c.shop, c.shop.cz, look(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let cart = &body["cart"];
        assert_eq!(cart["total"], before["total"], "looking uses nothing");
        for field in ["variant_id", "quantity"] {
            assert_eq!(cart["lines"][0][field], before["lines"][0][field]);
        }
    }

    let open = || Call::post(RESTORE, json!({ "token": token }));
    let (status, body, _) = c.at(&c.other, c.other.cz, open(), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another shop: {body}");
    let (status, body, _) = c.at(&c.shop, c.shop.sk, open(), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another market: {body}");

    let (status, body, _) = c.at(&c.shop, c.shop.cz, open(), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shopper = body["cart_token"].as_str().unwrap().to_owned();
    let (status, body, _) = c.at(&c.shop, c.shop.cz, open(), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the second opening: {body}");
    let (status, body, _) = c.at(&c.shop, c.shop.cz, look(), None).await;
    assert_eq!((status, &body["cart"]), (StatusCode::OK, &Value::Null));

    let (status, checkout) = c.cz(Call::get("/storefront/v1/checkout"), &shopper).await;
    assert_eq!(status, StatusCode::OK, "{checkout}");
    assert_eq!(checkout["cart"]["item_count"], 2);
    let (status, body) = c
        .cz(
            Call::put(
                "/storefront/v1/checkout/contact",
                json!({ "email": "shopper@example.cz" }),
            ),
            &shopper,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = c.cz(Call::get("/storefront/v1/checkout"), &cart).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, after) = c.cz(Call::get("/storefront/v1/cart"), &cart).await;
    assert_eq!(after, before, "the assistant's cart does not follow");
    let apart = c
        .row("SELECT count(*) = 2 AND bool_and(source_cart_id IS NULL) FROM carts")
        .await;
    assert!(apart, "an order would empty a cart it came from");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cart_link_is_short_lived_and_needs_goods(db: PgPool) {
    let c = setup(db).await;
    let empty = c.cart().await;
    let (status, body) = c.cz(Call::post(LINK, json!({})), &empty).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cart_empty"))
    );

    let cart = c.filled().await;
    for (shop, market, what) in [
        (&c.other, c.other.cz, "another shop"),
        (&c.shop, c.shop.sk, "another market"),
    ] {
        let (status, body, _) = c
            .at(shop, market, Call::post(LINK, json!({})), Some(&cart))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{what}: {body}");
    }

    let token = c.link(&cart).await;
    let soon = c
        .row(
            "SELECT expires_at BETWEEN now() + interval '55 minutes' AND now() + interval '61 minutes'
             FROM flow_restore_tokens",
        )
        .await;
    assert!(soon);
    let expired = c
        .row(
            "UPDATE flow_restore_tokens SET expires_at = now() - interval '1 second'
             RETURNING expires_at < now()",
        )
        .await;
    assert!(expired);
    let open = Call::post(RESTORE, json!({ "token": token }));
    let (status, body, _) = c.at(&c.shop, c.shop.cz, open, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "expired: {body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_reminder_link_is_not_an_assistants_cart(db: PgPool) {
    let c = setup(db).await;
    let cart = c.filled().await;
    let token = c.link(&cart).await;
    let reminder = c
        .row("UPDATE flow_restore_tokens SET from_assistant = DEFAULT RETURNING true")
        .await;
    assert!(reminder);
    let read = format!("{OPENED}{token}");
    let (status, body, _) = c.at(&c.shop, c.shop.cz, Call::get(&read), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn setting_a_variant_ends_on_that_number(db: PgPool) {
    let c = setup(db).await;
    let cart = c.cart().await;
    let path = format!("/storefront/v1/cart/variants/{}", c.shop.variants[0]);
    let set = |quantity: i32| c.cz(Call::put(&path, json!({ "quantity": quantity })), &cart);

    let ((first, a), (second, b)) = tokio::join!(set(2), set(2));
    assert_eq!((first, second), (StatusCode::OK, StatusCode::OK), "{a} {b}");
    let (_, now) = c.cz(Call::get("/storefront/v1/cart"), &cart).await;
    assert_eq!(now["item_count"], 2, "{now}");

    let (_, body) = set(1).await;
    assert_eq!(body["item_count"], 1);
    for quantity in [-1, 1000] {
        let (status, body) = set(quantity).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid_quantity"))
        );
    }
    for _ in 0..2 {
        let (status, body) = set(0).await;
        assert_eq!((status, &body["lines"]), (StatusCode::OK, &json!([])));
    }

    let unknown = format!("/storefront/v1/cart/variants/{}", Uuid::nil());
    let (status, body) = c
        .cz(Call::put(&unknown, json!({ "quantity": 1 })), &cart)
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("unknown_variant"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_merchant_switches_assistants_off_and_on(db: PgPool) {
    let c = setup(db).await;
    assert_eq!(c.resolved().await, json!(true), "on until switched off");
    let (status, body) = c.staff("clerk", Call::get(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["published"], false, "no theme is live yet");
    let addresses: Vec<_> = body["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let url = a["url"].as_str().unwrap();
            let path = url.split_once(".localhost").unwrap();
            (
                a["locale"].as_str().unwrap(),
                path.0.split("//").nth(1).unwrap(),
                path.1.ends_with("/_p/mcp"),
            )
        })
        .collect();
    assert_eq!(addresses, [("cs", "shop", true), ("sk", "shop-sk", true)]);

    let switch = |on: bool| Call::put(ACCESS, json!({ "enabled": on }));
    let (status, body) = c.staff("clerk", switch(false)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = c.staff("boss", switch(false)).await;
    assert_eq!((status, &body["enabled"]), (StatusCode::OK, &json!(false)));
    assert_eq!(c.resolved().await, json!(false));
    let (_, body) = c.staff("boss", switch(true)).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(c.resolved().await, json!(true));
}
