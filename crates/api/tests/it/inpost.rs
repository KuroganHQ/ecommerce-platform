use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::RawQuery;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;

use crate::common::*;
use crate::manual_orders;

#[derive(Clone)]
pub(crate) enum Next {
    AnswerLost,
    RequestLost,
    Held(Arc<Notify>),
    HeldThenLost(Arc<Notify>),
    Refused(&'static str),
}

#[derive(Default)]
pub(crate) struct Shipment {
    reference: String,
    paid: bool,
    payments: usize,
    expired: bool,
    views_still_unpaid: usize,
    initiated: bool,
    moved: Option<&'static str>,
    returning: bool,
}

#[derive(Default)]
pub(crate) struct InPost {
    shipments: BTreeMap<i64, Shipment>,
    next: HashMap<&'static str, Next>,
    pub(crate) calls: Vec<(&'static str, Value)>,
    pub(crate) points: Vec<Value>,
}

fn refused(status: StatusCode, error: &str) -> Response {
    let body = json!({"status": status.as_u16(), "error": error, "description": "Jan Kowalski",
                      "details": {}});
    (status, axum::Json(body)).into_response()
}

impl InPost {
    fn view(&mut self, id: i64) -> Value {
        let s = self.shipments.get_mut(&id).unwrap();
        let paid = s.paid && s.views_still_unpaid == 0;
        let made = chrono::Utc::now()
            - chrono::Duration::minutes(if s.views_still_unpaid > 0 { 6 } else { 0 });
        s.views_still_unpaid = s.views_still_unpaid.saturating_sub(1);
        let status = match (paid, s.expired) {
            (true, _) => "bought",
            (_, true) => "expired",
            _ => "selected",
        };
        let status_now = if paid { "confirmed" } else { "offer_selected" };
        json!({"id": id, "status": s.moved.unwrap_or(status_now),
               "return_tracking_number": s.returning.then_some("5200"),
               "tracking_number": paid.then(|| format!("6200{id}")),
               "selected_offer": {"id": id + 1000, "status": status},
               "transactions": if s.initiated { json!([{"status": "initiated"}]) } else { json!([]) },
               "created_at": made.to_rfc3339()})
    }

