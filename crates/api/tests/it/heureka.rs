//! Heureka's review questionnaire through the admin API: who may set it, what it shows, and the
//! orders it never gets.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::manual_orders::{Ctx, setup};

const KEY: &str = "0123456789abcdef0123456789abcdef";

async fn owner(c: &Ctx, call: Call<'_>, signed_in_s_ago: i64) -> (StatusCode, Value) {
    let mut who = claims("owner");
    who["auth_time"] = json!(now() - signed_in_s_ago);
    let token = sign(&who);
    let call = call.token(&token).tenant(c.shop.tenant);
    let (status, body, _) = call.send(&c.s).await;
    (status, body)
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_freshly_signed_in_owner_sets_it_and_the_key_is_never_shown(db: PgPool) {
    let c = setup(db).await;
    testkit::staff(&c.runtime, c.shop.tenant, "owner", "owner").await;
    let path = "/admin/v1/heureka/cz";
    let on = json!({ "key": KEY, "market_id": c.shop.cz, "enabled": true });

    for call in [Call::get("/admin/v1/heureka"), Call::put(path, on.clone())] {
        assert_eq!(c.admin(call).await.0, StatusCode::FORBIDDEN);
    }
    let (status, body) = owner(&c, Call::put(path, on.clone()), 3600).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::UNAUTHORIZED, &json!("reauth_required"))
    );
    let (status, saved) = owner(&c, Call::put(path, on.clone()), 0).await;
    assert_eq!((status, &saved["enabled"]), (StatusCode::OK, &json!(true)));
    let (status, shown) = owner(&c, Call::get("/admin/v1/heureka"), 0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(shown["items"][0]["market_id"], json!(c.shop.cz));
    assert!(!format!("{saved}{shown}").contains(KEY));
    let (status, _) = owner(&c, Call::put("/admin/v1/heureka/pl", on), 0).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_by_hand_is_not_sent(db: PgPool) {
    let c = setup(db.clone()).await;
    testkit::staff(&c.runtime, c.shop.tenant, "owner", "owner").await;
    let on = json!({ "key": KEY, "market_id": c.shop.cz, "enabled": true });
    let (status, _) = owner(&c, Call::put("/admin/v1/heureka/cz", on), 0).await;
    assert_eq!(status, StatusCode::OK);

    let order = c.order("cod");
    let (_, preview) = c.preview(&order).await;
    let total = &preview["checkout"]["totals"]["total"]["amount_minor"];
    let (status, created, _) = c.create(&order, total.as_i64().unwrap(), "hand").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let path = format!("/admin/v1/orders/{}", created["order_id"].as_str().unwrap());
    let (_, detail, _) = c.admin(Call::get(&path)).await;
    assert_eq!(detail["heureka"], Value::Null);
    let jobs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue.jobs WHERE kind = 'heureka.report'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(jobs, 0);
}
