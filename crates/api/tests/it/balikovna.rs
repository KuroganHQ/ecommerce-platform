use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use commerce::pickup_points::Timing;
use hmac::{Hmac, KeyInit, Mac};
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::Notify;

use crate::common::*;
use crate::{gls_points, manual_orders};

const TOKEN: &str = "123e4567-e89b-12d3-a456-426614174000";
const SECRET: &str = "dGVzdC1zZWNyZXQtb2YtdGhlLXNob3A=";
const AT_POST: &str = "cancelled_label_at_post";
const MAYBE_SENT: &str = "parcel_maybe_sent";
const FIRST: &str = "NB0000000001F";
const SECOND: &str = "NB0000000002F";
const SHOP: &str = "10002";
const LIST: &str = include_str!("../../../commerce/tests/it/pickup_points/balikovny.csv");

enum Next {
    AnswerLost,
    Held(Arc<Notify>),
    Answers(StatusCode, Value),
}

#[derive(Default)]
struct Post {
    parcels: Vec<Value>,
    statuses: Value,
    next: HashMap<&'static str, Vec<Next>>,
    calls: Vec<(&'static str, Value)>,
    nonces: Vec<String>,
    points: Option<String>,
    gate: gls_points::Gate,
}

type Shared = Arc<Mutex<Post>>;

fn number(at: usize) -> String {
    format!("NB{at:010}F")
}

fn settled(record: &Value, code: &str, header: i64, said: &[(i64, &str)]) -> Value {
    let said: Vec<_> = said
        .iter()
        .map(|(code, text)| json!({"responseCode": code, "responseText": text}))
        .collect();
    json!({
        "StatusResponseList": [{"responseCode": header, "responseText": "Jana Nováková"}],
        "ResultSendParcelsList": [
            {"recordNumber": record, "parcelCode": code, "parcelStateResponse": said}],
    })
}

impl Post {
    fn answer(&mut self, operation: &str, at: &str, body: &Value) -> Response {
        match operation {
            "locations" => axum::Json(json!([
                {"locationNumber": 1, "location": {"locationName": "Sklad"}},
                {"locationNumber": 7, "location": {"locationName": "Prodejna"}},
            ]))
            .into_response(),
            "send" => {
                self.parcels.push(body["parcelDataList"][0].clone());
                let id = json!({"idTransaction": format!("28x97-B2B-{}", self.parcels.len())});
                (StatusCode::ACCEPTED, axum::Json(id)).into_response()
            }
            "result" => {
                let at: usize = at.trim_start_matches("28x97-B2B-").parse().unwrap();
                let record = &self.parcels[at - 1]["parcelParams"]["recordID"];
                let info = [(1, "OK"), (408, "INFO_ADDRESS_WAS_MODIFIED")];
                axum::Json(settled(record, &number(at), 1, &info)).into_response()
            }
            "print" => {
                let pdf = format!("%PDF {}", body["printingData"][0]);
                axum::Json(json!({
                    "printingHeaderResult": {
                        "printingStatusResponse": {"responseCode": 1, "responseText": "OK"}},
                    "printingDataResult": STANDARD.encode(pdf),
                }))
                .into_response()
            }
            _ => axum::Json(json!({"detail": [
                {"idParcel": body["parcelIds"][0], "parcelStatuses": self.statuses}]}))
            .into_response(),
        }
    }
}

/// The signature as the documentation of B2B-ZSKService describes it.
fn is_signed(post: &mut Post, headers: &HeaderMap, body: &str) -> bool {
    let header = |name: &str| headers.get(name).map_or("", |v| v.to_str().unwrap());
    let hash = if body.is_empty() {
        String::new()
    } else {
        hex::encode(Sha256::digest(body))
    };
    let time = header("authorization-timestamp");
    let age = chrono::Utc::now().timestamp() - time.parse::<i64>().unwrap();
    let parts: Vec<_> = header("authorization").split('"').collect();
    let [
        "CP-HMAC-SHA256 nonce=",
        nonce,
        ", signature=",
        signature,
        "",
    ] = parts[..]
    else {
        panic!("{parts:?}")
    };
    assert_eq!(uuid::Uuid::parse_str(nonce).unwrap().get_version_num(), 4);
    assert!(
        !post.nonces.iter().any(|n| n == nonce),
        "a nonce used twice"
    );
    post.nonces.push(nonce.to_owned());
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{hash};{time};{nonce}").as_bytes());
    header("api-token") == TOKEN
        && header("authorization-content-sha256") == hash
        && (0..60).contains(&age)
        && signature == STANDARD.encode(mac.finalize().into_bytes())
}

async fn answer(
    post: Shared,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    let parts: Vec<_> = uri.path().trim_start_matches('/').split('/').collect();
    let (operation, at) = match (method.as_str(), parts.as_slice()) {
        ("GET", ["list.zip"]) => {
            let gate = post.lock().unwrap().gate.clone();
            gate.pass().await;
            let list = post.lock().unwrap().points.clone();
            let list = list.map(|csv| testkit::balikovna_list(&csv));
            return list.ok_or(StatusCode::BAD_GATEWAY).into_response();
        }
        ("GET", ["location", "idContract", "1112223334"]) => ("locations", ""),
        ("GET", ["location", "idContract", _]) => {
            let body = json!([{"code": 404, "message": "Jana Nováková"}]);
            return (StatusCode::NOT_FOUND, axum::Json(body)).into_response();
        }
        ("POST", ["sendParcels"]) => ("send", ""),
        ("GET", ["sendParcels", "idTransaction", at]) => ("result", *at),
        ("POST", ["parcelPrinting"]) => ("print", ""),
        ("POST", ["parcelStatus"]) => ("track", ""),
        other => panic!("{other:?} is not a call we make"),
    };
    if matches!(operation, "send" | "print") {
        assert_eq!(uri.query(), Some("idContract=1112223334"));
    }
    let (response, next) = {
        let mut post = post.lock().unwrap();
        if !is_signed(&mut post, &headers, &body) {
            let body = json!([{"code": 401, "message": "Jana Nováková"}]);
            return (StatusCode::UNAUTHORIZED, axum::Json(body)).into_response();
        }
        let next = post.next.get_mut(operation).filter(|n| !n.is_empty());
        let next = next.map(|n| n.remove(0));
        let body = serde_json::from_str(&body).unwrap_or_default();
        let response = match &next {
            Some(Next::Answers(status, body)) => (*status, axum::Json(body)).into_response(),
            _ => post.answer(operation, at, &body),
        };
        post.calls.push((operation, body));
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
    let post = Shared::default();
    post.lock().unwrap().points = Some(LIST.to_owned());
    let shared = post.clone();
    let handler = move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
        answer(shared.clone(), method, uri, headers, body)
    };
    let router = axum::Router::new().fallback(handler);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, post)
}

