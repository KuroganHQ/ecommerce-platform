use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

const DRAFT: &str = "/admin/v1/home/draft";
const PUBLISH: &str = "/admin/v1/home/publish";

struct Ctx {
    s: api::AppState,
    shop: Shop,
    clerk: String,
}

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(db, 4).await;
    let shop = testkit::storefront::shop(&runtime, slug).await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime, &jwks, Duration::from_secs(30)),
        shop,
        clerk: sign(&claims("clerk")),
    }
}

impl Ctx {
    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.clerk)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn hero(&self, market: Uuid) -> Value {
        let (status, body, _) = Call::get("/storefront/v1/pages/home")
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", market.to_string())
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["hero"].clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn shoppers_see_the_hero_once_staff_publish_the_draft(db: PgPool) {
    let c = setup(&db, "home-publish").await;
    let before = c.hero(c.shop.cz).await;

    let hero = json!({
        "title": {"cs": "Zimní výprodej", "sk": "Zimný výpredaj"},
        "cta": {"cs": "Vybrat si"},
    });
    let (status, body) = c.admin(Call::put(DRAFT, json!({ "hero": hero }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(c.hero(c.shop.cz).await, before, "a draft is not live");

    let (status, body) = c.admin(Call::post(PUBLISH, json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cz = c.hero(c.shop.cz).await;
    assert_eq!(cz["title"], "Zimní výprodej");
    assert_eq!(cz["cta"]["label"], "Vybrat si");
    assert_eq!(cz["subtitle"], before["subtitle"], "an empty field");
    assert_eq!(cz["image"], before["image"]);
    assert_eq!(c.hero(c.shop.sk).await["title"], "Zimný výpredaj");
}
