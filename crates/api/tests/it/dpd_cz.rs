use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;
use tracing::instrument::WithSubscriber;

use crate::common::*;
use crate::{dpd_cz_points, gls_points, manual_orders};

const KEY: &str = "good-key-0123456789";
const STILL_VALID: &str = "cancelled_label_still_valid";
const FIRST: &str = "13810000000001";
const SECOND: &str = "13810000000002";

enum Next {
    AnswerLost,
    Held(Arc<Notify>),
    Answers(StatusCode, Value),
}

#[derive(Default)]
struct Dpd {
    printed: Vec<bool>,
    events: Value,
    next: HashMap<&'static str, Next>,
    calls: Vec<(&'static str, Value)>,
}

type Shared = Arc<Mutex<Dpd>>;

impl Dpd {
    fn answer(&mut self, operation: &str, number: &str) -> Response {
        match operation {
            "me" => axum::Json(json!({
                "userAccount": {"id": 1, "apiKey": KEY},
                "customers": [
                    {"customer": {"DSW": "10987654321", "isActive": false, "id": 2},
                     "addresses": [{"it4emId": 3001, "isActive": true}]},
                    {"customer": {"DSW": "12345678901", "isActive": true, "id": 1},
                     "addresses": [{"it4emId": 2001, "isActive": true},
                                   {"it4emId": 2002, "isActive": false}]},
                ],
            }))
            .into_response(),
            "create" => {
                self.printed.push(false);
                let number = format!("1381{:010}", self.printed.len());
                axum::Json(json!([{"id": 7, "parcels": [
                    {"id": 1, "isPrinted": false, "parcelNumbers": {"main": number}}]}]))
                .into_response()
            }
            "track" => axum::Json(json!({
                "parcelInfo": {"parcelNumber": number, "receiver": {"info": {"name1": "Jana"}}},
                "parcelEvents": self.events,
            }))
            .into_response(),
            _ => {
                let at: usize = number.trim_start_matches("1381").parse().unwrap();
                self.printed[at - 1] = true;
                let pdf = format!("%PDF {number}");
                base64::engine::general_purpose::STANDARD
                    .encode(pdf)
                    .into_response()
            }
        }
    }
}

async fn answer(
    dpd: Shared,
    method: Method,
    path: String,
    headers: HeaderMap,
    body: String,
) -> Response {
    let parts: Vec<_> = path.split('/').collect();
    let (operation, number) = match (method.as_str(), parts.as_slice()) {
        ("GET", ["v1", "me"]) => ("me", ""),
        ("POST", ["v1", "shipments"]) => ("create", ""),
        ("POST", ["v1", "parcels", number, "labels"]) => ("label", *number),
        ("GET", ["v2", "parcels", number, "tracking"]) => ("track", *number),
        other => panic!("{other:?} is not a call we make"),
    };
    if headers["x-api-key"] != KEY {
        let body = json!({"code": "Unauthorized", "message": "Jana Nováková"});
        return (StatusCode::UNAUTHORIZED, axum::Json(body)).into_response();
    }
    let (response, next) = {
        let mut dpd = dpd.lock().unwrap();
        let next = dpd.next.remove(operation);
        let response = match &next {
            Some(Next::Answers(status, body)) => (*status, axum::Json(body)).into_response(),
            _ => dpd.answer(operation, number),
        };
        let body = serde_json::from_str(&body).unwrap_or_default();
        dpd.calls.push((operation, body));
        (response, next)
    };
    match next {
        Some(Next::AnswerLost) => StatusCode::BAD_GATEWAY.into_response(),
        Some(Next::Held(until)) => {
            until.notified().await;
            response
        }
        _ => response,
    }
}

async fn stand_in() -> (String, Shared) {
    let dpd = Shared::default();
    let shared = dpd.clone();
    let handler =
        move |method: Method,
              axum::extract::Path(path): axum::extract::Path<String>,
              headers: HeaderMap,
              body: String| answer(shared.clone(), method, path, headers, body);
    let router = axum::Router::new().route("/{*path}", axum::routing::any(handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, dpd)
}

struct Ctx {
    phone: manual_orders::Ctx,
    runtime: PgPool,
    owner: String,
    dpd: Shared,
}

fn account() -> Value {
    json!({"api_key": KEY, "customer_number": "12345678901", "address_id": "2001"})
}

impl Ctx {
    async fn new(db: PgPool) -> Self {
        let runtime = testkit::runtime_pool(&db, 4).await;
        let mut phone = manual_orders::setup(db).await;
        let (url, dpd) = stand_in().await;
        let url = || url.clone();
        let secrets = Some(Arc::new(SecretBox::new(&[5; 32])));
        phone.s.carriers = Some(
            commerce::carriers::Carriers::new(url(), url(), url(), url(), url(), url(), secrets)
                .unwrap(),
        );
        testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
        Self {
            phone,
            runtime,
            owner: sign(&claims("owner")),
            dpd,
        }
    }

    async fn ready(db: PgPool) -> (Self, String, String) {
        let c = Self::new(db).await;
        c.save(account()).await;
        assert_eq!(c.check().await, "passed");
        let on = json!({"enabled": true});
        c.ok(Call::put("/admin/v1/modules/dpd_cz/enabled", on))
            .await;
        let method = json!({"market_id": c.phone.shop.cz, "carrier": "dpd_cz_address",
                            "name_i18n": {"cs": "DPD"}, "price_minor": 9900,
                            "cod_allowed": true});
        c.ok(Call::post("/admin/v1/shipping-methods", method).key("method"))
            .await;
        let bank = format!("/admin/v1/markets/{}/bank-account", c.phone.shop.cz);
        let iban = json!({"iban": "CZ6508000000192000145399", "account_name": "Demo"});
        c.ok(Call::put(&bank, iban)).await;
        let (status, body) = c.place(&c.order().await, "order").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        c.run("UPDATE orders SET status = 'confirmed', payment_status = 'paid'")
            .await;
        let id = body["order_id"].as_str().unwrap().to_owned();
        let path = format!("/admin/v1/orders/{id}/shipment");
        (c, id, path)
    }

    async fn order(&self) -> Value {
        let methods = self.ok(Call::get("/admin/v1/shipping-methods")).await;
        let methods = methods["items"].as_array().unwrap();
        let dpd = methods.iter().find(|m| m["carrier"] == "dpd_cz_address");
        let mut order = self.phone.order("bank_transfer");
        order["shipping"] = json!({ "method_id": dpd.unwrap()["id"] });
        order
    }

    async fn place(&self, order: &Value, key: &str) -> (StatusCode, Value) {
        let (_, preview) = self.phone.preview(order).await;
        let total = &preview["checkout"]["totals"]["total"];
        let body = json!({"order": order, "total_minor": total["amount_minor"],
                          "currency": total["currency"]});
        self.admin(Call::post("/admin/v1/orders", body).key(key))
            .await
    }

    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.owner).tenant(self.phone.shop.tenant);
        let (status, body, _) = call.send(&self.phone.s).await;
        (status, body)
    }