    fn answer(&mut self, operation: &str, id: i64, body: &Value) -> Response {
        if operation == "create" && body["parcels"][0]["id"].is_null() {
            return refused(StatusCode::BAD_REQUEST, "validation_failed");
        }
        if operation == "create" {
            let id = 1 + self.shipments.len() as i64;
            let new = Shipment {
                reference: body["reference"].as_str().unwrap().to_owned(),
                paid: body["only_choice_of_offer"] != true,
                payments: 0,
                expired: false,
                views_still_unpaid: 0,
                initiated: false,
                moved: None,
                returning: false,
            };
            self.shipments.insert(id, new);
            return (StatusCode::CREATED, axum::Json(self.view(id))).into_response();
        }
        if operation == "points" {
            let asked = body.as_str().unwrap_or_default();
            let named = |p: &&Value| match asked.strip_prefix("name=") {
                Some(name) => p["name"] == name,
                None => true,
            };
            let items: Vec<_> = self.points.iter().filter(named).collect();
            return axum::Json(json!({"count": items.len(), "items": items})).into_response();
        }
        if operation == "organization" {
            return axum::Json(json!({"id": 1001, "services": []})).into_response();
        }
        let Some(s) = self.shipments.get_mut(&id) else {
            return refused(StatusCode::NOT_FOUND, "resource_not_found");
        };
        match operation {
            "buy" if s.paid && s.views_still_unpaid == 0 || body["offer_id"] != id + 1000 => {
                refused(StatusCode::BAD_REQUEST, "offer_unavailable")
            }
            "buy" if s.expired => refused(StatusCode::BAD_REQUEST, "offer_expired"),
            "buy" => {
                s.paid = true;
                s.payments += 1;
                axum::Json(self.view(id)).into_response()
            }
            "label" if s.paid => format!("%PDF {id}").into_response(),
            "label" | "delete" => refused(StatusCode::BAD_REQUEST, "invalid_action"),
            _ => axum::Json(self.view(id)).into_response(),
        }
    }
}

pub(crate) type Shared = Arc<Mutex<InPost>>;

async fn answer(
    inpost: Shared,
    method: Method,
    path: String,
    query: String,
    headers: HeaderMap,
    body: String,
) -> Response {
    let parts: Vec<_> = path.trim_start_matches("v1/").split('/').collect();
    let (operation, id) = match (method.as_str(), parts.as_slice()) {
        ("GET", ["points"]) => ("points", "0"),
        ("GET", ["organizations", id]) => ("organization", *id),
        ("POST", ["organizations", id, "shipments"]) => ("create", *id),
        ("GET", ["shipments", id]) => ("show", *id),
        ("POST", ["shipments", id, "buy"]) => ("buy", *id),
        ("GET", ["shipments", id, "label"]) => ("label", *id),
        ("DELETE", ["shipments", id]) => ("delete", *id),
        other => panic!("{other:?} is not a call we make"),
    };
    if headers["authorization"] != "Bearer good-token" {
        return refused(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if parts[0] == "organizations" && id != "1001" {
        return refused(StatusCode::FORBIDDEN, "access_forbidden");
    }
    let (response, next) = {
        let body = match operation {
            "points" => json!(query),
            _ => serde_json::from_str(&body).unwrap_or_default(),
        };
        let mut inpost = inpost.lock().unwrap();
        let next = inpost.next.remove(operation);
        let response = match next {
            Some(Next::RequestLost) => StatusCode::BAD_GATEWAY.into_response(),
            Some(Next::Refused(error)) => refused(StatusCode::BAD_REQUEST, error),
            _ => inpost.answer(operation, id.parse().unwrap(), &body),
        };
        inpost.calls.push((operation, body));
        (response, next)
    };
    match next {
        Some(Next::AnswerLost) => StatusCode::BAD_GATEWAY.into_response(),
        Some(Next::Held(until)) => {
            until.notified().await;
            response
        }
        Some(Next::HeldThenLost(until)) => {
            until.notified().await;
            StatusCode::BAD_GATEWAY.into_response()
        }
        _ => response,
    }
}

async fn stand_in() -> (String, Shared) {
    let inpost = Shared::default();
    let shared = inpost.clone();
    let handler = move |method: Method,
                        axum::extract::Path(path): axum::extract::Path<String>,
                        RawQuery(query): RawQuery,
                        headers: HeaderMap,
                        body: String| {
        let query = query.unwrap_or_default();
        answer(shared.clone(), method, path, query, headers, body)
    };
    let router = axum::Router::new().route("/{*path}", axum::routing::any(handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, inpost)
}

fn carriers(url: &str) -> Option<commerce::carriers::Carriers> {
    let url = || url.to_owned();
    let secrets = Some(Arc::new(SecretBox::new(&[5; 32])));
    let carriers =
        commerce::carriers::Carriers::new(url(), url(), url(), url(), url(), url(), secrets);
    Some(carriers.unwrap().with_inpost_points(&url()))
}

pub(crate) struct Ctx {
    pub(crate) phone: manual_orders::Ctx,
    pub(crate) runtime: PgPool,
    owner: String,
    pub(crate) inpost: Shared,
}

fn account() -> Value {
    json!({"organization_id": "1001", "token": "good-token", "parcel_size": "B"})
}

const IN_PLN: &str = "WITH list AS (UPDATE price_lists SET currency = 'PLN'
         WHERE id = (SELECT price_list_id FROM markets WHERE code = 'cz'))
     UPDATE markets SET currency = 'PLN', country_codes = '{PL,CZ}' WHERE code = 'cz'";

const IN_CZK: &str = "WITH list AS (UPDATE price_lists SET currency = 'CZK'
         WHERE id = (SELECT price_list_id FROM markets WHERE code = 'cz'))
     UPDATE markets SET currency = 'CZK' WHERE code = 'cz'";

const TO_POLAND: &str = "UPDATE order_addresses SET name = 'Jan Kowalski', company = NULL,
     street = 'Długa 12 m. 3', city = 'Warszawa', postal_code = '02677', country = 'PL',
     phone = '+48 888 000 000'";

impl Ctx {
    pub(crate) async fn new(db: PgPool) -> Self {
        let runtime = testkit::runtime_pool(&db, 4).await;
        let mut phone = manual_orders::setup(db).await;
        let (url, inpost) = stand_in().await;
        phone.s.carriers = carriers(&url);
        testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
        Self {
            phone,
            runtime,
            owner: sign(&claims("owner")),
            inpost,
        }
    }

    pub(crate) async fn ready(db: PgPool) -> (Self, String, String) {
        let c = Self::new(db).await;
        c.save(account()).await;
        assert_eq!(c.check().await, "passed");
        let on = json!({"enabled": true});
        c.ok(Call::put("/admin/v1/modules/inpost/enabled", on))
            .await;
        c.run(IN_PLN).await;
        let method = json!({"market_id": c.phone.shop.cz, "carrier": "inpost_address",
                            "name_i18n": {"cs": "InPost"}, "price_minor": 9900,
                            "cod_allowed": true});
        c.ok(Call::post("/admin/v1/shipping-methods", method).key("method"))
            .await;
        let (status, body) = c.place(&c.order().await, "order").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        c.run("UPDATE orders SET payment_method = 'bank_transfer'")
            .await;
        let id = body["order_id"].as_str().unwrap().to_owned();
        let path = format!("/admin/v1/orders/{id}/shipment");
        (c, id, path)
    }

    pub(crate) async fn order(&self) -> Value {
        let methods = self.ok(Call::get("/admin/v1/shipping-methods")).await;
        let methods = methods["items"].as_array().unwrap();
        let inpost = methods.iter().find(|m| m["carrier"] == "inpost_address");
        let mut order = self.phone.order("cod");
        order["shipping"] = json!({ "method_id": inpost.unwrap()["id"] });
        order["contact"]["phone"] = json!("+48 888 000 000");
        order["addresses"]["billing"] = json!({"name": "Jan Kowalski", "street": "Długa 12 m. 3",
            "city": "Warszawa", "postal_code": "02677", "country": "PL"});
        order
    }

    pub(crate) async fn place(&self, order: &Value, key: &str) -> (StatusCode, Value) {
        let (_, preview) = self.phone.preview(order).await;
        let total = &preview["checkout"]["totals"]["total"];
        let body = json!({"order": order, "total_minor": total["amount_minor"],
                          "currency": total["currency"]});
        self.admin(Call::post("/admin/v1/orders", body).key(key))
            .await
    }

    pub(crate) async fn shopper(
        &self,
        cart: &str,
        call: Call<'_>,
    ) -> (StatusCode, Value, Response) {
        let shop = &self.phone.shop;
        call.header("x-storefront-token", shop.token.clone())
            .header("x-market", shop.cz.to_string())
            .header("x-shop-origin", shop.origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .header("x-cart-token", cart)
            .send(&self.phone.s)
            .await
    }

    pub(crate) async fn checkout_cart(&self) -> String {
        let new = Call::post("/storefront/v1/cart", json!({}));
        let (_, _, res) = self.shopper("", new).await;
        let cart = res.headers()["x-cart-token"].to_str().unwrap();
        let line = json!({"variant_id": self.phone.shop.variants[0], "quantity": 1});
        let line = Call::post("/storefront/v1/cart/lines", line);
        assert_eq!(self.shopper(cart, line).await.0, StatusCode::OK);
        let handoff = Call::post("/storefront/v1/cart/handoff", json!({}));
        let token = self.shopper(cart, handoff).await.1["token"].clone();
        let handoff = Call::post("/storefront/v1/checkout/handoff", json!({ "token": token }));
        let (_, body, _) = self.shopper("", handoff).await;
        body["cart_token"].as_str().unwrap().to_owned()
    }

    pub(crate) async fn step(&self, cart: &str, step: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/storefront/v1/checkout/{step}");
        let (status, body, _) = self.shopper(cart, Call::put(&path, body)).await;
        (status, body)
    }

    pub(crate) async fn shopper_places(
        &self,
        cart: &str,
        view: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let body = json!({"version": view["cart"]["version"],
            "total_minor": view["totals"]["total"]["amount_minor"],
            "accept_terms": true, "accept_withdrawal": true});
        let call = Call::post("/storefront/v1/checkout/place-order", body).key(key);
        let (status, body, _) = self.shopper(cart, call).await;
        (status, body)
    }

    pub(crate) async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.owner).tenant(self.phone.shop.tenant);
        let (status, body, _) = call.send(&self.phone.s).await;
        (status, body)
    }

    pub(crate) async fn ok(&self, call: Call<'_>) -> Value {
        let (status, body) = self.admin(call).await;
        assert!(status.is_success(), "{status} {body}");
        body
    }

    pub(crate) async fn save(&self, account: Value) -> Value {
        let body = json!({ "settings": account });
        self.ok(Call::put("/admin/v1/modules/inpost/account", body))
            .await
    }

    pub(crate) async fn check(&self) -> String {
        let checked = self
            .ok(Call::post("/admin/v1/modules/inpost/check", json!({})))
            .await;
        checked["check"]["result"].as_str().unwrap().to_owned()
    }

    pub(crate) async fn run(&self, sql: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    pub(crate) async fn label(&self, path: &str) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({}))).await
    }

