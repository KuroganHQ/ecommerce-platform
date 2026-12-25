//! Answers as PayPal's sandbox did on 2026-12-25: a repeated request ID gets the first order back
//! whatever the amount, an order has one capture, and a refused one leaves it `APPROVED`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use commerce::payments::paypal::PayPal;
use serde_json::{Value, json};

use crate::order_edits::{SLOW, Trouble};

pub(crate) const NOTIFY: &str = "https://api.shop.example/webhooks/paypal";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Capture {
    Completes,
    Waits,
    Refuses(&'static str),
    IsLost,
    CompletesWithoutAnswer,
    WaitsWithoutAnswer,
}

#[derive(Clone)]
pub(crate) struct PaypalStub {
    pub(crate) orders: Arc<Mutex<HashMap<String, Value>>>,
    pub(crate) sent: Arc<Mutex<Vec<Value>>>,
    pub(crate) requests: Arc<Mutex<HashMap<String, String>>>,
    pub(crate) capture: Arc<Mutex<Capture>>,
    pub(crate) captures: Arc<Mutex<Vec<String>>>,
    pub(crate) reads: Arc<Mutex<usize>>,
    pub(crate) expected_reads: Arc<Mutex<Vec<String>>>,
    pub(crate) token: Arc<Mutex<usize>>,
    pub(crate) refuses_keys: Arc<Mutex<bool>>,
    pub(crate) tokens_given: Arc<Mutex<usize>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) refuses_starts: Arc<Mutex<bool>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
}

impl Default for PaypalStub {
    fn default() -> Self {
        Self {
            orders: Arc::default(),
            sent: Arc::default(),
            requests: Arc::default(),
            capture: Arc::new(Mutex::new(Capture::Completes)),
            captures: Arc::default(),
            reads: Arc::default(),
            expected_reads: Arc::default(),
            token: Arc::default(),
            refuses_keys: Arc::default(),
            tokens_given: Arc::default(),
            trouble: Arc::default(),
            refuses_starts: Arc::default(),
            held: Arc::default(),
        }
    }
}

type Answer = (StatusCode, Json<Value>);
const DOWN: Answer = (StatusCode::BAD_GATEWAY, Json(Value::Null));

fn refused(issue: &str) -> Answer {
    let body = json!({"name": "UNPROCESSABLE_ENTITY", "details": [{"issue": issue}]});
    (StatusCode::UNPROCESSABLE_ENTITY, Json(body))
}

impl PaypalStub {
    pub(crate) async fn client(&self) -> PayPal {
        let router = axum::Router::new()
            .route("/v1/oauth2/token", post(token))
            .route("/v2/checkout/orders", post(create))
            .route("/v2/checkout/orders/{id}", get(read))
            .route("/v2/checkout/orders/{id}/capture", post(capture))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        PayPal::new(&url, Some(NOTIFY)).unwrap()
    }

    pub(crate) fn customer_agrees(&self, id: &str) {
        let mut orders = self.orders.lock().unwrap();
        let order = orders.get_mut(id).unwrap();
        assert_eq!(order["status"], "PAYER_ACTION_REQUIRED", "agreed twice");
        order["status"] = json!("APPROVED");
    }

    pub(crate) fn captures_will(&self, what: Capture) {
        *self.capture.lock().unwrap() = what;
    }

    pub(crate) fn capture_becomes(&self, id: &str, status: &str) {
        let mut orders = self.orders.lock().unwrap();
        let unit = &mut orders.get_mut(id).unwrap()["purchase_units"][0];
        unit["payments"]["captures"][0]["status"] = json!(status);
    }

    pub(crate) fn expects_a_question(&self, id: &str) {
        self.expected_reads.lock().unwrap().push(id.to_owned());
    }

    pub(crate) fn is_captured_without_an_answer(&self, id: &str) {
        self.customer_agrees(id);
        self.captures_will(Capture::IsLost);
    }

    /// How a payment ends, also one whose capture was asked for and got no answer.
    pub(crate) fn ends(&self, id: &str, status: &'static str) {
        let refuses = Capture::Refuses("INSTRUMENT_DECLINED");
        let declined = status == "DECLINED";
        self.captures_will(if declined {
            refuses
        } else {
            Capture::Completes
        });
        let was_asked = self.captures.lock().unwrap().iter().any(|o| o == id);
        let mut orders = self.orders.lock().unwrap();
        let order = orders.get_mut(id).unwrap();
        if !was_asked {
            order["status"] = json!("APPROVED");
            return;
        }
        let unit = &mut order["purchase_units"][0];
        if unit["payments"].is_null() {
            let taken = json!({"id": format!("C{id}"), "status": status, "amount": unit["amount"]});
            unit["payments"] = json!({ "captures": [taken] });
        }
    }

