use axum::http::StatusCode;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::home::{self, Ctx};

const BRAND: &str = "/admin/v1/brand";
const NAME: &str = "/admin/v1/brand/name";
const LOGO: &str = "/admin/v1/brand/logo";

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let c = home::setup(db, slug).await;
    testkit::staff(&c.runtime, c.shop.tenant, "boss", "admin").await;
    c
}

async fn as_user(c: &Ctx, user: &str, call: Call<'_>) -> (StatusCode, Value) {
    let (status, body, _) = call
        .token(&sign(&claims(user)))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    (status, body)
}

async fn save(c: &Ctx, uri: &str, body: Value) -> Value {
    let (status, saved) = as_user(c, "boss", Call::put(uri, body)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    saved
}

async fn storefront(c: &Ctx) -> Value {
    let (status, body, _) = Call::get("/storefront/v1/shop")
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[sqlx::test(migrations = "../../migrations")]
async fn shoppers_see_the_name_and_logo_an_admin_saves(db: PgPool) {
    let c = setup(&db, "brand-save").await;
    let logo = c.asset(c.shop.tenant, "ready").await;

    save(&c, NAME, json!({ "name": "  Nová Kočka " })).await;
    let saved = save(&c, LOGO, json!({ "logo_asset_id": logo })).await;
    assert_eq!(
        saved,
        json!({ "name": "Nová Kočka", "logo_asset_id": logo, "logo_in_shop": true })
    );

    let shop = storefront(&c).await;
    assert_eq!(shop["name"], "Nová Kočka");
    assert_eq!(shop["seo"]["title"], "Nová Kočka");
    assert_eq!(shop["logo"]["src"], "/media/x/640.jpeg");
    assert_eq!(shop["logo"]["alt"], "Nová Kočka");

    save(&c, LOGO, json!({ "logo_asset_id": null })).await;
    assert_eq!(storefront(&c).await["logo"], Value::Null);
}
