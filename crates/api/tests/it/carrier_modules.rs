use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;
use crate::manual_orders;

const GOOD: &str = "0123456789abcdef0123456789abcdef";
const WRONG: &str = "ffffffffffffffffffffffffffffffff";

pub(crate) struct Ctx {
    pub(crate) s: api::AppState,
    pub(crate) shop: Shop,
    owner: String,
    _jwks: Jwks,
}

async fn carrier_stand_in() -> String {
    let packeta = |body: String| async move {
        let fault = |name: &str| {
            format!("<response><status>fault</status><fault>{name}</fault></response>")
        };
        let ok =
            |xml: &str| format!("<response><status>ok</status><result>{xml}</result></response>");
        if !body.contains(&format!("<apiPassword>{GOOD}</apiPassword>")) {
            return fault("IncorrectApiPasswordFault");
        }
        if body.starts_with("<createPacket>") {
            let cash = if body.contains("<cod>") {
                "CASH"
            } else {
                "PAID"
            };
            return ok(&format!("<id>2000000001</id><barcode>{cash}</barcode>"));
        }
        if !body.contains("<packetId>2000000001</packetId>") {
            return fault("PacketIdFault");
        }
        if body.starts_with("<packetLabelPdf>") {
            return ok("JVBERi0xLjQ=");
        }
        ok("<statusCode>2</statusCode><codeText>arrived</codeText>")
    };
    let ppl_token = |body: String| async move {
        if body.contains("client_secret=good-secret") {
            Ok(axum::Json(
                json!({"access_token": "ppl-token", "expires_in": 1800}),
            ))
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    };
    let ppl_batch = |axum::Json(body): axum::Json<Value>| async move {
        let cash = &body["shipments"][0]["cashOnDelivery"];
        let batch = if cash.is_null() { "PAID" } else { "CASH" };
        let location = format!("/shipment/batch/{batch}");
        (StatusCode::CREATED, [("location", location)])
    };
    let ppl_parcel = |axum::extract::Path(cash): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap| async move {
        let host = headers["host"].to_str().unwrap().to_owned();
        axum::Json(
            json!({"items": [{"shipmentNumber": cash, "importState": "Complete",
                                     "labelUrl": format!("http://{host}/ppl/label")}]}),
        )
    };
    let router = axum::Router::new()
        .route("/packeta", axum::routing::post(packeta))
        .route("/ppl/login/getAccessToken", axum::routing::post(ppl_token))
        .route("/ppl/shipment/batch", axum::routing::post(ppl_batch))
        .route("/ppl/shipment/batch/{cash}", axum::routing::get(ppl_parcel))
        .route("/ppl/label", axum::routing::get(async || "%PDF-1.4"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn carriers_at(url: &str) -> commerce::carriers::Carriers {
    commerce::carriers::Carriers::new(
        format!("{url}/packeta"),
        format!("{url}/validate"),
        format!("{url}/ppl"),
        format!("{url}/gls/COUNTRY"),
        format!("{url}/inpost"),
        format!("{url}/dpd-cz"),
        Some(Arc::new(SecretBox::new(&[5; 32]))),
    )
    .unwrap()
}

fn account(password: &str) -> Value {
    json!({"api_password": password, "sender_label": "Demo"})
}

pub(crate) fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    let (status, body) = answer;
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

pub(crate) async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "modules").await;
    let mut s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    s.carriers = Some(carriers_at(&carrier_stand_in().await));
    testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
    let c = Ctx {
        s,
        shop,
        owner: sign(&claims("owner")),
        _jwks: jwks,
    };
    for carrier in ["packeta", "ppl"] {
        let path = format!("/admin/v1/modules/{carrier}/account");
        assert_eq!(c.admin(Call::delete(&path)).await.0, StatusCode::NO_CONTENT);
    }
    c
}

impl Ctx {
    pub(crate) async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .token(&self.owner)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        (status, body)
    }

    pub(crate) async fn module(&self, key: &str) -> Value {
        let (status, body) = self.admin(Call::get("/admin/v1/modules")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap();
        items.iter().find(|m| m["key"] == key).unwrap().clone()
    }

    /// A save from a form that was opened when the account had this version.
    pub(crate) async fn save_from(
        &self,
        carrier: &str,
        settings: Value,
        version: &Value,
    ) -> (StatusCode, Value) {
        let path = format!("/admin/v1/modules/{carrier}/account");
        let body = json!({"settings": settings, "account_version": version});
        self.admin(Call::put(&path, body)).await
    }

    pub(crate) async fn save(&self, carrier: &str, settings: Value) -> (StatusCode, Value) {
        let path = format!("/admin/v1/modules/{carrier}/account");
        self.admin(Call::put(&path, json!({ "settings": settings })))
            .await
    }

    pub(crate) async fn check(&self, carrier: &str) -> Value {
        let path = format!("/admin/v1/modules/{carrier}/check");
        let (status, body) = self.admin(Call::post(&path, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["check"].clone()
    }

    pub(crate) async fn switch(&self, carrier: &str, on: bool) -> (StatusCode, Value) {
        let path = format!("/admin/v1/modules/{carrier}/enabled");
        self.admin(Call::put(&path, json!({ "enabled": on }))).await
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_carrier_is_switched_on_only_after_a_passed_check_of_its_present_account(db: PgPool) {
    let c = setup(db).await;
    let packeta = c.module("packeta").await;
    assert_eq!(packeta["group"], "delivery");
    assert_eq!(
        packeta["services"],
        json!(["packeta_pickup", "packeta_home"])
    );
    assert_eq!(packeta["set_up"], false);
    assert_eq!(packeta["check"], Value::Null);
    assert_eq!(packeta["enabled"], false);
    let not_checked = (409, "carrier_not_checked");
    assert_eq!(
        code(&c.switch("packeta", true).await),
        (409, "carrier_not_configured")
    );

    let (status, saved) = c.save("packeta", account(WRONG)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["set_up"], true);
    assert_eq!(code(&c.switch("packeta", true).await), not_checked);
    assert_eq!(c.check("packeta").await["result"], "refused");
    assert_eq!(code(&c.switch("packeta", true).await), not_checked);

    c.save("packeta", account(GOOD)).await;
    let check = c.check("packeta").await;
    assert_eq!(check["result"], "passed");
    assert!(check["at"].is_string());
    let (status, on) = c.switch("packeta", true).await;
    assert_eq!((status, &on["enabled"]), (StatusCode::OK, &json!(true)));

    c.switch("packeta", false).await;
    c.save("packeta", account(WRONG)).await;
    assert_eq!(c.module("packeta").await["check"], Value::Null);
    assert_eq!(code(&c.switch("packeta", true).await), not_checked);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_account_is_saved_from_the_described_fields_and_keeps_its_secrets_to_itself(db: PgPool) {
    let c = setup(db).await;
    let ppl = c.module("ppl").await;
    let fields: Vec<_> = ppl["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["key"].as_str().unwrap(), f["secret"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        fields,
        [
            ("client_id", true),
            ("client_secret", true),
            ("sender_label", false)
        ]
    );
    let full = json!({"client_id": "shop-id", "client_secret": "good-secret",
                      "sender_label": "Demo"});
    let (status, saved) = c.save("ppl", full).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"sender_label": "Demo"}));
    assert_eq!(c.check("ppl").await["result"], "passed");

    let renamed = json!({"client_id": "", "sender_label": "Renamed"});
    let (status, saved) = c.save("ppl", renamed).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"sender_label": "Renamed"}));
    assert_eq!(saved["check"], Value::Null);
    assert_eq!(c.check("ppl").await["result"], "passed", "the stored keys");

    let mut tx = platform::db::tenant_tx(&c.s.db, c.shop.tenant)
        .await
        .unwrap();
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT credentials FROM carrier_accounts")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let aad = format!("carrier:{}:ppl", c.shop.tenant);
    let opened = SecretBox::new(&[5; 32])
        .open(&sealed, aad.as_bytes())
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&opened).unwrap(),
        json!({"Ppl": {"client_id": "shop-id", "client_secret": "good-secret"}}),
        "as the version before the modules reads it"
    );

    for path in ["/admin/v1/modules", "/admin/v1/audit-log"] {
        let (status, body) = c.admin(Call::get(path)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body = body.to_string();
        assert!(!body.contains("good-secret") && !body.contains("shop-id"));
    }
    for (field, wrong) in [
        (
            json!("client_id"),
            json!({"client_id": "a b c", "client_secret": "good-secret", "sender_label": "Demo"}),
        ),
        (
            json!("client_secret"),
            json!({"client_id": "shop-id", "client_secret": "short", "sender_label": "Demo"}),
        ),
        (
            json!("sender_label"),
            json!({"client_id": "shop-id", "client_secret": "good-secret", "sender_label": " "}),
        ),
        (
            Value::Null,
            json!({"api_password": GOOD, "sender_label": "Demo"}),
        ),
    ] {
        let answer = c.save("ppl", wrong).await;
        assert_eq!(code(&answer), (422, "invalid_carrier_account"));
        assert_eq!(answer.1["field"], field, "the form shows it there");
    }
    let not_hexadecimal = c.save("packeta", account(&"z".repeat(32))).await;
    assert_eq!(not_hexadecimal.1["field"], "api_password");
    let first_without_a_secret = c.save("packeta", json!({"sender_label": "Demo"})).await;
    assert_eq!(
        code(&first_without_a_secret),
        (422, "invalid_carrier_account")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_tells_a_refusal_from_a_carrier_that_does_not_answer(db: PgPool) {
    let mut c = setup(db).await;
    let ppl = |secret: &str| {
        json!({"client_id": "shop-id", "client_secret": secret,
                                     "sender_label": "Demo"})
    };
    c.save("ppl", ppl("good-secret")).await;
    assert_eq!(c.check("ppl").await["result"], "passed");
    c.save("ppl", ppl("wrong-secret")).await;
    assert_eq!(c.check("ppl").await["result"], "refused");
    c.save("ppl", ppl("good-secret")).await;
    c.save("packeta", account(GOOD)).await;
    c.s.carriers = Some(carriers_at("http://127.0.0.1:1"));
    for carrier in ["ppl", "packeta"] {
        let check = c.check(carrier).await;
        assert_eq!(check["result"], "unreachable");
        assert!(check["at"].is_string());
        assert_eq!(
            code(&c.switch(carrier, true).await),
            (409, "carrier_not_checked")
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_changed_account_keeps_the_carrier_on_and_has_to_be_checked_again(db: PgPool) {
    let c = setup(db).await;
    c.save("packeta", account(GOOD)).await;
    c.check("packeta").await;
    c.switch("packeta", true).await;
    let (status, saved) = c.save("packeta", account(WRONG)).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["enabled"], true, "sales go on");
    assert_eq!(saved["check"], Value::Null, "to be checked again");
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_admin_with_a_fresh_login_changes_carriers_of_their_own_shop(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let c = setup(db).await;
    let other = testkit::storefront::shop(&runtime, "neighbour").await;
    testkit::staff(&runtime, c.shop.tenant, "employee", "staff").await;
    testkit::staff(&runtime, other.tenant, "neighbour", "owner").await;
    let employee = sign(&claims("employee"));
    let mut stale = claims("owner");
    stale["auth_time"] = json!(now() - 16 * 60);
    let stale = sign(&stale);
    let changes = || {
        [
            Call::put(
                "/admin/v1/modules/packeta/account",
                json!({"settings": account(GOOD)}),
            ),
            Call::post("/admin/v1/modules/packeta/check", json!({})),
            Call::put(
                "/admin/v1/modules/packeta/enabled",
                json!({"enabled": true}),
            ),
        ]
    };
    for (token, status) in [
        (&employee, StatusCode::FORBIDDEN),
        (&stale, StatusCode::UNAUTHORIZED),
    ] {
        for call in changes() {
            let (got, body, _) = call.token(token).tenant(c.shop.tenant).send(&c.s).await;
            assert_eq!(got, status, "{body}");
        }
    }
    let list = Call::get("/admin/v1/modules").token(&employee);
    let (status, _, _) = list.tenant(c.shop.tenant).send(&c.s).await;
    assert_eq!(status, StatusCode::OK);

    c.save("packeta", account(GOOD)).await;
    c.check("packeta").await;
    c.switch("packeta", true).await;
    c.switch("packeta", false).await;
    let neighbour = sign(&claims("neighbour"));
    let (_, body, _) = Call::get("/admin/v1/modules")
        .token(&neighbour)
        .tenant(other.tenant)
        .send(&c.s)
        .await;
    for m in body["items"].as_array().unwrap() {
        assert_eq!(m["settings"], json!({}));
        assert_eq!(m["check"], Value::Null);
        assert_eq!(m["enabled"], m["group"] == "delivery", "as before");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn payu_stands_among_the_payment_methods_with_its_fields_by_currency(db: PgPool) {
    let c = setup(db).await;
    let (_, list) = c.admin(Call::get("/admin/v1/modules")).await;
    let items = list["items"].as_array().unwrap();
    let payu = items.iter().find(|m| m["key"] == "payu");
    let payu = payu.expect("PayU is a module");
    assert_eq!(payu["group"], "payment");
    assert_eq!(payu["countries"], json!(["SK", "CZ", "PL"]));
    assert_eq!(payu["currencies"], json!(["EUR", "CZK", "PLN"]));
    let fields: Vec<_> = payu["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let text = |name: &str| f[name].as_str().unwrap();
            (text("group"), text("key"), f["secret"] == json!(true))
        })
        .collect();
    assert_eq!(
        fields[..3],
        [
            ("EUR", "eur_pos_id", false),
            ("EUR", "eur_client_secret", true),
            ("EUR", "eur_second_key", true),
        ]
    );
    assert_eq!((fields.len(), fields[8].0), (9, "PLN"));
    assert_eq!(
        (&payu["set_up"], &payu["enabled"]),
        (&json!(false), &json!(false))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn payment_methods_are_in_the_list_and_cannot_be_changed_there(db: PgPool) {
    let c = setup(db).await;
    let cod = c.module("cod").await;
    assert_eq!(cod["group"], "payment");
    assert_eq!(
        (&cod["set_up"], &cod["enabled"]),
        (&json!(true), &json!(false))
    );
    for method in ["stripe", "bank_transfer", "cod"] {
        let m = c.module(method).await;
        let has = |list: &str, code: &str| m[list].as_array().unwrap().contains(&json!(code));
        assert!(has("countries", "PL") && has("currencies", "PLN"), "{m}");
        assert!(has("countries", "HU") && has("currencies", "HUF"), "{m}");
        assert!(!has("currencies", "BGN"), "no market pays in it any more");
    }
    assert_eq!(c.module("stripe").await["set_up"], false);
    assert_eq!(c.module("bank_transfer").await["set_up"], false);

    let market = c.shop.cz;
    let bank = format!("/admin/v1/markets/{market}/bank-account");
    let iban = json!({"iban": "CZ6508000000192000145399", "account_name": "Demo s.r.o."});
    let (status, body) = c.admin(Call::put(&bank, iban)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let on = format!("/admin/v1/markets/{market}/payment-methods/bank_transfer");
    let (status, body) = c.admin(Call::put(&on, json!({"enabled": true}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let bank = c.module("bank_transfer").await;
    assert_eq!(
        (&bank["set_up"], &bank["enabled"]),
        (&json!(true), &json!(true))
    );

    assert_eq!(c.switch("cod", true).await.0, StatusCode::NOT_FOUND);
    assert_eq!(c.save("stripe", json!({})).await.0, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn packeta_never_gets_the_phone_of_the_billing_address(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let mut phone = manual_orders::setup(db).await;
    let asked = Arc::new(Mutex::new(String::new()));
    let heard = asked.clone();
    let packeta = move |body: String| async move {
        let result = if body.starts_with("<createPacket>") {
            *heard.lock().unwrap() = body;
            "<id>2000000001</id><barcode>Z2000000001</barcode>"
        } else {
            "JVBERi0xLjQ="
        };
        format!("<response><status>ok</status><result>{result}</result></response>")
    };
    let router = axum::Router::new().route("/packeta", axum::routing::post(packeta));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    phone.s.carriers = Some(carriers_at(&url));
    testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
    let owner = sign(&claims("owner"));
    let tenant = phone.shop.tenant;
    let admin = async |call: Call<'_>| {
        let (status, body, _) = call.token(&owner).tenant(tenant).send(&phone.s).await;
        (status, body)
    };
    let settings = json!({"settings": account(GOOD)});
    let save = Call::put("/admin/v1/modules/packeta/account", settings);
    assert_eq!(admin(save).await.0, StatusCode::OK);

    let mut order = phone.order("cod");
    order["contact"]["phone"] = Value::Null;
    order["addresses"]["billing"]["phone"] = json!("+420 777 123 456");
    let (_, preview) = phone.preview(&order).await;
    let total = preview["checkout"]["totals"]["total"]["amount_minor"].as_i64();
    let (status, body, _) = phone.create(&order, total.unwrap(), "packeta").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = format!("/admin/v1/orders/{}", body["order_id"].as_str().unwrap());
    let corrected = json!({"name": "Jana Nová", "street": "Krátká 3", "city": "Praha",
                           "postal_code": "110 00", "country": "CZ"});
    let address = format!("{path}/shipping-address");
    let (status, body) = admin(Call::put(&address, corrected)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let shipment = format!("{path}/shipment");
    let (status, body) = admin(Call::post(&shipment, json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let asked = asked.lock().unwrap();
    assert!(asked.contains("<surname>Nová</surname>"), "{asked}");
    assert!(asked.contains("<addressId>1234</addressId>"), "{asked}");
    assert!(!asked.contains("<phone>"), "{asked}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_switched_off_carrier_serves_the_orders_placed_before(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let mut phone = manual_orders::setup(db).await;
    phone.s.carriers = Some(carriers_at(&carrier_stand_in().await));
    testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
    let owner = sign(&claims("owner"));
    let tenant = phone.shop.tenant;
    let admin = async |call: Call<'_>| {
        let (status, body, _) = call.token(&owner).tenant(tenant).send(&phone.s).await;
        (status, body)
    };
    let save = Call::put(
        "/admin/v1/modules/packeta/account",
        json!({"settings": account(GOOD)}),
    );
    assert_eq!(admin(save).await.0, StatusCode::OK);
    let order = phone.order("cod");
    let (_, preview) = phone.preview(&order).await;
    let total = preview["checkout"]["totals"]["total"]["amount_minor"]
        .as_i64()
        .unwrap();
    let mut placed = Vec::new();
    for key in ["first", "second"] {
        let (status, body, _) = phone.create(&order, total, key).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        placed.push(body["order_id"].as_str().unwrap().to_owned());
    }

    let enabled = "/admin/v1/modules/packeta/enabled";
    let (status, off) = admin(Call::put(enabled, json!({"enabled": false}))).await;
    assert_eq!((status, &off["enabled"]), (StatusCode::OK, &json!(false)));
    let (_, preview) = phone.preview(&order).await;
    assert!(!preview.to_string().contains(&phone.pickup.to_string()));
    let (status, body, _) = phone.create(&order, total, "third").await;
    assert_eq!(
        code(&(status, body)),
        (422, "unknown_shipping_method"),
        "an order by phone"
    );

    let collect = format!("/admin/v1/orders/{}/cod/collect", placed[1]);
    let paid = json!({"tender": "card", "collector": "merchant"});
    let (status, paid) = admin(Call::post(&collect, paid)).await;
    assert_eq!(status, StatusCode::OK, "{paid}");
    for (id, asked) in placed.iter().zip(["CASH", "PAID"]) {
        let shipment = format!("/admin/v1/orders/{id}/shipment");
        let (status, label) = admin(Call::post(&shipment, json!({}))).await;
        assert_eq!(status, StatusCode::CREATED, "{label}");
        assert_eq!(label["tracking_number"], asked);
    }
    let cancel = format!("/admin/v1/orders/{}/shipment", placed[1]);
    assert!(admin(Call::delete(&cancel)).await.0.is_success());
    commerce::fulfillment::track_due(
        &runtime,
        phone.s.carriers.as_ref().unwrap(),
        &phone.s.public_urls,
        10,
    )
    .await
    .unwrap();
    let (_, tracked) = admin(Call::get(&format!("/admin/v1/orders/{}", placed[0]))).await;
    assert_eq!(
        tracked["order"]["fulfillment_status"], "shipped",
        "{tracked}"
    );

    let check = Call::post("/admin/v1/modules/packeta/check", json!({}));
    assert_eq!(admin(check).await.1["check"]["result"], "passed");
    let (status, _) = admin(Call::put(enabled, json!({"enabled": true}))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body, _) = phone.create(&order, total, "fourth").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let fourth = body["order_id"].as_str().unwrap();
    let unanswered = "INSERT INTO shipments (tenant_id, order_id, carrier, status, created_by)
         SELECT tenant_id, id, 'packeta_pickup', 'creating', 't' FROM orders WHERE id = $1::uuid";
    let insert = sqlx::query(unanswered).bind(fourth);
    insert.execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let shipment = format!("/admin/v1/orders/{fourth}/shipment");
    let again = admin(Call::post(&shipment, json!({}))).await;
    assert_eq!(code(&again), (409, "label_unconfirmed"));
    assert!(again.1["detail"].as_str().unwrap().contains("portal"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_paid_in_the_shop_says_that_packeta_or_ppl_still_collects(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let mut phone = manual_orders::setup(db).await;
    phone.s.carriers = Some(carriers_at(&carrier_stand_in().await));
    testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
    let owner = sign(&claims("owner"));
    let ok = async |call: Call<'_>| {
        let call = call.token(&owner).tenant(phone.shop.tenant);
        let (status, body, _) = call.send(&phone.s).await;
        assert!(status.is_success(), "{status} {body}");
        body
    };
    let ppl = json!({"client_id": "shop-id", "client_secret": "good-secret",
                     "sender_label": "Demo"});
    for (carrier, service, account) in [
        ("packeta", "packeta_home", account(GOOD)),
        ("ppl", "ppl", ppl),
    ] {
        let path = format!("/admin/v1/modules/{carrier}/account");
        ok(Call::put(&path, json!({ "settings": account }))).await;
        let method = json!({"market_id": phone.shop.cz, "carrier": service, "cod_allowed": true,
                            "name_i18n": {"cs": carrier}, "price_minor": 9900});
        let method = ok(Call::post("/admin/v1/shipping-methods", method).key(carrier)).await;
        let mut order = phone.order("cod");
        order["shipping"] = json!({ "method_id": method["id"] });
        let (_, preview) = phone.preview(&order).await;
        let total = &preview["checkout"]["totals"]["total"];
        let minor = total["amount_minor"].as_i64().unwrap();
        let (_, placed, _) = phone.create(&order, minor, carrier).await;
        let order = format!("/admin/v1/orders/{}", placed["order_id"].as_str().unwrap());
        let shipment = format!("{order}/shipment");
        let label = async || ok(Call::post(&shipment, json!({}))).await["tracking_number"].clone();
        let told = async || ok(Call::get(&order)).await["label_cash"].clone();

        assert_eq!(label().await, "CASH");
        assert_eq!(told().await, json!({"cash": total, "too_much": false}));
        let paid = json!({"tender": "card", "collector": "merchant"});
        ok(Call::post(&format!("{order}/cod/collect"), paid)).await;
        assert_eq!(told().await, json!({"cash": total, "too_much": true}));
        ok(Call::delete(&shipment)).await;
        assert_eq!(told().await, Value::Null, "{carrier}: cancelled");
        assert_eq!(label().await, "PAID");
        assert_eq!(told().await, Value::Null, "{carrier}: the new label");
    }
}

#[sqlx::test(migrations = false)]
async fn shops_from_before_the_modules_keep_their_carriers(db: PgPool) {
    testkit::unmigrated(&db).await;
    const MODULES: i64 = 20261029004200;
    let migrator = sqlx::migrate!("../../migrations");
    let before = migrator.iter().map(|m| m.version);
    let before = before.filter(|v| *v < MODULES).max().unwrap();
    migrator.run_to(before, &db).await.unwrap();
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (with_account, _) = testkit::tenant(&runtime, "account").await;
    let (only_method, market) = testkit::tenant(&runtime, "method").await;
    let (neither, _) = testkit::tenant(&runtime, "neither").await;
    for tenant in [with_account, only_method, neither] {
        testkit::staff(&runtime, tenant, "owner", "owner").await;
    }
    let sealed = SecretBox::new(&[5; 32]).seal(
        json!({"Packeta": {"api_password": GOOD}})
            .to_string()
            .as_bytes(),
        format!("carrier:{with_account}:packeta").as_bytes(),
    );
    let mut tx = platform::db::tenant_tx(&runtime, with_account)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, public_key, sender_label,
                                       updated_by)
         VALUES ($1, 'packeta', $2, '0123456789abcdef', 'Demo', 'staff')",
    )
    .bind(with_account)
    .bind(sealed)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, only_method)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor)
         VALUES ($1, $2, 'ppl', '{}', 9900), ($1, $2, 'personal_pickup', '{}', 0)",
    )
    .bind(only_method)
    .bind(market)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    migrator.run(&db).await.unwrap();

    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let mut s = state(runtime, &jwks, Duration::from_secs(30));
    s.carriers = Some(carriers_at(&carrier_stand_in().await));
    let owner = sign(&claims("owner"));
    let modules = async |tenant: Uuid| {
        let call = Call::get("/admin/v1/modules").token(&owner).tenant(tenant);
        let (status, body, _) = call.send(&s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let of = |key: &str| {
            let items = body["items"].as_array().unwrap();
            let m = items.iter().find(|m| m["key"] == key).unwrap();
            (
                m["set_up"].as_bool().unwrap(),
                m["check"]["result"].as_str().map(str::to_owned),
                m["enabled"].as_bool().unwrap(),
            )
        };
        (of("packeta"), of("ppl"))
    };
    let off = (false, None, false);
    assert_eq!(
        modules(with_account).await,
        ((true, None, true), off.clone()),
        "nobody has asked the carrier yet"
    );
    assert_eq!(
        modules(only_method).await,
        (off.clone(), (false, None, true)),
        "its method was offered without an account"
    );
    assert_eq!(modules(neither).await, (off.clone(), off));

    let check = Call::post("/admin/v1/modules/packeta/check", json!({}));
    let (_, body, _) = check.token(&owner).tenant(with_account).send(&s).await;
    assert_eq!(body["check"]["result"], "passed", "the old account opens");
    assert_eq!(body["settings"], json!({"sender_label": "Demo"}));
}

impl Ctx {
    async fn session(&self) -> platform::db::TenantTx {
        platform::db::tenant_tx(&self.s.db, self.shop.tenant)
            .await
            .unwrap()
    }

    /// `call` runs while `first` is still open; `first` commits once `call` waits for it.
    async fn during(
        &self,
        first: platform::db::TenantTx,
        call: impl Future<Output = (StatusCode, Value)>,
    ) -> (StatusCode, Value) {
        let commit = async {
            for _ in 0..100 {
                let waiting: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                     WHERE datname = current_database() AND cardinality(pg_blocking_pids(pid)) > 0)",
                )
                .fetch_one(&self.s.db)
                .await
                .unwrap();
                if waiting {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            first.commit().await.unwrap();
        };
        tokio::join!(call, commit).0
    }
}

fn values(password: &str) -> std::collections::BTreeMap<String, String> {
    serde_json::from_value(account(password)).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn disconnecting_while_somebody_switches_on_leaves_the_carrier_off(db: PgPool) {
    let c = setup(db).await;
    c.save("packeta", account(GOOD)).await;
    c.check("packeta").await;
    let mut switching = c.session().await;
    let packeta = commerce::carriers::CarrierKind::Packeta;
    commerce::modules::accounts::set_enabled(&mut switching, "a", packeta, true)
        .await
        .unwrap();
    let disconnect = c.admin(Call::delete("/admin/v1/modules/packeta/account"));
    let (status, _) = c.during(switching, disconnect).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let packeta = c.module("packeta").await;
    assert_eq!(
        (&packeta["set_up"], &packeta["enabled"]),
        (&json!(false), &json!(false))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_save_without_secrets_never_brings_replaced_or_removed_ones_back(db: PgPool) {
    let c = setup(db).await;
    let carriers = c.s.carriers.as_ref().unwrap();
    let packeta = commerce::carriers::CarrierKind::Packeta;
    let renamed = || json!({"api_password": "", "sender_label": "Renamed"});
    c.save("packeta", account(WRONG)).await;
    let mut replacing = c.session().await;
    commerce::modules::accounts::configure(
        &mut replacing,
        carriers,
        "a",
        packeta,
        None,
        values(GOOD),
    )
    .await
    .unwrap();
    let (status, saved) = c.during(replacing, c.save("packeta", renamed())).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["settings"], json!({"sender_label": "Renamed"}));
    assert_eq!(c.check("packeta").await["result"], "passed");

    let mut removing = c.session().await;
    commerce::modules::accounts::remove(&mut removing, "a", packeta)
        .await
        .unwrap();
    let answer = c.during(removing, c.save("packeta", renamed())).await;
    assert_eq!(code(&answer), (422, "invalid_carrier_account"));
    assert_eq!(c.module("packeta").await["set_up"], false);
}
