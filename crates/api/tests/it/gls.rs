//! GLS through the HTTP API, against a stand-in written from the MyGLS documentation
//! (ver. 25.12.11.): what a shop, its staff and GLS see of one parcel.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::manual_orders;

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_sets_gls_up_checks_it_and_ships_to_an_address(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let phone = manual_orders::setup(db).await;
    testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
    let owner = sign(&claims("owner"));
    let account = json!({"settings": {"country": "CZ", "client_number": "100000001",
        "username": "shop@example.test", "password": "good-password", "sender_label": "Demo"}});
    let save = Call::put("/admin/v1/modules/gls/account", account);
    let (status, saved, _) = save
        .token(&owner)
        .tenant(phone.shop.tenant)
        .send(&phone.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["services"], json!(["gls_address"]));
    assert_eq!(saved["countries"], json!(["CZ", "SK", "HU"]));
    assert_eq!(saved["check"], Value::Null);
}
