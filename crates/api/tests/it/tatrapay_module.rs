use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;

use crate::carrier_modules::setup;

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_enters_its_access_to_tatrapay(db: PgPool) {
    let c = setup(db).await;
    let account = json!({"client_id": "l7demo", "client_secret": "not-shown-again"});
    let (status, saved) = c.save("tatrapay", account).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"client_id": "l7demo"}));
    assert_eq!(saved["set_up"], true);
}
