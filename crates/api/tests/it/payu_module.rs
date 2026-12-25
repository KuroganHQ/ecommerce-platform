use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use commerce::checkout::Settings;
use commerce::payments::Payments;
use commerce::payments::payu::PayU;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::carrier_modules::{Ctx, code, setup};
use crate::common::*;

const SECRET: &str = "0123456789abcdef0123456789abcdef";
const KEY: &str = "fedcba9876543210fedcba9876543210";
const REFUSED: &str = "ffffffffffffffffffffffffffffffff";

async fn stand_in() -> String {
    let token = |body: String| async move {
        if body.contains(REFUSED) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(Json(json!({"access_token": "t", "token_type": "bearer"})))
    };
    let methods = || async { Json(json!({"payByLinks": []})) };
    let router = axum::Router::new()
        .route(
            "/pl/standard/user/oauth/authorize",
            axum::routing::post(token),
        )
        .route("/api/v2_1/paymethods", axum::routing::get(methods));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn payu_at(c: &mut Ctx, url: &str) {
    c.s.checkout = Arc::new(Settings {
        payments: Payments {
            payu: Some(PayU::new(url, None).unwrap()),
            ..c.s.checkout.payments.clone()
        },
        packeta: None,
    });
}

async fn payu_setup(db: PgPool) -> Ctx {
    let mut c = setup(db).await;
    payu_at(&mut c, &stand_in().await);
    c
}

fn eur(secret: &str) -> Value {
    json!({"eur_pos_id": "145227", "eur_client_secret": secret, "eur_second_key": KEY})
}

fn with_czk(mut account: Value, secret: &str) -> Value {
    account["czk_pos_id"] = json!("300");
    account["czk_client_secret"] = json!(secret);
    account["czk_second_key"] = json!(KEY);
    account
}

#[sqlx::test(migrations = "../../migrations")]
async fn payu_is_set_up_checked_and_switched_on_like_a_carrier(db: PgPool) {
    let mut c = payu_setup(db).await;
    assert_eq!(
        code(&c.switch("payu", true).await),
        (409, "carrier_not_configured")
    );

    let (status, saved) = c.save("payu", with_czk(eur(SECRET), REFUSED)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let shown = json!({"eur_pos_id": "145227", "czk_pos_id": "300"});
    assert_eq!(
        (&saved["settings"], &saved["check"]),
        (&shown, &Value::Null)
    );
    let not_checked = (409, "carrier_not_checked");
    assert_eq!(code(&c.switch("payu", true).await), not_checked);
    let refused = c.check("payu").await;
    assert_eq!(
        (&refused["result"], &refused["part"]),
        (&json!("refused"), &json!("CZK"))
    );
    assert_eq!(code(&c.switch("payu", true).await), not_checked);

    let corrected =
        json!({"eur_pos_id": "145227", "czk_pos_id": "300", "czk_client_secret": SECRET});
    assert_eq!(c.save("payu", corrected).await.0, StatusCode::OK);
    let passed = c.check("payu").await;
    assert_eq!(
        (&passed["result"], &passed["part"]),
        (&json!("passed"), &Value::Null)
    );
    let (status, on) = c.switch("payu", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));

    payu_at(&mut c, "http://127.0.0.1:1");
    let silent = c.check("payu").await;
    assert_eq!(
        (&silent["result"], &silent["part"]),
        (&json!("unreachable"), &Value::Null)
    );
    assert_eq!(c.module("payu").await["enabled"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn saving_one_currency_leaves_the_others_and_an_emptied_one_goes(db: PgPool) {
    let c = payu_setup(db).await;
    c.save("payu", eur(SECRET)).await;
    c.save("payu", with_czk(json!({}), SECRET)).await;
    let (status, saved) = c.save("payu", eur(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let both = json!({"eur_pos_id": "145227", "czk_pos_id": "300"});
    assert_eq!(saved["settings"], both);
    assert_eq!(c.check("payu").await["result"], "passed");

    let mut all_typed = with_czk(eur(SECRET), SECRET);
    all_typed["czk_pos_id"] = json!("");
    for part in ["pos_id", "client_secret", "second_key"] {
        all_typed[format!("pln_{part}")] = json!(if part == "pos_id" { "7" } else { KEY });
    }
    let (status, saved) = c.save("payu", all_typed).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let left = json!({"eur_pos_id": "145227", "pln_pos_id": "7"});
    assert_eq!(saved["settings"], left);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_form_never_touches_what_somebody_else_stored(db: PgPool) {
    let c = payu_setup(db).await;
    let packeta = |label: &str| json!({"api_password": SECRET, "sender_label": label});
    let czk =
        |pos: &str| json!({"czk_pos_id": pos, "czk_client_secret": SECRET, "czk_second_key": KEY});
    c.save("payu", with_czk(eur(SECRET), SECRET)).await;
    c.save("packeta", packeta("Demo")).await;
    for (module, theirs, ours) in [
        ("payu", czk("301"), json!({"czk_pos_id": ""})),
        ("payu", czk("302"), czk("303")),
        ("payu", json!({"czk_pos_id": ""}), czk("304")),
        ("payu", czk("305"), json!({"eur_pos_id": "145227"})),
        ("packeta", packeta("Theirs"), packeta("Ours")),
    ] {
        let opened = c.module(module).await["account_version"].clone();
        c.check(module).await;
        let same = &c.module(module).await["account_version"];
        assert_eq!(*same, opened, "a check changes no account");
        let (status, stored) = c.save_from(module, theirs, &opened).await;
        assert_eq!(status, StatusCode::OK, "{stored}");
        let old = c.save_from(module, ours, &opened).await;
        assert_eq!(code(&old), (409, "carrier_account_changed"), "{module}");
        assert_eq!(c.module(module).await, stored);
    }
    let opened = c.module("payu").await["account_version"].clone();
    c.admin(Call::delete("/admin/v1/modules/payu/account"))
        .await;
    let gone = c.save_from("payu", eur(SECRET), &opened).await;
    assert_eq!(code(&gone), (409, "carrier_account_changed"));
    let after = c.module("payu").await;
    assert_eq!(
        (&after["set_up"], &after["account_version"]),
        (&json!(false), &Value::Null)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn payus_secrets_are_sealed_and_never_shown(db: PgPool) {
    let c = payu_setup(db).await;
    let (_, saved) = c.save("payu", eur(SECRET)).await;
    let mut seen = vec![saved.to_string()];
    c.check("payu").await;
    let wrong = c
        .save(
            "payu",
            json!({"eur_pos_id": "1", "eur_client_secret": SECRET}),
        )
        .await;
    assert_eq!(code(&wrong), (422, "invalid_carrier_account"));
    assert_eq!(
        wrong.1["field"], "eur_second_key",
        "a new POS needs both secrets"
    );
    seen.push(wrong.1.to_string());
    for path in ["/admin/v1/modules", "/admin/v1/audit-log"] {
        let (status, body) = c.admin(Call::get(path)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        seen.push(body.to_string());
    }
    for body in seen {
        assert!(!body.contains(SECRET) && !body.contains(KEY), "{body}");
    }

    let mut tx = platform::db::tenant_tx(&c.s.db, c.shop.tenant)
        .await
        .unwrap();
    let (sealed, sender): (Vec<u8>, String) =
        sqlx::query_as("SELECT credentials, sender_label FROM carrier_accounts")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        sender, "payu",
        "the version before reads this column as always filled"
    );
    let aad = format!("carrier:{}:payu", c.shop.tenant);
    let opened = SecretBox::new(&[5; 32])
        .open(&sealed, aad.as_bytes())
        .unwrap();
    let opened: Value = serde_json::from_slice(&opened).unwrap();
    assert_eq!(opened, json!({"Payu": eur(SECRET)}));
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_customer_can_choose_payu_yet_and_carriers_stay_as_they_are(db: PgPool) {
    let c = payu_setup(db).await;
    let account = json!({"api_password": SECRET, "sender_label": "Demo"});
    c.save("packeta", account).await;
    c.check("packeta").await;
    c.switch("packeta", true).await;
    let before = c.module("packeta").await;
    c.save("payu", eur(SECRET)).await;
    c.check("payu").await;
    assert_eq!(c.switch("payu", true).await.0, StatusCode::OK);
    assert_eq!(c.module("packeta").await, before);

    let methods = format!("/admin/v1/markets/{}/payment-methods", c.shop.cz);
    let (status, offered) = c.admin(Call::get(&methods)).await;
    assert_eq!(status, StatusCode::OK, "{offered}");
    assert!(!offered.to_string().contains("payu"), "{offered}");
    let payu = format!("{methods}/payu");
    let on = Call::put(&payu, json!({"enabled": true}));
    assert!(c.admin(on).await.0.is_client_error());
}

#[sqlx::test(migrations = "../../migrations")]
async fn disconnecting_a_module_deletes_its_account_and_switches_it_off(db: PgPool) {
    let c = payu_setup(db).await;
    c.save("payu", eur(SECRET)).await;
    c.check("payu").await;
    c.switch("payu", true).await;
    let gone = c
        .admin(Call::delete("/admin/v1/modules/payu/account"))
        .await;
    assert_eq!(gone.0, StatusCode::NO_CONTENT);
    let payu = c.module("payu").await;
    assert_eq!(
        (&payu["set_up"], &payu["enabled"]),
        (&json!(false), &json!(false))
    );
    for key in ["stripe", "cod", "nobody"] {
        let path = format!("/admin/v1/modules/{key}/account");
        assert_eq!(
            c.admin(Call::delete(&path)).await.0,
            StatusCode::NOT_FOUND,
            "{key}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_admin_with_a_fresh_login_changes_payu(db: PgPool) {
    let c = payu_setup(db.clone()).await;
    let runtime = testkit::runtime_pool(&db, 2).await;
    testkit::staff(&runtime, c.shop.tenant, "employee", "staff").await;
    let mut stale = claims("owner");
    stale["auth_time"] = json!(now() - 16 * 60);
    for (token, status) in [
        (sign(&claims("employee")), StatusCode::FORBIDDEN),
        (sign(&stale), StatusCode::UNAUTHORIZED),
    ] {
        for call in [
            Call::put(
                "/admin/v1/modules/payu/account",
                json!({"settings": eur(SECRET)}),
            ),
            Call::post("/admin/v1/modules/payu/check", json!({})),
            Call::put("/admin/v1/modules/payu/enabled", json!({"enabled": true})),
            Call::delete("/admin/v1/modules/payu/account"),
        ] {
            let (got, body, _) = call.token(&token).tenant(c.shop.tenant).send(&c.s).await;
            assert_eq!(got, status, "{body}");
        }
    }
    assert_eq!(c.module("payu").await["set_up"], false);
}
