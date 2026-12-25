use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

use crate::carrier_modules::setup;

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_enters_its_access_to_paypal(db: PgPool) {
    let c = setup(db).await;
    let account = json!({"client_id": "shop", "client_secret": "not-shown-again"});
    let (status, saved) = c.save("paypal", account).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "shop"}));
    assert_eq!(saved["set_up"], true);
}