fn carriers_at(url: &str) -> commerce::carriers::Carriers {
    let nowhere = || "http://127.0.0.1:1".to_owned();
    let secrets = Some(Arc::new(SecretBox::new(&[5; 32])));
    let always_ask = Timing {
        renew_after: Duration::ZERO,
        refuse_within: Duration::ZERO,
        retry_after: Duration::ZERO,
        timeout: Duration::from_secs(5),
    };
    commerce::carriers::Carriers::new(
        nowhere(),
        nowhere(),
        nowhere(),
        nowhere(),
        nowhere(),
        nowhere(),
        secrets,
    )
    .unwrap()
    .with_balikovna(url)
    .with_balikovna_points(&format!("{url}/list.zip"), always_ask)
}

struct Ctx {
    phone: manual_orders::Ctx,
    runtime: PgPool,
    owner: String,
    post: Shared,
}

fn account() -> Value {
    json!({"api_token": TOKEN, "secret_key": SECRET, "contract_id": "1112223334",
           "customer_id": "U219", "post_code": "280 02", "location_number": "7",
           "cod_service": "41"})
}

fn paid_to(account_number: &str) -> Value {
    let mut account = account();
    account["cod_service"] = json!("DU");
    account["cod_account"] = json!(account_number);
    account
}

impl Ctx {
    async fn new(db: PgPool) -> Self {
        let runtime = testkit::runtime_pool(&db, 4).await;
        let mut phone = manual_orders::setup(db).await;
        let (url, post) = stand_in().await;
        phone.s.carriers = Some(carriers_at(&url));
        testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
        Self {
            phone,
            runtime,
            owner: sign(&claims("owner")),
            post,
        }
    }