    async fn ok(&self, call: Call<'_>) -> Value {
        let (status, body) = self.admin(call).await;
        assert!(status.is_success(), "{status} {body}");
        body
    }

    async fn save(&self, account: Value) -> Value {
        let body = json!({ "settings": account });
        self.ok(Call::put("/admin/v1/modules/dpd_cz/account", body))
            .await
    }

    async fn check(&self) -> String {
        let checked = self
            .ok(Call::post("/admin/v1/modules/dpd_cz/check", json!({})))
            .await;
        checked["check"]["result"].as_str().unwrap().to_owned()
    }

    async fn run(&self, sql: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn label(&self, path: &str) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({}))).await
    }

    async fn label_after_destroying(&self, path: &str, parcel: &str) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({ "confirmed_parcel": parcel })))
            .await
    }

    async fn many(&self, order: &str) -> Value {
        let body = json!({"kind": "labels", "order_ids": [order]});
        let made = self.ok(Call::post("/admin/v1/documents", body)).await;
        made["failures"][0].clone()
    }

    async fn shipments(&self, order: &str) -> Vec<Value> {
        let detail = self
            .ok(Call::get(&format!("/admin/v1/orders/{order}")))
            .await;
        detail["shipments"].as_array().unwrap().clone()
    }

    async fn track(&self, order: &str, events: &[(&str, &str)]) -> (Value, Value) {
        let event = |(at, (code, service)): (usize, &(&str, &str))| {
            let mut event = json!({"id": at.to_string(),
                "createdAt": format!("2026-12-28T10:0{at}:00.000Z"),
                "status": {"statusCode": code, "description": format!("Stav {code}")}});
            if !service.is_empty() {
                event["service"] = json!({ "code": service });
            }
            event
        };
        self.dpd.lock().unwrap().events = events.iter().enumerate().map(event).collect();
        self.run("UPDATE shipments SET tracked_at = NULL").await;
        let s = &self.phone.s;
        let carriers = s.carriers.as_ref().unwrap();
        commerce::fulfillment::track_due(&self.runtime, carriers, &s.public_urls, 10)
            .await
            .unwrap();
        let shipment = self.shipments(order).await.pop().unwrap();
        (
            shipment["status"].clone(),
            shipment["carrier_status"].clone(),
        )
    }

    fn next(&self, operation: &'static str, next: Next) {
        self.dpd.lock().unwrap().next.insert(operation, next);
    }

    fn sent(&self, operation: &str) -> Vec<Value> {
        let dpd = self.dpd.lock().unwrap();
        let of = dpd.calls.iter().filter(|(o, _)| *o == operation);
        of.map(|(_, body)| body.clone()).collect()
    }

    fn printed(&self) -> Vec<bool> {
        self.dpd.lock().unwrap().printed.clone()
    }

    async fn until_called(&self, operation: &str) {
        for _ in 0..500 {
            if !self.sent(operation).is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{operation} was not called");
    }
}

fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    let (status, body) = answer;
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

fn about_parcel(answer: &(StatusCode, Value)) -> (&str, &str) {
    let text = |key: &str| answer.1[key].as_str().unwrap_or_default();
    (text("code"), text("field"))
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_check_proves_the_key_the_customer_and_the_address(db: PgPool) {
    let c = Ctx::new(db).await;
    for (field, value, result) in [
        ("api_key", KEY, "passed"),
        ("api_key", "another-key", "refused"),
        ("customer_number", "10987654321", "refused"),
        ("address_id", "2002", "refused"),
        ("address_id", "3001", "refused"),
    ] {
        let mut changed = account();
        changed[field] = json!(value);
        c.save(changed).await;
        assert_eq!(c.check().await, result, "{field} {value}");
    }
    c.next("me", Next::AnswerLost);
    assert_eq!(c.check().await, "unreachable");
    let shown = c.save(account()).await;
    assert_eq!(
        shown["settings"],
        json!({"customer_number": "12345678901", "address_id": "2001"})
    );
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_key_dpd_repeats_in_its_answer_reaches_no_log_and_no_error(db: PgPool) {
    let c = Ctx::new(db).await;
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let answers = async {
        let mut all = c.save(account()).await.to_string();
        let account = json!({"id": 1, "apiKey": KEY});
        for (status, body) in [
            (
                StatusCode::OK,
                json!({"userAccount": account, "customers": KEY}),
            ),
            (
                StatusCode::BAD_REQUEST,
                json!({"code": "Refused", "message": KEY, "description": KEY}),
            ),
            (StatusCode::BAD_GATEWAY, account.clone()),
        ] {
            c.next("me", Next::Answers(status, body));
            let checked = Call::post("/admin/v1/modules/dpd_cz/check", json!({}));
            all += &c.admin(checked).await.1.to_string();
        }
        assert_eq!(c.check().await, "passed");
        all + &c.ok(Call::get("/admin/v1/modules")).await.to_string()
    };
    let answers = answers.with_subscriber(subscriber).await;
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("DPD refused a request"), "{log}");
    assert!(!log.contains(KEY), "{log}");
    assert!(!answers.contains(KEY), "{answers}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_gives_one_label_of_the_same_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("create", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    c.next("label", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    for busy in [StatusCode::CONFLICT, StatusCode::TOO_MANY_REQUESTS] {
        c.next("label", Next::Answers(busy, json!({})));
        assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    }
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let shipments = c.shipments(&id).await;
    assert_eq!(shipments.len(), 1);
    assert_eq!(shipments[0]["status"], "label_created");
    assert_eq!(shipments[0]["tracking_number"], SECOND);
    let link = shipments[0]["tracking_url"].as_str().unwrap();
    assert!(link.ends_with(SECOND), "{link}");
    assert_eq!(c.printed(), [false, true], "the first was never printed");
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_clicks_print_one_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next("label", Next::Held(gate.clone()));
    let others = async {
        c.until_called("label").await;
        let second = c.label(&path).await;
        let many = c.many(&id).await;
        gate.notify_one();
        (second, many)
    };
    let (first, (second, many)) = tokio::join!(c.label(&path), others);
    assert_eq!(first.0, StatusCode::CREATED, "{}", first.1);
    assert_eq!(code(&second), (409, "label_in_progress"));
    assert_eq!(many["code"], "label_in_progress");
    assert_eq!(c.printed(), [true]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cancelled_label_blocks_a_new_one_until_staff_name_it(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (STILL_VALID, FIRST));
    let left = &c.shipments(&id).await[0];
    assert_eq!(left["blocks_new_label"], true);
    assert_eq!(left["carrier_status"], STILL_VALID);

    assert_eq!(about_parcel(&c.label(&path).await), (STILL_VALID, FIRST));
    let many = c.many(&id).await;
    assert_eq!([&many["code"], &many["field"]], [STILL_VALID, FIRST]);
    let wrong = c.label_after_destroying(&path, SECOND).await;
    assert_eq!(about_parcel(&wrong), (STILL_VALID, FIRST));
    assert_eq!(c.printed(), [true]);

    let made = c.label_after_destroying(&path, FIRST).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(c.printed(), [true, true]);

    c.ok(Call::delete("/admin/v1/modules/dpd_cz/account")).await;
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (STILL_VALID, SECOND));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_while_it_prints_blocks_too(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next("label", Next::Held(gate.clone()));
    let cancel = async {
        c.until_called("label").await;
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(about_parcel(&cancelled), (STILL_VALID, FIRST));
    assert_eq!(about_parcel(&made), (STILL_VALID, FIRST));
    assert_eq!(about_parcel(&c.label(&path).await), (STILL_VALID, FIRST));
}

#[sqlx::test(migrations = "../../migrations")]
async fn dpd_gets_the_whole_address_and_a_refusal_can_be_put_right(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run(
        "UPDATE order_addresses SET company = 'Dlouhý název společnosti s ručením omezeným',
             name = 'Jana Nováková', street = 'Náměstí 28. října 1234/56a, byt 4, 2. patro',
             city = 'Praha', postal_code = '110 00', country = 'CZ', phone = NULL",
    )
    .await;
    for (at, told) in [
        ("info -> name1", "dpd_name_refused"),
        ("address -> additionalInfo", "dpd_street_refused"),
        ("address -> city", "dpd_city_refused"),
        ("address -> postalCode", "dpd_postcode_refused"),
        ("info -> contact", "dpd_recipient_refused"),
    ] {
        let at = format!("0 -> receiver -> {at}");
        let body = json!({"code": "Validation", "message": "Jana Nováková",
                          "description": [{"path": at, "message": "Jana Nováková"}]});
        c.next("create", Next::Answers(StatusCode::BAD_REQUEST, body));
        let answer = c.label(&path).await;
        assert_eq!(code(&answer), (422, told));
        assert!(!answer.1.to_string().contains("Jana"), "{}", answer.1);
    }
    let answer = c.label(&path).await;
    assert_eq!(answer.0, StatusCode::CREATED, "{}", answer.1);

    let sent = &c.sent("create").pop().unwrap()[0];
    assert_eq!(sent["shipmentType"], "Standard");
    assert_eq!(sent["customer"], json!({"dsw": "12345678901"}));
    assert_eq!(sent["sender"], json!({"it4emId": 2001}));
    assert_eq!(sent["services"], json!({"notification": true}));
    let info = &sent["receiver"]["info"];
    assert_eq!(info["name1"], "Dlouhý název společnosti s");
    assert_eq!(info["name2"], "ručením omezeným");
    assert_eq!(info["contact"]["person"], "Jana Nováková");
    assert!(info["contact"]["email"].as_str().unwrap().contains('@'));
    assert_eq!(info["contact"]["phone"], "+420 777 123 456");
    assert_eq!(
        sent["receiver"]["address"],
        json!({"street": "Náměstí 28. října 1234/56a", "additionalInfo": "byt 4, 2. patro", "city": "Praha", "postalCode": "11000",
               "country": {"isoAlpha2": "CZ"}})
    );
    assert!(sent["parcels"][0]["weightGrams"].as_i64().unwrap() >= 100);
    let order = sent["parcels"][0]["references"]["ref1"].as_str().unwrap();
    let attempt = sent["references"]["ref1"].as_str().unwrap();
    assert!(attempt.starts_with(order) && attempt.len() > order.len());
    assert_eq!(c.shipments(&id).await.len(), 6);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_numbered_street_stays_whole_and_a_phone_dpd_cannot_take_stays_out(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.run(
        "UPDATE order_addresses SET street = 'Námestie 1 mája 16, vchod B, byt 4',
             city = 'Bratislava', postal_code = '811 06', country = 'SK', phone = NULL",
    )
    .await;
    c.run("UPDATE orders SET phone = '+420 222 123 456 / +420 777 123 456'")
        .await;
    let answer = c.label(&path).await;
    assert_eq!(answer.0, StatusCode::CREATED, "{}", answer.1);
    let receiver = &c.sent("create").pop().unwrap()[0]["receiver"];
    assert_eq!(
        receiver["address"],
        json!({"street": "Námestie 1 mája 16", "additionalInfo": "vchod B, byt 4",
               "city": "Bratislava", "postalCode": "81106", "country": {"isoAlpha2": "SK"}})
    );
    let contact = &receiver["info"]["contact"];
    assert_eq!(contact["phone"], Value::Null);
    assert!(contact["email"].as_str().unwrap().contains('@'));
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_does_not_fit_on_the_label_is_named_and_never_sent(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    for (change, told) in [
        (
            "UPDATE order_addresses SET name = repeat('Jana ', 13)",
            "dpd_name_refused",
        ),
        (
            "UPDATE order_addresses SET name = 'Jana', street = 'Náměstí Prezidenta Masaryka Prvního'",
            "dpd_street_refused",
        ),
        (
            "UPDATE order_addresses SET street = 'náměstí Prezidenta Masaryka 123/45'",
            "dpd_street_refused",
        ),
        (
            "UPDATE order_addresses SET street = 'Dlhá 12, zadný vchod cez dvorček, byt 1234'",
            "dpd_street_refused",
        ),
        (
            "UPDATE order_addresses SET street = 'Dlouhá 12, byt 4, zadní vchod přes dvůr, zvonek Novák'",
            "dpd_street_refused",
        ),
        (
            "UPDATE order_addresses SET street = 'Dlouhá 12', city = 'Ves u velmi dlouhého názvu obcí a hor'",
            "dpd_city_refused",
        ),
        (
            "UPDATE order_addresses SET city = 'Praha', postal_code = '1'",
            "dpd_postcode_refused",
        ),
    ] {
        c.run(change).await;
        assert_eq!(code(&c.label(&path).await), (422, told), "{change}");
        assert_eq!(c.many(&id).await["code"], told, "{change}");
        let kept = c.shipments(&id).await.pop().unwrap();
        assert_eq!(kept["carrier_status"], told, "after a reload");
    }
    assert!(c.sent("create").is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_print_says_the_number_of_the_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("label", Next::AnswerLost);
    c.label(&path).await;
    for (status, body, field) in [
        (
            StatusCode::BAD_REQUEST,
            json!({"code": "AlreadyPrinted"}),
            "AlreadyPrinted, 13810000000001",
        ),
        (StatusCode::NOT_FOUND, json!({}), "404, 13810000000001"),
    ] {
        c.next("label", Next::Answers(status, body));
        assert_eq!(
            about_parcel(&c.label(&path).await),
            ("carrier_refused", field)
        );
        let kept = c.shipments(&id).await.pop().unwrap();
        assert_eq!(kept["carrier_status"], format!("carrier_refused:{field}"));
        assert_eq!(
            kept["status"], "creating",
            "the same parcel can be printed again"
        );
    }
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.printed(), [true]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_never_printed_leaves_nothing_to_destroy(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next("create", Next::Held(gate.clone()));
    let cancel = async {
        c.until_called("create").await;
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert_eq!(code(&made), (409, "label_cancelled"));
    let left = &c.shipments(&id).await[0];
    assert_eq!(
        (&left["carrier_status"], &left["blocks_new_label"]),
        (&Value::Null, &json!(false))
    );
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.printed(), [false, true]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn dpd_is_offered_to_czechia_and_slovakia_and_cash_in_their_money(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    c.run("UPDATE markets SET country_codes = '{CZ,SK,PL}' WHERE code = 'cz'")
        .await;
    let mut order = c.order().await;
    for (country, postcode, offered, cash) in [
        ("CZ", "11000", true, StatusCode::OK),
        ("SK", "81101", true, StatusCode::UNPROCESSABLE_ENTITY),
        ("PL", "02677", false, StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        order["addresses"]["billing"]["country"] = json!(country);
        order["addresses"]["billing"]["postal_code"] = json!(postcode);
        order["payment"]["method"] = json!("bank_transfer");
        let (_, preview) = c.phone.preview(&order).await;
        let seen = preview.to_string().contains("dpd_cz_address");
        assert_eq!(seen, offered, "{country}");
        order["payment"]["method"] = json!("cod");
        let (status, body) = c.phone.preview(&order).await;
        assert_eq!(status, cash, "{country} in CZK: {body}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_goes_in_whole_crowns_and_up_to_the_limit_of_the_country(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod', payment_status = 'unpaid', total_minor = 5000050")
        .await;
    let refused = c.label(&path).await;
    assert_eq!(code(&refused), (422, "cod_over_limit"));
    assert_eq!(refused.1["field"], "50\u{a0}000 CZK");
    c.run("UPDATE orders SET total_minor = 5000049").await;
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    let sent = c.sent("create").pop().unwrap();
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(
        sent[0]["services"],
        json!({"notification": true, "cashOnDelivery": {
            "amountCents": 5000000, "currency": "CZK", "payment": "CashOrCard",
            "variableSymbol": detail["order"]["number"].to_string().trim_matches('"')}})
    );

    c.admin(Call::delete(&path)).await;
    c.run("UPDATE orders SET currency = 'EUR', total_minor = 250001")
        .await;
    c.run("UPDATE order_addresses SET country = 'SK', postal_code = '811 01'")
        .await;
    let refused = c.label_after_destroying(&path, FIRST).await;
    assert_eq!(refused.1["field"], "2\u{a0}500 EUR", "{}", refused.1);
    c.run("UPDATE orders SET total_minor = 249999").await;
    let made = c.label_after_destroying(&path, FIRST).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let sent = c.sent("create").pop().unwrap();
    let cash = &sent[0]["services"]["cashOnDelivery"];
    assert_eq!(
        (&cash["amountCents"], &cash["currency"]),
        (&json!(249999), &json!("EUR"))
    );
    assert_eq!(sent[0]["receiver"]["address"]["postalCode"], "81101");

    c.admin(Call::delete(&path)).await;
    c.run("UPDATE orders SET payment_status = 'paid'").await;
    c.label_after_destroying(&path, SECOND).await;
    let sent = c.sent("create").pop().unwrap();
    assert_eq!(
        sent[0]["services"],
        json!({"notification": true}),
        "paid once"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_dpd_does_not_carry_is_refused_before_it_is_asked(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    let weighing = async |g: i64| c.admin(Call::post(&path, json!({"weight_g": g}))).await;
    let heavy = weighing(31_501).await;
    assert_eq!(code(&heavy), (422, "parcel_too_heavy"));
    assert_eq!(heavy.1["field"], "31\u{a0}500 g");
    assert!(c.sent("create").is_empty());
    assert_eq!(weighing(31_500).await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_moves_by_itself_until_it_is_delivered(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    let seen = |status: &str, words: &str| (json!(status), json!(words));
    let nothing = c.track(&id, &[]).await;
    assert_eq!(nothing.0, "label_created");
    let unknown = c.track(&id, &[("77", "327")]).await;
    assert_eq!(unknown, seen("label_created", "Stav 77"), "no guess");
    let on_the_way = [("05", "327"), ("10", "327"), ("23", "")];
    assert_eq!(c.track(&id, &on_the_way).await, seen("shipped", "Stav 23"));
    let waiting = [("05", "327"), ("23", "327"), ("77", "327")];
    assert_eq!(c.track(&id, &waiting).await, seen("shipped", "Stav 77"));
    let delivered = [("05", "327"), ("03", "327"), ("13", "327")];
    assert_eq!(c.track(&id, &delivered).await, seen("delivered", "Stav 13"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_brought_back_to_the_shop_is_told_once_and_never_delivered(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.track(&id, &[("05", "327")]).await;
    for back in [
        &[("05", "327"), ("14", "327"), ("03", "300")][..],
        &[("05", "327"), ("14", "327"), ("03", "300"), ("13", "300")],
    ] {
        let now = c.track(&id, back).await;
        assert_eq!(now, (json!("shipped"), json!("returned to sender")));
        let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        let events = detail["events"].as_array().unwrap().iter();
        let told = events.filter(|e| e["kind"] == "carrier_exception").count();
        assert_eq!(told, 1, "{detail}");
    }
}

impl Ctx {
    async fn order_to_a_point(&mut self) -> (dpd_cz_points::Points, String, String) {
        let points = dpd_cz_points::Points::start().await;
        let carriers = self.phone.s.carriers.take().unwrap();
        self.phone.s.carriers = Some(points.listed_in(carriers));
        let method = json!({"market_id": self.phone.shop.cz, "carrier": "dpd_cz_point",
                            "name_i18n": {"cs": "DPD Pickup"}, "price_minor": 7900,
                            "cod_allowed": true});
        let method = self
            .ok(Call::post("/admin/v1/shipping-methods", method).key("point"))
            .await;
        let mut order = self.phone.order("cod");
        order["shipping"] = json!({"method_id": method["id"],
                                   "pickup_point": gls_points::chosen(dpd_cz_points::SHOP)});
        let (status, body) = self.place(&order, "point").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["order_id"].as_str().unwrap().to_owned();
        let path = format!("/admin/v1/orders/{id}/shipment");
        (points, id, path)
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_to_a_point_has_its_id_the_customer_and_lower_limits(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (_points, _, path) = c.order_to_a_point().await;
    let heavy = c
        .admin(Call::post(&path, json!({"weight_g": 20_001})))
        .await;
    assert_eq!(code(&heavy), (422, "parcel_too_heavy"));
    assert_eq!(heavy.1["field"], "20\u{a0}000 g");
    c.run(
        "UPDATE orders SET currency = 'EUR', total_minor = 100001,
             pickup_point = pickup_point || '{\"country\": \"SK\", \"id\": \"SK90001\"}'",
    )
    .await;
    c.run("UPDATE order_addresses SET country = 'SK'").await;
    let dear = c.label(&path).await;
    assert_eq!(code(&dear), (422, "cod_over_limit"), "{}", dear.1);
    assert_eq!(dear.1["field"], "1\u{a0}000 EUR");
    assert!(c.sent("create").is_empty());

    c.run("UPDATE orders SET total_minor = 100000").await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let sent = &c.sent("create")[0][0];
    let services = &sent["services"];
    assert_eq!(
        (&services["pickupPoint"], &services["notification"]),
        (&json!(dpd_cz_points::SLOVAK), &json!(true))
    );
    assert_eq!(services["cashOnDelivery"]["amountCents"], 100_000);
    assert_eq!(sent["receiver"]["info"]["name1"], "Jana Nováková");
    assert_eq!(
        sent["receiver"]["address"]["street"], "Dlouhá 12",
        "the customer's own"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_point_closed_after_the_order_is_named_before_the_label(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (points, id, path) = c.order_to_a_point().await;
    points.closes(dpd_cz_points::SHOP);
    let closed = c.label(&path).await;
    let named = "Vzorové květinářství, Vzorová 67/3, Praha";
    assert_eq!(about_parcel(&closed), ("pickup_point_closed", named));
    let many = c.many(&id).await;
    assert_eq!(
        [&many["code"], &many["field"]],
        ["pickup_point_closed", named]
    );
    assert!(c.sent("create").is_empty());
    points.fails();
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "DPD decides: {}", made.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_while_its_point_is_checked_never_reaches_dpd(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (points, _, path) = c.order_to_a_point().await;
    let cancel = c.admin(Call::delete(&path));
    let (made, cancelled) = points.gate.while_asked(c.label(&path), cancel).await;
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert_eq!(code(&made), (409, "label_cancelled"));
    assert!(c.sent("create").is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_of_dpd_keeps_cash_paid_meanwhile_only_until_staff_replace_it(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    let mut order = c.order().await;
    order["payment"]["method"] = json!("cod");
    let placed = c.place(&order, "cash").await.1;
    let id = placed["order_id"].as_str().unwrap();
    let path = format!("/admin/v1/orders/{id}/shipment");
    c.next("label", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    let paid = json!({"tender": "card", "collector": "merchant"});
    let collect = format!("/admin/v1/orders/{id}/cod/collect");
    c.ok(Call::post(&collect, paid)).await;
    let refused = c.label(&path).await;
    assert_eq!(about_parcel(&refused), ("parcel_keeps_cash", FIRST));

    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (STILL_VALID, FIRST));
    let made = c.label_after_destroying(&path, FIRST).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let sent = c.sent("create");
    let cash = sent
        .iter()
        .map(|b| b.to_string().contains("cashOnDelivery"));
    assert_eq!(cash.collect::<Vec<_>>(), [true, false]);
}
