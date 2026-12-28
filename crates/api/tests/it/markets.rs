use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{Call, X_A, claims, jwk, jwks_server, now, sign, state};

const LIST: &str = "/admin/v1/markets";

#[sqlx::test(migrations = "../../migrations")]
async fn an_admin_corrects_every_field_of_a_market(owner: PgPool) {
    let db = testkit::runtime_pool(&owner, 4).await;
    let (tenant, market) = testkit::tenant(&db, "a").await;
    let (other, _) = testkit::tenant(&db, "b").await;
    testkit::staff(&db, tenant, "admin-a", "admin").await;
    testkit::staff(&db, tenant, "staff-a", "staff").await;
    testkit::staff(&db, other, "owner-b", "owner").await;
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let s = state(db.clone(), &jwks, Duration::ZERO);
    let uri = format!("{LIST}/{market}");
    let send = async |user: &Value, tenant, call: Call<'_>| {
        let token = sign(user);
        let (status, body, _) = call.token(&token).tenant(tenant).send(&s).await;
        (status.as_u16(), body)
    };
    let admin = claims("admin-a");
    let change = json!({
        "name": " Slovensko ", "country_codes": ["SK", "CZ"], "currency": "EUR",
        "default_locale": "sk", "locales": ["sk", "en"]
    });

    let (status, changed) = send(&admin, tenant, Call::patch(&uri, change.clone())).await;
    assert_eq!(status, 200, "{changed}");
    let (_, list) = send(&admin, tenant, Call::get(LIST)).await;
    let shown = &list["items"][0];
    assert_eq!(&changed, shown);
    for (field, expected) in [
        ("name", json!("Slovensko")),
        ("country_codes", json!(["SK", "CZ"])),
        ("currency", json!("EUR")),
        ("default_locale", json!("sk")),
        ("locales", json!(["sk", "en"])),
        ("code", json!("cz")),
        ("is_default", json!(true)),
        ("has_orders", json!(false)),
    ] {
        assert_eq!(shown[field], expected, "{field}");
    }

    let (status, renamed) = send(
        &admin,
        tenant,
        Call::patch(&uri, json!({ "name": "SK a CZ" })),
    )
    .await;
    assert_eq!((status, &renamed["name"]), (200, &json!("SK a CZ")));
    assert_eq!(renamed["locales"], json!(["sk", "en"]));

    let (_, log) = send(&admin, tenant, Call::get("/admin/v1/audit-log?limit=1")).await;
    let entry = &log["items"][0];
    assert_eq!(
        (&entry["action"], &entry["actor"]),
        (&json!("market.updated"), &json!("admin-a"))
    );

    for (body, code) in [
        (json!({ "locales": [] }), "invalid_locales"),
        (json!({ "locales": ["en"] }), "invalid_default_locale"),
        (json!({ "default_locale": "cs" }), "invalid_default_locale"),
        (json!({ "name": " " }), "invalid_name"),
        (json!({ "country_codes": [] }), "invalid_country_codes"),
        (json!({ "code": "sk" }), "invalid_body"),
    ] {
        let (status, refused) = send(&admin, tenant, Call::patch(&uri, body)).await;
        assert_eq!((status, refused["code"].as_str()), (422, Some(code)));
    }

    let mut stale = claims("admin-a");
    stale["auth_time"] = json!(now() - 16 * 60);
    for (user, tenant, expected) in [
        (&claims("staff-a"), tenant, 403),
        (&stale, tenant, 401),
        (&claims("owner-b"), other, 404),
    ] {
        let (status, _) = send(user, tenant, Call::patch(&uri, change.clone())).await;
        assert_eq!(status, expected);
    }
}