    async fn ready(db: PgPool, payment: &str) -> (Self, String, String) {
        let c = Self::new(db).await;
        c.save(account()).await;
        assert_eq!(c.check().await, "passed");
        let on = json!({"enabled": true});
        c.ok(Call::put("/admin/v1/modules/balikovna/enabled", on))
            .await;
        let method = json!({"market_id": c.phone.shop.cz, "carrier": "balikovna_point",
                            "name_i18n": {"cs": "Balíkovna"}, "price_minor": 6900,
                            "cod_allowed": true});
        c.ok(Call::post("/admin/v1/shipping-methods", method).key("method"))
            .await;
        let bank = format!("/admin/v1/markets/{}/bank-account", c.phone.shop.cz);
        let iban = json!({"iban": "CZ6508000000192000145399", "account_name": "Demo"});
        c.ok(Call::put(&bank, iban)).await;
        let (status, body) = c.place(&c.order(payment, SHOP).await, "order").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        if payment != "cod" {
            c.run("UPDATE orders SET status = 'confirmed', payment_status = 'paid'")
                .await;
        }
        let id = body["order_id"].as_str().unwrap().to_owned();
        let path = format!("/admin/v1/orders/{id}/shipment");
        (c, id, path)
    }

    async fn order(&self, payment: &str, point: &str) -> Value {
        let methods = self.ok(Call::get("/admin/v1/shipping-methods")).await;
        let methods = methods["items"].as_array().unwrap();
        let ours = methods.iter().find(|m| m["carrier"] == "balikovna_point");
        let mut order = self.phone.order(payment);
        order["shipping"] = json!({"method_id": ours.unwrap()["id"],
                                   "pickup_point": gls_points::chosen(point)});
        order
    }

    async fn place(&self, order: &Value, key: &str) -> (StatusCode, Value) {
        let (status, preview) = self.phone.preview(order).await;
        if status != StatusCode::OK {
            return (status, preview);
        }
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
        self.ok(Call::put("/admin/v1/modules/balikovna/account", body))
            .await
    }

