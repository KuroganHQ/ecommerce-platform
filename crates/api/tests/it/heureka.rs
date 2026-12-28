use axum::http::StatusCode;
use commerce::heureka::{self, Heureka};
use platform::crypto::SecretBox;
use platform::http::SafeClient;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::checkout;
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

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_in_the_account_stops_a_guest_order_of_the_same_address(db: PgPool) {
    let c = checkout::setup(db).await;
    let token = sign(&claims("owner"));
    let on = json!({ "key": KEY, "market_id": c.shop.cz, "enabled": true });
    let call = Call::put("/admin/v1/heureka/cz", on).token(&token);
    let (status, body, _) = call.tenant(c.shop.tenant).send(&c.s).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let email = "jana@example.test";
    let path = "/storefront/v1/customer/magic-link";
    c.call(Call::post(path, json!({ "email": email }))).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let mail: String =
        sqlx::query_scalar("SELECT body_text FROM email_messages WHERE template = 'magic_link'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    drop(tx);
    let link = &mail.split("token=").nth(1).unwrap()[..64];
    let path = "/storefront/v1/customer/magic-link/consume";
    let (_, _, res) = c.call(Call::post(path, json!({ "token": link }))).await;
    let session = res.headers()["x-session-token"]
        .to_str()
        .unwrap()
        .to_owned();
    let refusal = json!({ "purposes": { "review_invites": false }, "text_version": "v1" });
    let call = Call::post("/storefront/v1/customer/consent", refusal);
    let (status, body, _) = c.call(call.header("x-customer-session", session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let cart = c.checkout_cart().await;
    let view = c.fill(&cart).await;
    assert_eq!(view["email"], json!(email));
    let mut order = checkout::Ctx::place_body(&view);
    order["heureka_refused"] = json!(false);
    let call = Call::post("/storefront/v1/checkout/place-order", order).key("guest");
    let (status, placed, _) = c.checkout(&cart, call).await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let id = placed["order_id"].as_str().unwrap();

    let http = SafeClient::new(["localhost".to_owned()]).unwrap();
    let nobody = Some("http://localhost:1".to_owned());
    let worker = Heureka::new(SecretBox::new(&[9; 32]), http, nobody);
    heureka::report(&c.runtime, &worker, c.shop.tenant, id.parse().unwrap())
        .await
        .unwrap();

    let path = format!("/admin/v1/orders/{id}");
    let call = Call::get(&path).token(&token).tenant(c.shop.tenant);
    let (_, detail, _) = call.send(&c.s).await;
    assert_eq!(detail["customer_id"], Value::Null, "a guest order");
    assert_eq!(detail["heureka"]["status"], "objected");
}
