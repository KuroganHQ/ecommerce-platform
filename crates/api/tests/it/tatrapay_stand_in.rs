//! TatraPayPlus as its sandbox answered on 2026-12-25: every start makes a payment of its own, a
//! cancel works only while nothing is chosen, and the status names no amount.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use commerce::payments::tatrapay::TatraPay;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::order_edits::{SLOW, Trouble};

pub(crate) const RETURN: &str = "http://api.test/webhooks/tatrapay/return";
pub(crate) const PAYING: (&str, &str) = ("PAY_METHOD_SELECTED", "RCVD");

#[derive(Clone, Default)]
pub(crate) struct TatraStub {
    pub(crate) started: Arc<Mutex<Vec<Value>>>,
    pub(crate) payments: Arc<Mutex<HashMap<String, Value>>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) refuses_starts: Arc<Mutex<bool>>,
    pub(crate) unexpected_reads: Arc<Mutex<usize>>,
    pub(crate) expected_reads: Arc<Mutex<Vec<String>>>,
    pub(crate) cancels: Arc<Mutex<Vec<String>>>,
    pub(crate) token: Arc<Mutex<usize>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
}

type Answer = (StatusCode, Json<Value>);
const DOWN: Answer = (StatusCode::BAD_GATEWAY, Json(Value::Null));

fn refused(code: &str, why: &str) -> Answer {
    let body = json!({"errorCode": code, "errorDescription": why});
    (StatusCode::BAD_REQUEST, Json(body))
}

impl TatraStub {
    pub(crate) async fn client(&self) -> TatraPay {
        let router = axum::Router::new()
            .route("/auth/oauth/v2/token", post(token))
            .route("/v1/payments", post(create))
            .route("/v1/payments/{id}/status", get(status))
            .route("/v1/payments/{id}", axum::routing::delete(cancel))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        TatraPay::new(&url, Some(RETURN)).unwrap()
    }

    /// A link is given out again only after a question.
    pub(crate) fn is_asked_when_opened(&self, attempt: &Value) {
        if attempt["method"] == "tatrapay" {
            let id = attempt["provider_ref"].as_str().unwrap().to_owned();
            self.expected_reads.lock().unwrap().push(id);
        }
    }

    pub(crate) fn authorisation(&self, id: &str) -> String {
        let payments = self.payments.lock().unwrap();
        let word = payments[id]["authorizationStatus"].as_str();
        word.unwrap().to_owned()
    }

    /// An empty status leaves it out, as for a payment by QR code.
    pub(crate) fn becomes(&self, id: &str, (authorisation, status): (&str, &str)) {
        let mut answer = json!({ "authorizationStatus": authorisation });
        if authorisation != "NEW" {
            answer["selectedPaymentMethod"] = json!("BANK_TRANSFER");
        }
        if !status.is_empty() {
            answer["status"] = json!(status);
        }
        self.payments.lock().unwrap().insert(id.to_owned(), answer);
    }

    fn knows(&self, headers: &HeaderMap) -> bool {
        let token = format!("Bearer t{}", self.token.lock().unwrap());
        assert!(
            headers["x-request-id"]
                .to_str()
                .unwrap()
                .parse::<Uuid>()
                .is_ok()
        );
        headers["authorization"] == token
    }
}

const UNKNOWN_TOKEN: StatusCode = StatusCode::UNAUTHORIZED;

async fn token(State(s): State<TatraStub>) -> Json<Value> {
    let token = format!("t{}", s.token.lock().unwrap());
    Json(json!({"access_token": token, "token_type": "Bearer", "expires_in": 86400}))
}

async fn create(State(s): State<TatraStub>, headers: HeaderMap, Json(body): Json<Value>) -> Answer {
    if !s.knows(&headers) {
        return (UNKNOWN_TOKEN, Json(json!({"errorCode": "TOKEN_INVALID"})));
    }
    let header = |name: &str| headers.get(name).map(|v| v.to_str().unwrap().to_owned());
    if *s.refuses_starts.lock().unwrap() || header("redirect-uri").as_deref() != Some(RETURN) {
        return refused("ILLEGAL_ARGUMENT", "Invalid Redirect-URI");
    }
    if header("ip-address").is_none_or(|ip| ip.parse::<std::net::IpAddr>().is_err()) {
        return refused("ILLEGAL_ARGUMENT", "Invalid IP-Address");
    }
    assert!(
        body["userData"].is_null() && body["cardDetail"].is_null(),
        "{body}"
    );
    let id = Uuid::new_v4().to_string();
    let mut sent = body;
    sent["id"] = json!(id);
    sent["language"] = json!(header("accept-language"));
    sent["ip"] = json!(header("ip-address"));
    s.started.lock().unwrap().push(sent);
    s.becomes(&id, ("NEW", ""));
    drop(s.held.read().await);
    let offers = json!([{"paymentMethod": "CARD_PAY", "isAvailable": false},
                        {"paymentMethod": "BANK_TRANSFER", "isAvailable": true}]);
    let made = json!({"paymentId": id, "availablePaymentMethods": offers,
                      "tatraPayPlusUrl": format!("https://bank.test/v1/auth?paymentId={id}")});
    (StatusCode::CREATED, Json(made))
}

async fn status(State(s): State<TatraStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers) {
        return (UNKNOWN_TOKEN, Json(json!({"errorCode": "TOKEN_INVALID"})));
    }
    let is_expected = {
        let mut expected = s.expected_reads.lock().unwrap();
        let place = expected.iter().position(|known| *known == id);
        place.map(|place| expected.remove(place)).is_some()
    };
    let trouble = *s.trouble.lock().unwrap();
    if !is_expected {
        *s.unexpected_reads.lock().unwrap() += 1;
        if trouble == Some(Trouble::Slow) {
            tokio::time::sleep(SLOW).await;
        }
        if matches!(trouble, Some(Trouble::Slow | Trouble::Down)) {
            return DOWN;
        }
    }
    match s.payments.lock().unwrap().get(&id) {
        Some(answer) => (StatusCode::OK, Json(answer.clone())),
        None => refused("PAYMENT_NOT_FOUND", "Payment not found."),
    }
}

async fn cancel(State(s): State<TatraStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    assert!(s.knows(&headers));
    s.cancels.lock().unwrap().push(id.clone());
    s.expected_reads.lock().unwrap().push(id.clone());
    if s.authorisation(&id) != "NEW" {
        return refused("NOT_ALLOWED_OPER", "Not allowed.");
    }
    s.becomes(&id, ("CANCELLED_BY_TPP", ""));
    drop(s.held.read().await);
    if *s.trouble.lock().unwrap() == Some(Trouble::CancelsWithoutAnswer) {
        return DOWN;
    }
    (StatusCode::OK, Json(Value::Null))
}