    pub(crate) fn asked(&self) -> [usize; 2] {
        let captures = self.captures.lock().unwrap().len();
        [*self.reads.lock().unwrap(), captures]
    }

    fn knows(&self, headers: &HeaderMap) -> bool {
        headers["authorization"] == format!("Bearer t{}", self.token.lock().unwrap())
    }
}

const NO_TOKEN: Answer = (StatusCode::UNAUTHORIZED, Json(Value::Null));

async fn token(State(s): State<PaypalStub>) -> Answer {
    if *s.refuses_keys.lock().unwrap() {
        return NO_TOKEN;
    }
    *s.tokens_given.lock().unwrap() += 1;
    let token = format!("t{}", s.token.lock().unwrap());
    let given = json!({"access_token": token, "token_type": "Bearer", "expires_in": 32400});
    (StatusCode::OK, Json(given))
}

async fn create(
    State(s): State<PaypalStub>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Answer {
    if !s.knows(&headers) {
        return NO_TOKEN;
    }
    if *s.refuses_starts.lock().unwrap() {
        return refused("CURRENCY_NOT_SUPPORTED");
    }
    let request = headers["paypal-request-id"].to_str().unwrap().to_owned();
    assert_eq!(headers["prefer"], "return=representation");
    let next = format!("{:017}", s.requests.lock().unwrap().len() + 1);
    let known = s.requests.lock().unwrap().get(&request).cloned();
    let id = known.clone().unwrap_or(next);
    if known.is_none() {
        let unit = &body["purchase_units"][0];
        let link = format!("https://paypal.test/checkoutnow?token={id}");
        let order = json!({
            "id": id, "intent": "CAPTURE", "status": "PAYER_ACTION_REQUIRED",
            "purchase_units": [{"amount": unit["amount"], "custom_id": unit["custom_id"],
                                "invoice_id": unit["invoice_id"]}],
            "links": [{"rel": "self", "href": "https://api.paypal.test/x"},
                      {"rel": "payer-action", "href": link}],
        });
        s.orders.lock().unwrap().insert(id.clone(), order);
        s.requests.lock().unwrap().insert(request, id.clone());
    }
    s.sent.lock().unwrap().push(body);
    drop(s.held.read().await);
    let order = s.orders.lock().unwrap()[&id].clone();
    let made = if known.is_some() {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    (made, Json(order))
}

async fn read(State(s): State<PaypalStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers) {
        return NO_TOKEN;
    }
    let is_expected = {
        let mut expected = s.expected_reads.lock().unwrap();
        let place = expected.iter().position(|known| *known == id);
        place.map(|place| expected.remove(place)).is_some()
    };
    let trouble = s.trouble.lock().unwrap().filter(|_| !is_expected);
    *s.reads.lock().unwrap() += usize::from(!is_expected);
    if trouble == Some(Trouble::Slow) {
        tokio::time::sleep(SLOW).await;
    }
    if trouble.is_some() {
        return DOWN;
    }
    match s.orders.lock().unwrap().get(&id) {
        Some(order) => (StatusCode::OK, Json(order.clone())),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"name": "RESOURCE_NOT_FOUND"})),
        ),
    }
}

async fn capture(
    State(s): State<PaypalStub>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Answer {
    assert!(s.knows(&headers));
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["prefer"], "return=representation");
    assert!(!headers["paypal-request-id"].is_empty());
    s.captures.lock().unwrap().push(id.clone());
    drop(s.held.read().await);
    let does = *s.capture.lock().unwrap();
    let mut orders = s.orders.lock().unwrap();
    let order = orders.get_mut(&id).unwrap();
    if order["purchase_units"][0]["payments"]["captures"].is_array() {
        return refused("ORDER_ALREADY_CAPTURED");
    }
    if order["status"] != "APPROVED" {
        return refused("ORDER_NOT_APPROVED");
    }
    let status = match does {
        Capture::IsLost => return DOWN,
        Capture::Refuses(issue) => return refused(issue),
        Capture::Waits | Capture::WaitsWithoutAnswer => "PENDING",
        Capture::Completes | Capture::CompletesWithoutAnswer => "COMPLETED",
    };
    order["status"] = json!("COMPLETED");
    let unit = &mut order["purchase_units"][0];
    let taken = json!({"id": format!("C{id}"), "status": status, "amount": unit["amount"]});
    unit["payments"] = json!({ "captures": [taken] });
    if matches!(
        does,
        Capture::CompletesWithoutAnswer | Capture::WaitsWithoutAnswer
    ) {
        return DOWN;
    }
    (StatusCode::CREATED, Json(order.clone()))
}
