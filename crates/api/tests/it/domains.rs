//! `/admin/v1/domains`: who may do what, and what another shop learns.

use std::time::Duration;

use api::AppState;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{Call, X_A, claims, jwk, jwks_server, now, sign, state};

const LIST: &str = "/admin/v1/domains";
const HOST: &str = "/admin/v1/domains/www.lnen.cz";

async fn shop(db: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let (tenant, market) = testkit::tenant(db, slug).await;
    for role in ["owner", "admin", "staff"] {
        testkit::staff(db, tenant, &format!("{role}-{slug}"), role).await;
    }
    (tenant, market)
}

async fn send(s: &AppState, user: &Value, tenant: Uuid, call: Call<'_>) -> (u16, Value) {
    let token = sign(user);
    let (status, body, _) = call.token(&token).tenant(tenant).send(s).await;
    (status.as_u16(), body)
}

async fn refusal(s: &AppState, user: &str, tenant: Uuid, call: Call<'_>) -> (u16, String) {
    let (status, body) = send(s, &claims(user), tenant, call).await;
    (status, body["code"].as_str().unwrap_or_default().to_owned())
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_owner_changes_domains(owner: PgPool) {
    let db = testkit::runtime_pool(&owner, 4).await;
    let (a, market) = shop(&db, "a").await;
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let s = state(db.clone(), &jwks, Duration::ZERO);
    let www = json!({ "market_id": market, "hostname": "WWW.Lnen.cz" });
    let check = format!("{HOST}/check");
    let main = format!("{HOST}/main");

    let (status, added) = send(&s, &claims("owner-a"), a, Call::post(LIST, www.clone())).await;
    assert_eq!(status, 201, "{added}");
    assert_eq!(
        (added["hostname"].as_str(), added["state"].as_str()),
        (Some("www.lnen.cz"), Some("waiting_dns"))
    );
    let names: Vec<&str> = added["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "_commerce-verification.www.lnen.cz",
            "www.lnen.cz",
            "checkout.www.lnen.cz"
        ]
    );

    for user in ["admin-a", "staff-a"] {
        let (status, list) = send(&s, &claims(user), a, Call::get(LIST)).await;
        assert_eq!((status, list["items"].as_array().unwrap().len()), (200, 1));
        for call in [
            Call::post(LIST, www.clone()),
            Call::post(&check, json!({})),
            Call::post(&main, json!({})),
            Call::delete(HOST),
        ] {
            assert_eq!(
                refusal(&s, user, a, call).await,
                (403, "insufficient_role".into())
            );
        }
    }
    let mut stale = claims("owner-a");
    stale["auth_time"] = json!(now() - 16 * 60);
    for call in [
        Call::post(LIST, www),
        Call::post(&main, json!({})),
        Call::delete(HOST),
    ] {
        assert_eq!(send(&s, &stale, a, call).await.0, 401);
    }

    let bare = json!({ "market_id": market, "hostname": "lnen.cz" });
    for (call, expected) in [
        (Call::post(&main, json!({})), (409, "domain_not_ready")),
        (Call::post(&check, json!({})), (429, "checked_just_now")),
        (Call::post(LIST, bare), (422, "bare_domain")),
    ] {
        let (status, code) = refusal(&s, "owner-a", a, call).await;
        assert_eq!((status, code.as_str()), expected);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shops_domain_is_out_of_reach(owner: PgPool) {
    let db = testkit::runtime_pool(&owner, 4).await;
    let (a, market_a) = shop(&db, "a").await;
    let (b, market_b) = shop(&db, "b").await;
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let s = state(db.clone(), &jwks, Duration::ZERO);
    let add = |market: Uuid| json!({ "market_id": market, "hostname": "www.lnen.cz" });
    assert_eq!(
        refusal(&s, "owner-a", a, Call::post(LIST, add(market_a)))
            .await
            .0,
        201
    );
    for call in [
        Call::post(&format!("{HOST}/check"), json!({})),
        Call::post(&format!("{HOST}/main"), json!({})),
        Call::delete(HOST),
        Call::post(LIST, add(market_a)),
    ] {
        assert_eq!(refusal(&s, "owner-b", b, call).await.0, 404);
    }

    // Unproven, the name is still free to type in; proven by A, B is told that and nothing else.
    assert_eq!(
        refusal(&s, "owner-b", b, Call::post(LIST, add(market_b)))
            .await
            .0,
        201
    );
    let mut tx = tenant_tx(&db, a).await.unwrap();
    sqlx::query("UPDATE platform.domains SET verified_at = now() WHERE tenant_id = $1")
        .bind(a)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (_, list) = send(&s, &claims("owner-b"), b, Call::get(LIST)).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["unavailable"], true);
    assert_eq!(refusal(&s, "owner-b", b, Call::delete(HOST)).await.0, 204);
    let (status, refused) = send(&s, &claims("owner-b"), b, Call::post(LIST, add(market_b))).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (409, Some("domain_unavailable"))
    );
    for told in [list.to_string(), refused.to_string()] {
        assert!(!told.contains(&a.to_string()), "{told}");
    }
}