    pub(crate) async fn label_after_looking(
        &self,
        path: &str,
        parcel: &str,
    ) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({ "confirmed_parcel": parcel })))
            .await
    }

    pub(crate) async fn many(&self, order: &str) -> Value {
        let body = json!({"kind": "labels", "order_ids": [order]});
        let made = self.ok(Call::post("/admin/v1/documents", body)).await;
        made["failures"][0].clone()
    }

    pub(crate) async fn track(&self, order: &str, status: &'static str) -> Value {
        self.shipment(1, |s| s.moved = Some(status));
        self.run("UPDATE shipments SET tracked_at = NULL").await;
        let s = &self.phone.s;
        let carriers = s.carriers.as_ref().unwrap();
        commerce::fulfillment::track_due(&self.runtime, carriers, &s.public_urls, 10)
            .await
            .unwrap();
        self.ok(Call::get(&format!("/admin/v1/orders/{order}")))
            .await
    }

    pub(crate) async fn noted(&self, order: &str, parcel: &str) -> String {
        let path = format!("/admin/v1/orders/{order}");
        let detail = self.ok(Call::get(&path)).await;
        let shipments = detail["shipments"].as_array().unwrap();
        let of_parcel = shipments.iter().find(|s| s["carrier_ref"] == parcel);
        let note = &of_parcel.unwrap()["carrier_status"];
        note.as_str().unwrap_or_default().to_owned()
    }

    pub(crate) fn next(&self, operation: &'static str, next: Next) {
        self.inpost.lock().unwrap().next.insert(operation, next);
    }

    pub(crate) fn shipment(&self, id: i64, change: impl FnOnce(&mut Shipment)) {
        change(self.inpost.lock().unwrap().shipments.get_mut(&id).unwrap());
    }

    pub(crate) fn calls(&self, operation: &str) -> usize {
        let inpost = self.inpost.lock().unwrap();
        inpost.calls.iter().filter(|(o, _)| *o == operation).count()
    }

    pub(crate) fn paid(&self) -> Vec<i64> {
        let inpost = self.inpost.lock().unwrap();
        let paid = inpost.shipments.iter().filter(|(_, s)| s.paid);
        paid.map(|(id, _)| *id).collect()
    }

    pub(crate) async fn until_called(&self, operation: &str, times: usize) {
        for _ in 0..500 {
            if self.calls(operation) >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{operation} was not called {times} times");
    }

    pub(crate) async fn one_label_of_one_paid_parcel(&self, id: &str) -> Value {
        let detail = self.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        let shipments = detail["shipments"].as_array().unwrap();
        let live: Vec<_> = shipments
            .iter()
            .filter(|s| s["status"] != "cancelled")
            .collect();
        assert_eq!(live.len(), 1, "{detail}");
        assert_eq!(live[0]["status"], "label_created");
        let paid = self.paid();
        assert_eq!(paid.len(), 1, "one paid parcel at InPost");
        let payments = self.inpost.lock().unwrap().shipments[&paid[0]].payments;
        assert_eq!(payments, 1, "paid once");
        assert_eq!(live[0]["carrier_ref"], json!(paid[0].to_string()));
        assert_eq!(live[0]["tracking_number"], format!("6200{}", paid[0]));
        live[0].clone()
    }
}

