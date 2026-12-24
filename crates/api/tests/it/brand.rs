use axum::http::StatusCode;
use commerce::notifications::brand::Brand;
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

#[sqlx::test(migrations = "../../migrations")]
async fn an_email_logo_from_before_shows_in_the_shop_only_once_it_is_saved_again(db: PgPool) {
    let c = setup(&db, "brand-email").await;
    let logo = c.asset(c.shop.tenant, "ready").await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("INSERT INTO email_settings (tenant_id, logo_asset_id) VALUES ($1, $2)")
        .bind(c.shop.tenant)
        .bind(logo)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let emails = email_brand(&c).await;
    assert!(emails.logo_url.is_some());

    assert_eq!(storefront(&c).await["logo"], Value::Null);
    let (status, brand) = as_user(&c, "clerk", Call::get(BRAND)).await;
    assert_eq!(status, StatusCode::OK, "{brand}");
    assert_eq!(brand["logo_asset_id"], json!(logo));
    assert_eq!(brand["logo_in_shop"], false);

    save(&c, LOGO, json!({ "logo_asset_id": logo })).await;
    assert_eq!(storefront(&c).await["logo"]["src"], "/media/x/640.jpeg");
    assert_eq!(email_brand(&c).await, emails);
}

async fn email_brand(c: &Ctx) -> Brand {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    Brand::load(&mut tx, "https://shop.example".into())
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_admins_change_the_brand_and_only_to_a_name_and_a_picture_of_the_shop(db: PgPool) {
    let c = setup(&db, "brand-rules").await;
    let other = testkit::storefront::shop(&c.runtime, "brand-other").await;
    let before = storefront(&c).await;
    let mine = c.asset(c.shop.tenant, "ready").await;

    for (uri, body) in [
        (NAME, json!({ "name": "Jiný" })),
        (LOGO, json!({ "logo_asset_id": mine })),
    ] {
        let (status, _) = as_user(&c, "clerk", Call::put(uri, body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
    for asset in [
        c.asset(other.tenant, "ready").await,
        c.asset(c.shop.tenant, "processing").await,
        Uuid::now_v7(),
    ] {
        let body = json!({ "logo_asset_id": asset });
        let (status, body) = as_user(&c, "boss", Call::put(LOGO, body)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "invalid_logo");
    }
    for name in ["  ".to_owned(), "x".repeat(201)] {
        let (status, body) = as_user(&c, "boss", Call::put(NAME, json!({ "name": name }))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "invalid_name");
    }
    let after = storefront(&c).await;
    assert_eq!(after["name"], before["name"]);
    assert_eq!(after["logo"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_name_leaves_the_emails_already_sent_alone(db: PgPool) {
    let c = setup(&db, "brand-sent").await;
    save(&c, NAME, json!({ "name": "Stará Kočka" })).await;
    subscribe(&c, "a@example.com").await;
    save(&c, NAME, json!({ "name": "Nová Kočka" })).await;
    subscribe(&c, "b@example.com").await;

    let (status, body) = as_user(&c, "boss", Call::get("/admin/v1/emails")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let subject = |to: &str| {
        let items = body["items"].as_array().unwrap();
        let sent = items.iter().find(|m| m["to_email"] == to).unwrap();
        sent["subject"].as_str().unwrap().to_owned()
    };
    assert!(subject("a@example.com").contains("Stará Kočka"));
    assert!(subject("b@example.com").contains("Nová Kočka"));
}

async fn subscribe(c: &Ctx, email: &str) {
    let call = Call::post(
        "/storefront/v1/newsletter/subscribe",
        json!({ "email": email }),
    );
    let (status, body, _) = call
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&c.s)
        .await;
    assert!(status.is_success(), "{body}");
}
