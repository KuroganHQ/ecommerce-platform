//! Answers as Besteron documents them. Besteron cannot cancel: a payment nobody touched is over
//! by itself when the deadline asks, and only the question of an opened link still finds it open.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use commerce::payments::besteron::Besteron;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::order_edits::{SLOW, Trouble};

pub(crate) const NOTIFY: &str = "http://api.test/webhooks/besteron";
const KEYS: [(&str, &str); 2] = [("gate", "pay-key"), ("passive", "api-key")];

#[derive(Clone, Default)]
pub(crate) struct BesteronStub {
    pub(crate) started: Arc<Mutex<Vec<Value>>>,
    pub(crate) payments: Arc<Mutex<HashMap<String, Value>>>,
    pub(crate) stays_open: Arc<Mutex<bool>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) refuses_starts: Arc<Mutex<bool>>,
    pub(crate) unexpected_reads: Arc<Mutex<usize>>,
    pub(crate) expected_reads: Arc<Mutex<Vec<String>>>,
    pub(crate) token: Arc<Mutex<usize>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
}

type Answer = (StatusCode, Json<Value>);
const DOWN: Answer = (StatusCode::BAD_GATEWAY, Json(Value::Null));
const UNAUTHORIZED: Answer = (StatusCode::UNAUTHORIZED, Json(Value::Null));

impl BesteronStub {
    pub(crate) async fn client(&self) -> Besteron {
        let router = axum::Router::new()
            .route("/{service}/oauth2/token", post(token))
            .route("/gate/payment-intents", post(create))
            .route("/passive/payment-intents/{id}", post(read))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/SERVICE", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Besteron::new(&url, Some(NOTIFY)).unwrap()
    }

    pub(crate) fn expects_the_question_of_an_opened_link(&self, attempt: &Value) {
        if attempt["method"] == "besteron" {
            let id = attempt["provider_ref"].as_str().unwrap().to_owned();
            self.expected_reads.lock().unwrap().push(id);
        }
    }

    pub(crate) fn status(&self, id: &str) -> String {
        let payments = self.payments.lock().unwrap();
        payments[id]["status"].as_str().unwrap().to_owned()
    }

    pub(crate) fn becomes(&self, id: &str, status: &str, method: Value) {
        self.change(id, "status", json!(status));
        self.change(id, "selectedPaymentMethod", method);
    }

    pub(crate) fn change(&self, id: &str, field: &str, value: Value) {
        self.payments.lock().unwrap().get_mut(id).unwrap()[field] = value;
    }

    fn knows(&self, headers: &HeaderMap, service: &str) -> bool {
        headers["authorization"] == format!("Bearer {service}{}", self.token.lock().unwrap())
    }
}

async fn token(State(s): State<BesteronStub>, Path(service): Path<String>, body: String) -> Answer {
    let key = KEYS
        .into_iter()
        .find(|(name, _)| *name == service)
        .unwrap()
        .1;
    if !body.ends_with(&format!("client_secret={key}")) {
        return UNAUTHORIZED;
    }
    let token = format!("{service}{}", s.token.lock().unwrap());
    let body = json!({"token_type": "bearer", "access_token": token, "expires_in": 600});
    (StatusCode::OK, Json(body))
}

async fn create(
    State(s): State<BesteronStub>,
    headers: HeaderMap,
    Json(intent): Json<Value>,
) -> Answer {
    if !s.knows(&headers, "gate") {
        return UNAUTHORIZED;
    }
    let listed = |field: &str| !intent[field].as_array().unwrap().is_empty();
    if *s.refuses_starts.lock().unwrap() || !listed("paymentMethods") || !listed("items") {
        let error =
            json!({"errorCode": "PAYMENT_INTENT_ERROR", "errorMessage": "Invalid request."});
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"data": null, "errors": [error]})),
        );
    }
    let id = Uuid::new_v4().to_string();
    let made = json!({"transactionId": id, "status": "Created", "selectedPaymentMethod": null,
                      "createdAt": chrono::Utc::now().to_rfc3339(), "paymentIntent": intent});
    s.payments.lock().unwrap().insert(id.clone(), made);
    s.started.lock().unwrap().push(intent);
    drop(s.held.read().await);
    let link = format!("https://gate.test/widget?sh=hash-{id}");
    let data = json!({"transactionId": id, "securityHash": "x", "redirectUrl": link});
    (StatusCode::OK, Json(json!({ "data": data })))
}

async fn read(State(s): State<BesteronStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers, "passive") {
        return UNAUTHORIZED;
    }
    let is_expected = {
        let mut expected = s.expected_reads.lock().unwrap();
        let place = expected.iter().position(|known| *known == id);
        place.map(|place| expected.remove(place)).is_some()
    };
    if !s.payments.lock().unwrap().contains_key(&id) {
        return (StatusCode::NO_CONTENT, Json(Value::Null));
    }
    if !is_expected {
        *s.unexpected_reads.lock().unwrap() += 1;
        let trouble = *s.trouble.lock().unwrap();
        if trouble == Some(Trouble::Slow) {
            tokio::time::sleep(SLOW).await;
        }
        if matches!(trouble, Some(Trouble::Slow | Trouble::Down)) {
            return DOWN;
        }
        if s.status(&id) == "Created" && !*s.stays_open.lock().unwrap() {
            s.becomes(&id, "Timeouted", Value::Null);
            drop(s.held.read().await);
        }
    }
    let said = s.payments.lock().unwrap()[&id].clone();
    (StatusCode::OK, Json(json!({ "transaction": said })))
}