    async fn check(&self) -> String {
        let checked = self
            .ok(Call::post("/admin/v1/modules/balikovna/check", json!({})))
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

    async fn label_after_looking(&self, path: &str, parcel: &str) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({ "confirmed_parcel": parcel })))
            .await
    }

    async fn many(&self, order: &str) -> Value {
        let body = json!({"kind": "labels", "order_ids": [order]});
        let made = self.ok(Call::post("/admin/v1/documents", body)).await;
        made["failures"][0].clone()
    }

    async fn detail(&self, order: &str) -> Value {
        self.ok(Call::get(&format!("/admin/v1/orders/{order}")))
            .await
    }

    async fn shipments(&self, order: &str) -> Vec<Value> {
        self.detail(order).await["shipments"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn track(&self, order: &str, statuses: &[(&str, &str)]) -> (Value, Value) {
        let status = |(id, date): &(&str, &str)| json!({"id": id, "date": date, "text": format!("Stav {id}")});
        self.post.lock().unwrap().statuses = statuses.iter().map(status).collect();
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
        let mut post = self.post.lock().unwrap();
        post.next.entry(operation).or_default().push(next);
    }

    fn refuses(&self, codes: &[(i64, &str)]) {
        let refused = settled(&json!("1"), "", 19, codes);
        self.next("result", Next::Answers(StatusCode::OK, refused));
    }

    fn sent(&self, operation: &str) -> Vec<Value> {
        let post = self.post.lock().unwrap();
        let of = post.calls.iter().filter(|(o, _)| *o == operation);
        of.map(|(_, body)| body.clone()).collect()
    }

    fn parcels(&self) -> usize {
        self.post.lock().unwrap().parcels.len()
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
async fn the_check_proves_the_login_the_contract_and_the_posting_place(db: PgPool) {
    let c = Ctx::new(db).await;
    for (field, value, result) in [
        ("api_token", TOKEN, "passed"),
        ("api_token", "another-token", "refused"),
        ("secret_key", "YW5vdGhlcg==", "refused"),
        ("contract_id", "999", "refused"),
        ("location_number", "2", "refused"),
    ] {
        let mut changed = account();
        changed[field] = json!(value);
        c.save(changed).await;
        assert_eq!(c.check().await, result, "{field} {value}");
    }
    c.next("locations", Next::AnswerLost);
    assert_eq!(c.check().await, "unreachable");
    let shown = c.save(account()).await;
    assert_eq!(
        shown["settings"],
        json!({"contract_id": "1112223334", "customer_id": "U219", "post_code": "28002",
               "location_number": "7", "cod_service": "41"}),
        "neither half of the key is ever shown again"
    );
    for (field, wrong) in [
        ("api_token", "with space"),
        ("contract_id", "12a"),
        ("customer_id", "U-219"),
        ("post_code", "2800"),
        ("location_number", "x"),
        ("cod_service", "42"),
        ("cod_account", "19-2000145398/0800"),
        ("cod_account", "19-2000145399/08"),
        ("cod_account", "2000145399"),
    ] {
        let mut changed = account();
        changed[field] = json!(wrong);
        let body = json!({ "settings": changed });
        let answer = c
            .admin(Call::put("/admin/v1/modules/balikovna/account", body))
            .await;
        assert_eq!(answer.0, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
        assert_eq!(answer.1["field"], field);
    }
    let body = json!({ "settings": paid_to("") });
    let answer = c
        .admin(Call::put("/admin/v1/modules/balikovna/account", body))
        .await;
    assert_eq!(answer.1["field"], "cod_account", "{}", answer.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_goes_to_the_number_of_the_point_with_the_customer_and_no_street(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    c.run(
        "UPDATE order_addresses SET name = 'Jana Marie Nováková', company = 'Vzorová s.r.o.',
             phone = '+420 777 123 456'",
    )
    .await;
    c.next("result", Next::Answers(StatusCode::ACCEPTED, json!({})));
    let made = c.admin(Call::post(&path, json!({"weight_g": 1250}))).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let detail = c.detail(&id).await;
    assert_eq!(detail["order"]["shipping"]["pickup_point"]["id"], SHOP);
    let shipment = &detail["shipments"][0];
    assert_eq!(shipment["tracking_number"], FIRST);
    assert_eq!(shipment["carrier_ref"], FIRST);
    assert_eq!(shipment["has_label"], true);
    let link = shipment["tracking_url"].as_str().unwrap();
    assert!(link.ends_with(FIRST), "{link}");

    let order = detail["order"]["number"]
        .to_string()
        .trim_matches('"')
        .to_owned();
    let sent = &c.sent("send")[0];
    let header = &sent["parcelHeader"];
    assert_eq!(
        [
            &header["customerID"],
            &header["postCode"],
            &header["locationNumber"]
        ],
        [&json!("U219"), &json!("28002"), &json!(7)]
    );
    assert_eq!(header["transmissionDate"].as_str().unwrap().len(), 10);
    let parcel = &sent["parcelDataList"][0];
    let params = &parcel["parcelParams"];
    assert_eq!(
        [
            &params["prefixParcelCode"],
            &params["weight"],
            &params["currency"]
        ],
        [&json!("NB"), &json!("1.250"), &json!("CZK")]
    );
    let record = params["recordID"].as_str().unwrap();
    assert!(record.starts_with(&order) && record.len() > order.len());
    assert_eq!(params["note"], record, "staff can find it by the note");
    assert_eq!(params["notePrint"], order);
    let total = detail["order"]["total"]["amount_minor"].as_f64();
    assert_eq!(params["insuredValue"].as_f64(), total.map(|t| t / 100.0));
    assert_eq!(params["amount"], Value::Null);
    assert_eq!(parcel["parcelServices"], json!(["7"]));
    let to = &parcel["parcelAddress"];
    assert_eq!(
        to["address"],
        json!({"street": "Balíkovna", "city": "Praha 10 Květinářství & dárky",
               "zipCode": SHOP, "isoCountry": "CZ"})
    );
    assert_eq!(
        [
            &to["firstName"],
            &to["surname"],
            &to["company"],
            &to["mobilNumber"]
        ],
        ["Jana", "Marie Nováková", "Vzorová s.r.o.", "+420777123456"]
    );
    assert!(to["emailAddress"].as_str().unwrap().contains('@'));
    assert_eq!(c.sent("result").len(), 2, "asked until it was processed");
    let printed = &c.sent("print")[0];
    assert_eq!(printed["printingData"], json!([FIRST]));
    assert_eq!(printed["printingHeader"]["customerID"], "U219");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_to_the_sending_never_sends_a_second_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    c.next("send", Next::AnswerLost);
    let lost = c.label(&path).await;
    let (told, mark) = about_parcel(&lost);
    assert_eq!((lost.0, told), (StatusCode::CONFLICT, MAYBE_SENT));
    let sent = &c.sent("send")[0]["parcelDataList"][0]["parcelParams"];
    assert_eq!(mark, sent["note"], "what staff look for at the Post");
    for _ in 0..2 {
        assert_eq!(about_parcel(&c.label(&path).await), (MAYBE_SENT, mark));
    }
    assert_eq!(c.many(&id).await["code"], MAYBE_SENT);
    let kept = &c.shipments(&id).await[0];
    assert_eq!(
        [
            &kept["status"],
            &kept["carrier_ref"],
            &kept["carrier_status"]
        ],
        ["creating", mark, MAYBE_SENT]
    );

    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (AT_POST, mark));
    assert_eq!(about_parcel(&c.label(&path).await), (AT_POST, mark));
    assert_eq!(c.parcels(), 1, "nothing is sent until staff looked");
    let made = c.label_after_looking(&path, mark).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(c.parcels(), 2);
    let shipments = c.shipments(&id).await;
    assert_eq!(shipments[1]["tracking_number"], SECOND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_answer_without_a_transaction_counts_as_lost(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "bank_transfer").await;
    c.next("send", Next::Answers(StatusCode::ACCEPTED, json!({})));
    assert_eq!(code(&c.label(&path).await), (409, MAYBE_SENT));
    assert_eq!(code(&c.label(&path).await), (409, MAYBE_SENT));
    assert_eq!(c.sent("send").len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_post_that_cannot_be_reached_got_nothing(db: PgPool) {
    let (mut c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let working = c.phone.s.carriers.take();
    c.phone.s.carriers = Some(carriers_at("http://127.0.0.1:1"));
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    assert_eq!(c.shipments(&id).await[0]["carrier_ref"], Value::Null);
    c.phone.s.carriers = working;
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.parcels(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_sent_parcel_is_asked_for_again_and_printed_under_its_first_number(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let refused_login = json!([{"code": 401, "message": "Unauthorized"}]);
    for unsettled in [
        Next::AnswerLost,
        Next::Answers(StatusCode::OK, json!({"unexpected": true})),
        Next::Answers(
            StatusCode::OK,
            json!({"StatusResponseList": [{"responseCode": 16, "responseText": "X"}]}),
        ),
    ] {
        c.next("result", unsettled);
        assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
        let kept = &c.shipments(&id).await[0];
        let sent = &c.sent("send")[0]["parcelDataList"][0]["parcelParams"];
        assert_eq!(kept["carrier_ref"], sent["note"]);
    }
    c.next(
        "result",
        Next::Answers(StatusCode::UNAUTHORIZED, refused_login),
    );
    assert_eq!(
        code(&c.label(&path).await),
        (422, "carrier_login_refused"),
        "the login is refused, not the parcel"
    );
    c.next("print", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    assert_eq!(c.shipments(&id).await[0]["carrier_ref"], FIRST);
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(c.shipments(&id).await[0]["tracking_number"], FIRST);
    assert_eq!((c.parcels(), c.sent("send").len()), (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_whose_transaction_is_lost_is_named_by_the_note_it_carries(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let unknown = || Next::Answers(StatusCode::NOT_FOUND, json!([{"message": "Not found"}]));
    c.next("result", unknown());
    let lost = c.label(&path).await;
    let note = c.sent("send")[0]["parcelDataList"][0]["parcelParams"]["note"].clone();
    let note = note.as_str().unwrap();
    assert_eq!(lost.0, StatusCode::CONFLICT);
    assert_eq!(about_parcel(&lost), (MAYBE_SENT, note));
    let shown = c.shipments(&id).await.pop().unwrap();
    assert_eq!(shown["carrier_ref"], note, "after a reload");
    c.next("result", unknown());
    let many = c.many(&id).await;
    assert_eq!([&many["code"], &many["field"]], [MAYBE_SENT, note]);

    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (AT_POST, note));
    assert_eq!(about_parcel(&c.label(&path).await), (AT_POST, note));
    let shown = c.shipments(&id).await.pop().unwrap();
    assert_eq!(
        [&shown["carrier_ref"], &shown["blocks_new_label"]],
        [&json!(note), &json!(true)],
        "what the dialog for a new label asks about"
    );
    assert_eq!(c.parcels(), 1);
    let made = c.label_after_looking(&path, note).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_while_its_point_is_checked_sends_nothing(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let gate = c.post.lock().unwrap().gate.clone();
    let cancel = c.admin(Call::delete(&path));
    let (made, cancelled) = gate.while_asked(c.label(&path), cancel).await;
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert_eq!(code(&made), (409, "label_cancelled"));
    assert_eq!(c.parcels(), 0);
    let left = c.shipments(&id).await.pop().unwrap();
    assert_eq!(left["blocks_new_label"], false, "nothing to look for");
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.parcels(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_long_processing_ends_with_a_transaction_to_ask_for_later(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "bank_transfer").await;
    for _ in 0..30 {
        c.next("result", Next::Answers(StatusCode::ACCEPTED, json!({})));
    }
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    c.post.lock().unwrap().next.clear();
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.parcels(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_clicks_send_one_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let gate = Arc::new(Notify::new());
    c.next("send", Next::Held(gate.clone()));
    let others = async {
        c.until_called("send").await;
        let second = c.label(&path).await;
        let many = c.many(&id).await;
        gate.notify_one();
        (second, many)
    };
    let (first, (second, many)) = tokio::join!(c.label(&path), others);
    assert_eq!(first.0, StatusCode::CREATED, "{}", first.1);
    assert_eq!(code(&second), (409, "label_in_progress"));
    assert_eq!(many["code"], "label_in_progress");
    assert_eq!(c.parcels(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_on_its_way_names_the_number_the_post_gave(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let gate = Arc::new(Notify::new());
    c.next("print", Next::Held(gate.clone()));
    let cancel = async {
        c.until_called("print").await;
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(about_parcel(&cancelled), (AT_POST, FIRST));
    assert_eq!(about_parcel(&made), (AT_POST, FIRST));
    let made = c.label_after_looking(&path, FIRST).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);

    c.admin(Call::delete(&path)).await;
    let gate = Arc::new(Notify::new());
    c.post.lock().unwrap().calls.clear();
    c.next("send", Next::Held(gate.clone()));
    let cancel = async {
        c.until_called("send").await;
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label_after_looking(&path, SECOND), cancel);
    assert_eq!(code(&cancelled), (409, AT_POST));
    let (told, note) = about_parcel(&made);
    let sent = &c.sent("send")[0]["parcelDataList"][0]["parcelParams"];
    assert_eq!((told, &json!(note)), (AT_POST, &sent["note"]));
    let left = c.shipments(&id).await.pop().unwrap();
    assert_eq!(
        [&left["carrier_ref"], &left["blocks_new_label"]],
        [&json!(note), &json!(true)],
        "what is confirmed is what was told"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_is_said_in_our_words_and_can_be_put_right(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let closed = "Praha 10 Květinářství & dárky, Vzorová 485/63, Praha";
    for (codes, told, field) in [
        (&[(185, "INVALID_EMAIL")][..], "post_recipient_refused", ""),
        (&[(247, "INVALID_ADRESS")], "pickup_point_closed", closed),
        (&[(104, "INVALID_WEIGHT")], "parcel_too_heavy", "15 kg"),
        (
            &[(262, "INVALID_PRICE")],
            "parcel_too_valuable",
            "50\u{a0}000 CZK",
        ),
        (
            &[(10, "INVALID_CUSTOMER_ID")],
            "post_sender_refused",
            "customer_id",
        ),
        (
            &[(12, "INVALID_POST_CODE")],
            "post_sender_refused",
            "post_code",
        ),
        (
            &[(403, "NO_CONTRACT_SERVICE_41")],
            "cod_not_in_contract",
            "",
        ),
        (
            &[(408, "INFO_ADDRESS_WAS_MODIFIED"), (310, "INVALID_PREFIX")],
            "carrier_refused",
            "310",
        ),
        (&[], "carrier_refused", "19"),
    ] {
        c.refuses(codes);
        let answer = c.label(&path).await;
        assert_eq!(answer.0, StatusCode::UNPROCESSABLE_ENTITY, "{told}");
        assert_eq!(about_parcel(&answer), (told, field));
        assert!(!answer.1.to_string().contains("Jana"), "{}", answer.1);
        let kept = c.shipments(&id).await.pop().unwrap();
        assert_eq!(
            [&kept["status"], &kept["carrier_ref"]],
            [&json!("cancelled"), &Value::Null]
        );
        let noted = kept["carrier_status"].as_str().unwrap();
        assert!(noted.starts_with(told), "after a reload: {noted}");
    }
    let bad = json!([{"code": -50, "message": "Jana Nováková"}]);
    c.next("send", Next::Answers(StatusCode::BAD_REQUEST, bad));
    assert_eq!(
        about_parcel(&c.label(&path).await),
        ("carrier_refused", "-50")
    );
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_print_keeps_the_parcel_and_says_its_number(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    let refused = json!({"printingHeaderResult": {"printingStatusResponse":
        {"responseCode": 379, "responseText": "PARCEL_DOES_NOT_MEET"}}});
    c.next("print", Next::Answers(StatusCode::OK, refused));
    let answer = c.label(&path).await;
    assert_eq!(
        about_parcel(&answer),
        ("carrier_refused", "379, NB0000000001F")
    );
    assert_eq!(c.shipments(&id).await[0]["status"], "creating");
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(c.parcels(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_balikovna_does_not_take_is_refused_before_it_is_asked(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "bank_transfer").await;
    let weighing = async |g: i64| c.admin(Call::post(&path, json!({"weight_g": g}))).await;
    assert_eq!(
        about_parcel(&weighing(15_001).await),
        ("parcel_too_heavy", "15 kg")
    );
    c.run("UPDATE orders SET total_minor = 5000001").await;
    let dear = weighing(15_000).await;
    assert_eq!(
        about_parcel(&dear),
        ("parcel_too_valuable", "50\u{a0}000 CZK")
    );
    assert!(c.sent("send").is_empty());
    c.run("UPDATE orders SET total_minor = 5000000").await;
    assert_eq!(weighing(15_000).await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_is_what_is_still_owed_in_whole_crowns(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "cod").await;
    c.run("UPDATE orders SET total_minor = 129950").await;
    c.next("result", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    let sent = c.sent("send").pop().unwrap();
    let parcel = &sent["parcelDataList"][0];
    let params = &parcel["parcelParams"];
    let order = c.detail(&id).await["order"]["number"]
        .to_string()
        .trim_matches('"')
        .to_owned();
    assert_eq!(params["amount"], 1300);
    assert_eq!(params["currency"], "CZK");
    assert_eq!([&params["vsVoucher"], &params["vsParcel"]], [&order; 2]);
    assert_eq!(parcel["parcelServices"], json!(["7", "41"]));
    assert_eq!(sent["parcelHeader"]["codBank"], Value::Null, "agreed on");

    let paid = json!({"tender": "card", "collector": "merchant"});
    let collect = format!("/admin/v1/orders/{id}/cod/collect");
    c.ok(Call::post(&collect, paid)).await;
    let refused = c.label(&path).await;
    let (told, note) = about_parcel(&refused);
    assert_eq!(told, "parcel_keeps_cash");
    assert_eq!(params["note"], note);
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (AT_POST, note));
    let made = c.label_after_looking(&path, note).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let sent = c.sent("send").pop().unwrap();
    let parcel = &sent["parcelDataList"][0];
    assert_eq!(parcel["parcelServices"], json!(["7"]), "paid once");
    assert_eq!(parcel["parcelParams"]["amount"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_goes_to_the_account_of_the_shop_when_the_contract_says_so(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "cod").await;
    for (typed, bank) in [
        (
            "19-2000145399 / 0800",
            json!({"prefixAccount": "19", "account": "2000145399", "bank": "0800"}),
        ),
        (
            "2000145399/0800",
            json!({"account": "2000145399", "bank": "0800"}),
        ),
    ] {
        let kept = c.save(paid_to(typed)).await;
        assert_eq!(kept["settings"]["cod_account"], typed.replace(' ', ""));
        let made = c.label(&path).await;
        assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
        let sent = c.sent("send").pop().unwrap();
        let parcel = &sent["parcelDataList"][0];
        assert_eq!(parcel["parcelServices"], json!(["7", "DU"]));
        assert!(parcel["parcelParams"]["amount"].as_i64() > Some(0));
        assert_eq!(sent["parcelHeader"]["codBank"], bank);
        let shown = c.admin(Call::delete(&path)).await;
        let (_, parcel) = about_parcel(&shown);
        c.run("UPDATE shipments SET carrier_status = 'parcel_confirmed_by_staff'")
            .await;
        assert!(!parcel.is_empty());
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_contract_without_cash_offers_none_at_checkout(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "cod").await;
    let order = c.order("cod", SHOP).await;
    assert_eq!(c.phone.preview(&order).await.0, StatusCode::OK);
    let mut without = account();
    without["cod_service"] = json!("none");
    c.save(without).await;
    let refused = c.phone.preview(&order).await;
    assert_eq!(code(&refused), (422, "cod_not_allowed"), "{}", refused.1);
    let methods = c.ok(Call::get("/admin/v1/shipping-methods")).await;
    let methods = methods["items"].as_array().unwrap();
    let ours = methods.iter().find(|m| m["carrier"] == "balikovna_point");
    assert_eq!(ours.unwrap()["cod_allowed"], true, "the merchant's own");
    let prepaid = c.phone.preview(&c.order("bank_transfer", SHOP).await).await;
    assert_eq!(prepaid.0, StatusCode::OK, "{}", prepaid.1);

    let label = c.label(&path).await;
    assert_eq!(code(&label), (422, "cod_not_in_contract"), "an older order");
    assert!(c.sent("send").is_empty());
    c.save(account()).await;
    assert_eq!(c.phone.preview(&order).await.0, StatusCode::OK);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_without_services_leaves_them_out(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "bank_transfer").await;
    c.run("UPDATE orders SET currency = 'EUR'").await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let sent = c.sent("send").pop().unwrap();
    let parcel = sent["parcelDataList"][0].as_object().unwrap();
    assert!(!parcel.contains_key("parcelServices"), "{parcel:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_and_the_module_belong_to_czechia_and_crowns(db: PgPool) {
    let (c, _, _) = Ctx::ready(db, "bank_transfer").await;
    c.run("UPDATE markets SET country_codes = '{CZ,SK}' WHERE code = 'cz'")
        .await;
    let mut order = c.order("bank_transfer", SHOP).await;
    order["addresses"]["billing"]["country"] = json!("SK");
    order["addresses"]["billing"]["postal_code"] = json!("81101");
    let (_, preview) = c.phone.preview(&order).await;
    assert!(!preview.to_string().contains("\"balikovna_point\""));
    order["addresses"]["billing"]["country"] = json!("CZ");
    order["addresses"]["billing"]["postal_code"] = json!("11000");
    let (_, preview) = c.phone.preview(&order).await;
    assert!(preview.to_string().contains("\"balikovna_point\""));

    let gone = c
        .place(&c.order("bank_transfer", "99999").await, "gone")
        .await;
    assert_eq!(code(&gone), (422, "pickup_point_gone"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_moves_by_itself_until_it_is_picked_up_or_comes_back(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    c.label(&path).await;
    let seen = |status: &str, words: &str| (json!(status), json!(words));
    let before = [("-M", "2026-12-20")];
    assert_eq!(
        c.track(&id, &before).await,
        seen("label_created", "Stav -M")
    );
    let taken = [
        ("-M", "2026-12-20"),
        ("21", "2026-12-20"),
        ("-I", "2026-12-20"),
    ];
    assert_eq!(c.track(&id, &taken).await, seen("shipped", "Stav -I"));
    let waiting = [("82", "2026-12-21"), ("21", "2026-12-20")];
    assert_eq!(c.track(&id, &waiting).await, seen("shipped", "Stav 82"));
    let back = [("21", "2026-12-20"), ("97", "2026-12-28")];
    for _ in 0..2 {
        assert_eq!(
            c.track(&id, &back).await,
            seen("shipped", "returned to sender")
        );
    }
    let home = [back[0], back[1], ("9V", "2026-12-29"), ("91", "2026-12-29")];
    assert_eq!(c.track(&id, &home).await.0, "shipped", "never delivered");
    let events = c.detail(&id).await["events"].as_array().unwrap().clone();
    let told = events.iter().filter(|e| e["kind"] == "carrier_exception");
    assert_eq!(told.count(), 1);
    let picked_up = [("21", "2026-12-20"), ("91", "2026-12-22")];
    assert_eq!(c.track(&id, &picked_up).await, seen("delivered", "Stav 91"));
    assert_eq!(c.sent("track")[0]["parcelIds"], json!([FIRST]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_point_closed_after_the_order_is_named_before_the_label(db: PgPool) {
    let (c, _, path) = Ctx::ready(db, "bank_transfer").await;
    let without = LIST.replace("\n10002;", "\n10009;");
    c.post.lock().unwrap().points = Some(without);
    let named = "Praha 10 Květinářství & dárky, Vzorová 485/63, Praha";
    assert_eq!(
        about_parcel(&c.label(&path).await),
        ("pickup_point_closed", named)
    );
    assert!(c.sent("send").is_empty());
    c.post.lock().unwrap().points = None;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "the Post decides: {}", made.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_outlives_the_module(db: PgPool) {
    let (c, id, path) = Ctx::ready(db, "bank_transfer").await;
    c.label(&path).await;
    let off = json!({"enabled": false});
    c.ok(Call::put("/admin/v1/modules/balikovna/enabled", off))
        .await;
    let order = c.order("bank_transfer", SHOP).await;
    let (_, preview) = c.phone.preview(&order).await;
    assert!(!preview.to_string().contains("\"balikovna_point\""));
    let taken = [("21", "2026-12-20")];
    assert_eq!(c.track(&id, &taken).await.0, "shipped");
    c.ok(Call::get(&format!("{path}/label"))).await;
    assert_eq!(
        c.detail(&id).await["order"]["shipping"]["pickup_point"]["id"],
        SHOP
    );
}