pub(crate) fn about_parcel(answer: &(StatusCode, Value)) -> (&str, &str) {
    let text = |key: &str| answer.1[key].as_str().unwrap_or_default();
    (text("code"), text("field"))
}

pub(crate) fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    let (status, body) = answer;
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_never_pays_for_two_parcels(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("create", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    assert!(c.paid().is_empty(), "creating costs nothing");
    c.next("buy", Next::RequestLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "2"));
    c.shipment(2, |s| s.expired = true);
    c.next("buy", Next::AnswerLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "3"));
    assert_eq!(c.paid(), [3], "InPost took the purchase");
    c.next("label", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("create"), c.calls("buy")), (3, 2));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_purchase_whose_answer_is_lost_is_never_sent_again(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    c.shipment(1, |s| s.views_still_unpaid = 2);
    c.next("show", Next::AnswerLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    c.run("UPDATE shipments SET carrier_status = NULL, updated_at = now() - interval '1 hour'")
        .await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("create"), c.calls("buy")), (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_inposts_word_about_the_parcel_ends_the_doubt_about_a_purchase(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    c.shipment(1, |s| s.views_still_unpaid = 2);
    let refused_account = async |between: &str| {
        let mut other = account();
        other["token"] = json!("other-token");
        c.save(other).await;
        let refused = c.label(&path).await;
        assert_eq!(code(&refused), (422, "carrier_login_refused"), "{between}");
        assert_eq!(
            c.noted(&id, "1").await,
            "carrier_state_unknown",
            "{between}"
        );
        c.save(account()).await;
    };

    refused_account("after the lost answer").await;
    c.next("show", Next::RequestLost);
    let silent = c.label(&path).await;
    assert_eq!(about_parcel(&silent), ("carrier_state_unknown", "1"));
    refused_account("after a silent InPost").await;
    c.run("UPDATE shipments SET carrier_status = NULL, updated_at = now() - interval '1 hour'")
        .await;
    refused_account("after a process that died").await;

    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("create"), c.calls("buy")), (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_never_offered_for_sale_is_bought_by_the_next_click(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("show", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("create"), c.calls("buy")), (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_purchase_inpost_shows_late_is_not_made_again(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.shipment(1, |s| s.views_still_unpaid = 2);
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!(c.calls("create"), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shipment_inpost_does_not_know_is_not_replaced(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.next("show", Next::Refused("resource_not_found"));
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    assert_eq!(c.noted(&id, "1").await, "carrier_state_unknown");
    c.next("show", Next::Refused("resource_not_found"));
    let many = json!({"kind": "labels", "order_ids": [id]});
    let many = c.ok(Call::post("/admin/v1/documents", many)).await;
    assert_eq!(many["failures"][0]["code"], "carrier_state_unknown");
    assert_eq!(many["failures"][0]["field"], "1");
    assert_eq!(c.calls("create"), 1);
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    c.one_label_of_one_paid_parcel(&id).await;
    c.next("delete", Next::Refused("resource_not_found"));
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(
        about_parcel(&cancelled),
        ("cancelled_label_maybe_paid", "1")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn after_a_cancellation_staff_look_at_inpost_before_a_new_label(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let maybe_paid = "cancelled_label_maybe_paid";
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.shipment(1, |s| (s.views_still_unpaid, s.initiated) = (1, true));
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (maybe_paid, "1"));

    c.next("buy", Next::RequestLost);
    c.label_after_looking(&path, "1").await;
    c.next("delete", Next::RequestLost);
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(about_parcel(&cancelled), (maybe_paid, "2"));

    let gate = Arc::new(Notify::new());
    let bought = c.calls("buy");
    c.next("buy", Next::HeldThenLost(gate.clone()));
    let cancel = async {
        c.until_called("buy", bought + 1).await;
        c.shipment(3, |s| s.views_still_unpaid = 2);
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label_after_looking(&path, "2"), cancel);
    assert_eq!(about_parcel(&cancelled), (maybe_paid, "3"));
    assert_eq!(about_parcel(&made), (maybe_paid, "3"));

    c.next("buy", Next::RequestLost);
    c.label_after_looking(&path, "3").await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    let cancel = format!("/admin/v1/orders/{id}/cancel");
    let cancelled = c.admin(Call::post(&cancel, json!({}))).await;
    assert_eq!(about_parcel(&cancelled), (maybe_paid, "4"));
    assert_eq!(c.noted(&id, "4").await, maybe_paid);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_without_the_account_may_be_paid(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.ok(Call::delete("/admin/v1/modules/inpost/account")).await;
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(
        about_parcel(&cancelled),
        ("cancelled_label_maybe_paid", "1")
    );
    c.save(account()).await;
    let again = c.label(&path).await;
    assert_eq!(about_parcel(&again), ("cancelled_label_maybe_paid", "1"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_batch_never_pays_again_for_a_label_somebody_cancelled(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.next("show", Next::Refused("resource_not_found"));
    assert_eq!(c.many(&id).await["code"], "carrier_state_unknown");
    c.admin(Call::delete(&path)).await;
    let repeated = c.many(&id).await;
    assert_eq!(repeated["code"], "cancelled_label_maybe_paid");
    assert_eq!(repeated["field"], "1");
    assert_eq!(c.paid(), [1]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_label_after_a_paid_one_needs_that_parcel_confirmed(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let locked = |parcel| ("cancelled_label_maybe_paid", parcel);
    c.label(&path).await;
    c.admin(Call::delete(&path)).await;
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(detail["shipments"][0]["blocks_new_label"], true);
    assert_eq!(about_parcel(&c.label(&path).await), locked("1"));
    let wrong = c.label_after_looking(&path, "2").await;
    assert_eq!(about_parcel(&wrong), locked("1"));
    assert_eq!(c.paid(), [1]);

    let (one, two) = tokio::join!(
        c.label_after_looking(&path, "1"),
        c.label_after_looking(&path, "1")
    );
    let mut answers = [one.0.as_u16(), two.0.as_u16()];
    answers.sort_unstable();
    assert_eq!(answers, [201, 409], "{} {}", one.1, two.1);
    assert_eq!(c.paid(), [1, 2]);

    c.admin(Call::delete(&path)).await;
    let old = c.label_after_looking(&path, "1").await;
    assert_eq!(about_parcel(&old), locked("2"));
    assert_eq!(c.paid(), [1, 2]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_blocking_parcels_are_confirmed_one_after_the_other(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let locked = |parcel| ("cancelled_label_maybe_paid", parcel);
    c.label(&path).await;
    c.admin(Call::delete(&path)).await;
    c.label_after_looking(&path, "1").await;
    c.admin(Call::delete(&path)).await;
    c.run("UPDATE shipments SET carrier_status = 'On the way' WHERE carrier_ref = '1'")
        .await;

    let wrong = c.label_after_looking(&path, "9").await;
    assert_eq!(about_parcel(&wrong), locked("1"));
    assert_eq!(c.noted(&id, "1").await, "On the way", "nothing is written");
    let first = c.label_after_looking(&path, "1").await;
    assert_eq!(about_parcel(&first), locked("2"));
    assert_eq!(c.noted(&id, "1").await, "parcel_confirmed_by_staff");
    assert_eq!(c.paid(), [1, 2]);
    let made = c.label_after_looking(&path, "2").await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(c.paid(), [1, 2, 3]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cancellation_that_died_half_way_keeps_the_lock(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    for left_behind in [
        "UPDATE shipments SET status = 'cancelled'",
        "UPDATE shipments SET carrier_status = NULL",
        "UPDATE shipments SET carrier_status = 'carrier_state_unknown'",
    ] {
        c.run(left_behind).await;
        let refused = c.label(&path).await;
        assert_eq!(
            about_parcel(&refused),
            ("cancelled_label_maybe_paid", "1"),
            "{left_behind}"
        );
    }
    assert_eq!(c.many(&id).await["field"], "1");
    assert_eq!(c.paid(), [1]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn inpost_is_sold_to_poland_in_pln_only(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    let mut order = c.order().await;
    let offers = async |order: &Value| {
        let (_, preview) = c.phone.preview(order).await;
        preview.to_string().contains("inpost_address")
    };
    assert!(offers(&order).await);
    order["addresses"]["billing"]["country"] = json!("CZ");
    order["addresses"]["billing"]["postal_code"] = json!("110 00");
    assert!(!offers(&order).await);
    let (status, body) = c.place(&order, "abroad").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    c.run(IN_CZK).await;
    assert!(!offers(&c.order().await).await);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopper_orders_inpost_with_a_polish_phone_only(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    let order = c.order().await;
    let method = order["shipping"]["method_id"].clone();
    let contact = |phone: Value| json!({"email": "jan@example.test", "phone": phone});
    let cart = c.checkout_cart().await;
    c.step(&cart, "contact", contact(Value::Null)).await;
    c.step(&cart, "addresses", order["addresses"].clone()).await;

    let polish = "+48 888 000 000";
    let with_phone = json!({"method_id": method, "phone": polish});
    let refused = c.step(&cart, "shipping", with_phone).await;
    assert_eq!(code(&refused), (422, "invalid_body"));
    let chosen = json!({ "method_id": method });
    let (_, view) = c.step(&cart, "shipping", chosen).await;
    assert_eq!(view["phone"], Value::Null);
    c.step(&cart, "payment", json!({"method": "cod"})).await;

    for (phone, why) in [
        (Value::Null, "phone_required"),
        (json!("+420 777 123 456"), "phone_not_polish"),
    ] {
        let (_, view) = c.step(&cart, "contact", contact(phone)).await;
        assert_eq!(view["missing"], json!(["phone"]), "{why}");
        let refused = c.shopper_places(&cart, &view, why).await;
        assert_eq!(code(&refused), (422, why));
    }
    let (_, view) = c.step(&cart, "contact", contact(json!(polish))).await;
    assert_eq!(view["missing"], json!([]));
    let placed = c.shopper_places(&cart, &view, "polish").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_phone_order_for_inpost_needs_a_polish_phone(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    let mut order = c.order().await;
    let czech = json!("+420 777 123 456");
    for (contact, address, why) in [
        (Value::Null, Value::Null, "phone_required"),
        (czech.clone(), Value::Null, "phone_not_polish"),
        (Value::Null, czech.clone(), "phone_not_polish"),
    ] {
        order["contact"]["phone"] = contact;
        order["addresses"]["billing"]["phone"] = address;
        let (_, preview) = c.phone.preview(&order).await;
        assert_eq!(preview["checkout"]["missing"], json!(["phone"]));
        assert_eq!(code(&c.place(&order, "refused").await), (422, why));
    }

    order["contact"]["phone"] = json!("+48 888 000 000");
    let (status, body) = c.place(&order, "polish").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["order_id"].as_str().unwrap();
    let label = c.label(&format!("/admin/v1/orders/{id}/shipment")).await;
    assert_eq!(label.0, StatusCode::CREATED, "{}", label.1);
    let InPost { calls, .. } = &*c.inpost.lock().unwrap();
    let (_, sent) = calls.iter().find(|(name, _)| *name == "create").unwrap();
    assert_eq!(sent["receiver"]["phone"], "888000000");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_corrected_address_without_a_phone_keeps_the_polish_one_for_the_label(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    let mut order = c.order().await;
    order["addresses"]["billing"]["phone"] = json!("+48 888 000 000");
    for (n, contact) in [Value::Null, json!("+420 777 123 456")]
        .into_iter()
        .enumerate()
    {
        order["contact"]["phone"] = contact;
        let (status, body) = c.place(&order, &format!("corrected-{n}")).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let path = format!("/admin/v1/orders/{}", body["order_id"].as_str().unwrap());
        let corrected = json!({"name": "Anna Nowak", "street": "Krótka 3", "city": "Kraków",
                               "postal_code": "30-624", "country": "PL"});
        c.ok(Call::put(&format!("{path}/shipping-address"), corrected))
            .await;
        let label = c.label(&format!("{path}/shipment")).await;
        assert_eq!(label.0, StatusCode::CREATED, "{}", label.1);
        let inpost = c.inpost.lock().unwrap();
        let (_, sent) = inpost.calls.iter().rfind(|(o, _)| *o == "create").unwrap();
        assert_eq!(sent["receiver"]["last_name"], "Nowak");
        assert_eq!(sent["receiver"]["phone"], "888000000");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_clicks_pay_for_one_parcel(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next("buy", Next::Held(gate.clone()));
    let others = async {
        c.until_called("buy", 1).await;
        let second = c.label(&path).await;
        let many = json!({"kind": "labels", "order_ids": [id]});
        let many = c.ok(Call::post("/admin/v1/documents", many)).await;
        c.run("UPDATE shipments SET updated_at = updated_at - interval '61 seconds'")
            .await;
        let after_a_minute = c.label(&path).await;
        gate.notify_one();
        (second, many, after_a_minute)
    };
    let (first, (second, many, after_a_minute)) = tokio::join!(c.label(&path), others);
    assert_eq!(code(&second), (409, "label_in_progress"));
    assert_eq!(many["failures"][0]["order_id"], json!(id));
    let (status, body) = after_a_minute;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(code(&first), (409, "label_in_progress"));
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("create"), c.calls("buy")), (1, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_offer_that_ended_unpaid_is_replaced(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::RequestLost);
    c.label(&path).await;
    c.shipment(1, |s| s.expired = true);
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!(c.paid(), [2]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_sets_inpost_up_and_ships_to_an_address(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let list = c.ok(Call::get("/admin/v1/modules")).await;
    let items = list["items"].as_array().unwrap();
    let inpost = items.iter().find(|m| m["key"] == "inpost").unwrap();
    assert_eq!(
        inpost["services"],
        json!(["inpost_address", "inpost_point"])
    );
    assert_eq!(inpost["countries"], json!(["PL"]));
    assert_eq!(inpost["currencies"], json!(["PLN"]));
    assert_eq!(
        inpost["settings"],
        json!({"organization_id": "1001", "parcel_size": "B"})
    );
    assert!(!list.to_string().contains("good-token"));

    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let live = c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!(
        live["tracking_url"],
        "https://inpost.pl/sledzenie-przesylek?number=62001"
    );
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    let inpost = c.inpost.lock().unwrap();
    let number = detail["order"]["number"].to_string();
    let reference = &inpost.shipments[&1].reference;
    assert!(reference.starts_with(number.trim_matches('"')));
    let (_, sent) = inpost.calls.iter().find(|(o, _)| *o == "create").unwrap();
    assert_eq!(sent["service"], "inpost_courier_standard");
    assert_eq!(sent["receiver"]["first_name"], "Jan");
    assert_eq!(sent["receiver"]["last_name"], "Kowalski");
    assert_eq!(sent["receiver"]["phone"], "888000000");
    assert_eq!(
        sent["receiver"]["address"],
        json!({"line1": "Długa 12 m. 3", "city": "Warszawa", "post_code": "02-677",
               "country_code": "PL"})
    );
    assert_eq!(
        sent["parcels"][0]["id"], "1",
        "InPost asks for it in a list of parcels"
    );
    assert_eq!(
        sent["parcels"][0]["dimensions"],
        json!({"length": 380, "width": 640, "height": 190, "unit": "mm"})
    );
    assert_eq!(
        sent["parcels"][0]["weight"],
        json!({"amount": 1.0, "unit": "kg"})
    );
    assert!(sent["sender"].is_null() && sent["cod"].is_null());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_tells_a_refused_account_from_a_silent_inpost(db: PgPool) {
    let mut c = Ctx::new(db).await;
    for (field, value) in [("token", "other-token"), ("organization_id", "1002")] {
        let mut wrong = account();
        wrong[field] = json!(value);
        c.save(wrong).await;
        assert_eq!(c.check().await, "refused", "{field}");
    }
    c.save(account()).await;
    assert_eq!(c.check().await, "passed");
    c.phone.s.carriers = carriers("http://127.0.0.1:1");
    assert_eq!(c.check().await, "unreachable");
    for (field, value) in [("organization_id", "10a"), ("parcel_size", "D")] {
        let mut wrong = account();
        wrong[field] = json!(value);
        let body = json!({ "settings": wrong });
        let answer = c
            .admin(Call::put("/admin/v1/modules/inpost/account", body))
            .await;
        assert_eq!(code(&answer), (422, "invalid_carrier_account"), "{field}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_inpost_cannot_take_is_refused_and_can_be_put_right(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    for (wrong, why) in [
        (
            "WITH contact AS (UPDATE orders SET phone = '+420 777 000 000')
             UPDATE order_addresses SET phone = '+420 777 000 000'",
            "polish_phone_needed",
        ),
        (
            "UPDATE order_addresses SET postal_code = '110 00 Praha'",
            "polish_postcode_needed",
        ),
        (
            "UPDATE order_addresses SET country = 'CZ'",
            "carrier_rejected",
        ),
        ("UPDATE orders SET currency = 'CZK'", "carrier_rejected"),
        ("UPDATE variants SET weight_g = 30000", "parcel_too_heavy"),
    ] {
        c.run(wrong).await;
        assert_eq!(code(&c.label(&path).await), (422, why), "{wrong}");
        c.run("UPDATE variants SET weight_g = 300").await;
        c.run("UPDATE orders SET currency = 'PLN'").await;
        c.run(TO_POLAND).await;
    }
    assert_eq!(c.calls("create"), 0, "nothing of that reached InPost");

    for (key, why) in [
        ("validation_failed", "recipient_refused"),
        (
            "trucker_ID_is_not_set_for_organization",
            "carrier_contract_missing",
        ),
        ("carrier_unavailable", "carrier_contract_missing"),
        ("no_carriers", "carrier_contract_missing"),
        ("resource_not_found", "carrier_login_refused"),
        ("access_forbidden", "carrier_login_refused"),
        ("something_new", "carrier_refused"),
    ] {
        c.next("create", Next::Refused(key));
        let refused = c.label(&path).await;
        assert_eq!(code(&refused), (422, why), "{key}");
        assert!(!refused.1.to_string().contains("Kowalski"));
    }
    for key in ["debt_collection", "transaction_failed"] {
        c.next("buy", Next::Refused(key));
        let refused = c.label(&path).await;
        assert_eq!(code(&refused), (422, "carrier_payment_due"), "{key}");
    }
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_delivery_is_insured_and_paid_for_once(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run(
        "UPDATE orders SET payment_method = 'cod', payment_status = 'unpaid', total_minor = 500001",
    )
    .await;
    let refused = c.label(&path).await;
    assert_eq!(code(&refused), (422, "cod_over_limit"));
    assert_eq!(refused.1["field"], "5\u{a0}000 PLN");
    assert_eq!(c.calls("create"), 0);
    c.run("UPDATE orders SET total_minor = 500000").await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    let inpost = c.inpost.lock().unwrap();
    let (_, sent) = inpost.calls.iter().find(|(o, _)| *o == "create").unwrap();
    let pln = json!({"amount": 5000.0, "currency": "PLN"});
    assert_eq!((&sent["cod"], &sent["insurance"]), (&pln, &pln));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_reason_of_a_late_refusal_stays_on_the_order(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::Refused("debt_collection"));
    c.label(&path).await;
    assert_eq!(c.noted(&id, "1").await, "carrier_payment_due");
}

#[sqlx::test(migrations = "../../migrations")]
async fn one_parcel_gets_its_own_size_and_the_next_the_usual_one(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    let wrong = c
        .admin(Call::post(&path, json!({"parcel_size": "D"})))
        .await;
    assert!(wrong.0.is_client_error(), "{}", wrong.1);
    c.ok(Call::post(&path, json!({"parcel_size": "C"}))).await;
    let (status, second) = c.place(&c.order().await, "second").await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    c.run("UPDATE orders SET payment_method = 'bank_transfer'")
        .await;
    let id = second["order_id"].as_str().unwrap();
    assert_eq!(c.many(id).await, Value::Null);
    let inpost = c.inpost.lock().unwrap();
    let created = inpost.calls.iter().filter(|(o, _)| *o == "create");
    let heights: Vec<_> = created
        .map(|(_, sent)| sent["parcels"][0]["dimensions"]["height"].clone())
        .collect();
    assert_eq!(heights, [410, 190]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_moves_by_its_status_at_inpost(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    let order = c.track(&id, "confirmed").await;
    assert_eq!(order["order"]["fulfillment_status"], "label_created");
    let order = c.track(&id, "out_for_delivery").await;
    assert_eq!(order["order"]["fulfillment_status"], "shipped");
    assert_eq!(order["shipments"][0]["carrier_status"], "out for delivery");
    let order = c.track(&id, "delivered").await;
    assert_eq!(order["order"]["fulfillment_status"], "delivered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_on_its_way_back_is_flagged_and_never_delivered(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.track(&id, "dispatched_by_sender").await;
    c.shipment(1, |s| s.returning = true);
    for status in ["returned_to_sender", "delivered"] {
        let order = c.track(&id, status).await;
        assert_eq!(order["order"]["fulfillment_status"], "shipped", "{status}");
        let shipment = &order["shipments"][0];
        assert_eq!(shipment["carrier_status"], "returned to sender", "{status}");
        let events = order["events"].as_array().unwrap();
        assert!(events.iter().any(|e| e["kind"] == "carrier_exception"));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_says_when_the_label_stays_paid(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.shipment(1, |s| s.views_still_unpaid = 1);
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(
        about_parcel(&cancelled),
        ("cancelled_label_maybe_paid", "1")
    );
    c.next("buy", Next::RequestLost);
    c.label_after_looking(&path, "1").await;
    c.shipment(2, |s| s.expired = true);
    c.ok(Call::delete(&path)).await;
    assert_eq!(c.noted(&id, "2").await, "parcel_taken_back");

    c.label(&path).await;
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(code(&cancelled), (409, "paid_label_left_at_carrier"));
    assert_eq!(c.noted(&id, "3").await, "paid_label_left_at_carrier");
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(detail["actions"]["create_label"], true);

    let gate = Arc::new(Notify::new());
    c.next("buy", Next::Held(gate.clone()));
    let bought = c.calls("buy");
    let cancel = async {
        c.until_called("buy", bought + 1).await;
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label_after_looking(&path, "3"), cancel);
    assert_eq!(code(&cancelled), (409, "paid_label_left_at_carrier"));
    assert_eq!(code(&made).0, 409, "{}", made.1);
}

impl Ctx {
    async fn cash_order(&self) {
        self.run("UPDATE orders SET payment_method = 'cod', payment_status = 'unpaid'")
            .await;
    }

    async fn paid_in_the_shop(&self, id: &str) {
        let paid = json!({"tender": "card", "collector": "merchant"});
        let collect = format!("/admin/v1/orders/{id}/cod/collect");
        self.ok(Call::post(&collect, paid)).await;
    }

    fn cash_sent(&self) -> Vec<bool> {
        let inpost = self.inpost.lock().unwrap();
        let sent = inpost.calls.iter().filter(|(o, _)| *o == "create");
        sent.map(|(_, body)| !body["cod"].is_null()).collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_inpost_refused_to_sell_is_not_bought_with_cash_paid_meanwhile(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.cash_order().await;
    c.next("buy", Next::Refused("debt_collection"));
    assert_eq!(code(&c.label(&path).await), (422, "carrier_payment_due"));
    c.paid_in_the_shop(&id).await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.paid(), c.cash_sent()), (vec![2], vec![true, false]));
    let order = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(order["label_cash"], Value::Null, "nothing to warn about");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_that_may_be_bought_is_left_alone_when_the_cash_is_paid(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.cash_order().await;
    c.next("buy", Next::AnswerLost);
    c.label(&path).await;
    c.paid_in_the_shop(&id).await;
    c.next("show", Next::RequestLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    assert_eq!((c.calls("delete"), c.calls("create")), (0, 1));

    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_of_one_paid_parcel(&id).await;
    assert_eq!((c.calls("delete"), c.cash_sent()), (0, vec![true]));
    let order = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(order["label_cash"]["too_much"], true, "staff are told");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_sold_parcel_whose_label_was_lost_gets_it_with_a_warning_about_the_cash(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.cash_order().await;
    c.next("label", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    c.paid_in_the_shop(&id).await;
    c.gets_the_label_of_the_sold_parcel(&id, &path).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_sale_told_late_and_a_lost_label_still_end_in_that_label(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.cash_order().await;
    c.next("buy", Next::AnswerLost);
    let unknown = c.label(&path).await;
    assert_eq!(about_parcel(&unknown), ("carrier_state_unknown", "1"));
    c.paid_in_the_shop(&id).await;
    c.next("label", Next::AnswerLost);
    assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    c.gets_the_label_of_the_sold_parcel(&id, &path).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_payment_inpost_has_begun_holds_the_parcel_until_it_ends(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.cash_order().await;
    c.next("buy", Next::Refused("debt_collection"));
    c.label(&path).await;
    c.paid_in_the_shop(&id).await;
    c.shipment(1, |s| s.initiated = true);
    let held = c.label(&path).await;
    assert_eq!(about_parcel(&held), ("carrier_state_unknown", "1"));
    assert_eq!(c.noted(&id, "1").await, "carrier_state_unknown");
    assert_eq!((c.calls("create"), c.calls("delete")), (1, 0));

    c.shipment(1, |s| (s.initiated, s.expired) = (false, true));
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!((c.paid(), c.cash_sent()), (vec![2], vec![true, false]));
}

impl Ctx {
    async fn gets_the_label_of_the_sold_parcel(&self, id: &str, path: &str) {
        let made = self.label(path).await;
        assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
        self.one_label_of_one_paid_parcel(id).await;
        assert_eq!((self.calls("create"), self.calls("buy")), (1, 1));
        let order = self.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        assert_eq!(order["label_cash"]["too_much"], true, "staff are warned");
    }
}
