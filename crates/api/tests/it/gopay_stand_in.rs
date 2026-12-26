use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use commerce::payments::gopay::GoPay;
use serde_json::{Value, json};

use crate::order_edits::{SLOW, Trouble};

pub(crate) const NOTIFY: &str = "http://api.test/webhooks/gopay";
pub(crate) const SECRET: &str = "cs_never-shown";
pub(crate) const PAYMENT_SECRET: &str = "ps_never-kept";

#[derive(Clone, Default)]
pub(crate) struct GopayStub {
    pub(crate) started: Arc<Mutex<Vec<Value>>>,
    pub(crate) payments: Arc<Mutex<HashMap<String, Value>>>,
    pub(crate) stays_open: Arc<Mutex<bool>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) refuses_starts: Arc<Mutex<bool>>,
    pub(crate) unexpected_reads: Arc<Mutex<usize>>,
    pub(crate) expected_reads: Arc<Mutex<Vec<String>>>,
    pub(crate) deletes: Arc<Mutex<usize>>,
    asked_after_a_refused_end: Arc<Mutex<Vec<String>>>,
    pub(crate) refunds: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    pub(crate) refunds_are: Arc<Mutex<&'static str>>,
    pub(crate) refunds_asked: Arc<Mutex<Vec<Value>>>,
    pub(crate) token: Arc<Mutex<usize>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
}

type Answer = (StatusCode, Json<Value>);
const DOWN: Answer = (StatusCode::BAD_GATEWAY, Json(Value::Null));

fn refused(status: StatusCode) -> Answer {
    let body = json!({"code": status.as_u16(), "error": "X", "message": "in English"});
    (status, Json(body))
}

impl GopayStub {
    pub(crate) async fn client(&self) -> GoPay {
        let router = axum::Router::new()
            .route("/oauth2/token", post(token))
            .route("/eshops/{goid}/events", get(events))
            .route("/eshops/{goid}/payments", post(create))
            .route("/payments/{id}", get(read).delete(end))
            .route("/payments/{id}/refunds", get(refunds).post(refund))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        GoPay::new(&url, Some(NOTIFY)).unwrap()
    }

    pub(crate) fn expects_the_question_of_an_opened_link(&self, attempt: &Value) {
        if attempt["method"] == "gopay" {
            let id = attempt["provider_ref"].as_str().unwrap().to_owned();
            self.expected_reads.lock().unwrap().push(id);
        }
    }

    pub(crate) fn state(&self, id: &str) -> String {
        let payments = self.payments.lock().unwrap();
        payments[id]["state"].as_str().unwrap().to_owned()
    }

    pub(crate) fn becomes(&self, id: &str, state: &str) {
        self.change(id, "state", json!(state));
    }

    pub(crate) fn change(&self, id: &str, field: &str, value: Value) {
        self.payments.lock().unwrap().get_mut(id).unwrap()[field] = value;
    }

    pub(crate) fn has_refunded(&self, id: &str, amount: i64, state: &str, minutes_ago: i64) {
        let at = chrono::Utc::now() - chrono::Duration::minutes(minutes_ago);
        let mut all = self.refunds.lock().unwrap();
        let number: usize = all.values().map(Vec::len).sum();
        all.entry(id.to_owned()).or_default().push(json!({
            "id": (3_050_000_001 + number).to_string(),
            "state": state,
            "amount": amount,
            "currency": "CZK",
            "created_at": at.to_rfc3339(),
        }));
    }

    pub(crate) fn refund_becomes(&self, id: &str, state: &str) {
        let mut all = self.refunds.lock().unwrap();
        all.get_mut(id).unwrap().last_mut().unwrap()["state"] = json!(state);
    }

    fn knows(&self, headers: &HeaderMap) -> bool {
        headers["authorization"] == format!("Bearer t{}", self.token.lock().unwrap())
    }

    async fn trouble(&self) -> Option<Trouble> {
        let trouble = *self.trouble.lock().unwrap();
        if trouble == Some(Trouble::Slow) {
            tokio::time::sleep(SLOW).await;
        }
        trouble.filter(|t| matches!(t, Trouble::Slow | Trouble::Down))
    }
}

async fn token(State(s): State<GopayStub>, headers: HeaderMap) -> Answer {
    use base64::Engine;
    let basic = headers["authorization"].to_str().unwrap();
    let basic = basic.strip_prefix("Basic ").unwrap();
    let basic = base64::engine::general_purpose::STANDARD.decode(basic);
    if !basic.unwrap().ends_with(SECRET.as_bytes()) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    let token = format!("t{}", s.token.lock().unwrap());
    let body = json!({"token_type": "bearer", "access_token": token, "expires_in": 900});
    (StatusCode::OK, Json(body))
}

async fn events(State(s): State<GopayStub>, headers: HeaderMap) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    (StatusCode::OK, Json(json!({ "items": [] })))
}

async fn create(
    State(s): State<GopayStub>,
    headers: HeaderMap,
    Path(goid): Path<String>,
    Json(asked): Json<Value>,
) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    assert_eq!(goid, "8123456789");
    let known = ["amount", "currency", "order_number", "customer", "callback"];
    let mut fields = asked.as_object().unwrap().keys();
    let undeclared = fields.any(|field| !known.contains(&field.as_str()));
    if *s.refuses_starts.lock().unwrap() || undeclared {
        return refused(StatusCode::BAD_REQUEST);
    }
    let id = {
        let mut payments = s.payments.lock().unwrap();
        let id = (3_000_000_001 + payments.len()).to_string();
        let made = json!({
            "id": id,
            "order_number": asked["order_number"],
            "state": "CREATED",
            "amount": asked["amount"],
            "currency": asked["currency"],
            "customer": asked["customer"],
            "gw_url": format!("https://gate.test/gw/{id}"),
            "payment_secret": PAYMENT_SECRET,
        });
        payments.insert(id.clone(), made);
        id
    };
    s.started.lock().unwrap().push(asked);
    drop(s.held.read().await);
    let made = s.payments.lock().unwrap()[&id].clone();
    (StatusCode::CREATED, Json(made))
}

async fn read(State(s): State<GopayStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    let takes = |ids: &Mutex<Vec<String>>| {
        let mut ids = ids.lock().unwrap();
        let place = ids.iter().position(|known| *known == id);
        place.map(|place| ids.remove(place)).is_some()
    };
    let is_expected = takes(&s.expected_reads) || takes(&s.asked_after_a_refused_end);
    if !s.payments.lock().unwrap().contains_key(&id) {
        return refused(StatusCode::NOT_FOUND);
    }
    if !is_expected {
        *s.unexpected_reads.lock().unwrap() += 1;
        if s.trouble().await.is_some() {
            return DOWN;
        }
        if s.state(&id) == "CREATED" && !*s.stays_open.lock().unwrap() {
            s.becomes(&id, "TIMEOUTED");
            drop(s.held.read().await);
        }
    }
    let said = s.payments.lock().unwrap()[&id].clone();
    (StatusCode::OK, Json(said))
}

async fn end(State(s): State<GopayStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    *s.deletes.lock().unwrap() += 1;
    if s.trouble().await.is_some() {
        return DOWN;
    }
    if s.state(&id) != "CREATED" {
        s.asked_after_a_refused_end.lock().unwrap().push(id);
        return refused(StatusCode::CONFLICT);
    }
    s.becomes(&id, "CANCELED");
    drop(s.held.read().await);
    (StatusCode::NO_CONTENT, Json(Value::Null))
}

async fn refunds(State(s): State<GopayStub>, headers: HeaderMap, Path(id): Path<String>) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    let all = s.refunds.lock().unwrap();
    let mut newest_first = all.get(&id).cloned().unwrap_or_default();
    newest_first.reverse();
    (StatusCode::OK, Json(json!(newest_first)))
}

async fn refund(
    State(s): State<GopayStub>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(asked): Json<Value>,
) -> Answer {
    if !s.knows(&headers) {
        return refused(StatusCode::UNAUTHORIZED);
    }
    s.refunds_asked.lock().unwrap().push(asked.clone());
    let answer = *s.refunds_are.lock().unwrap();
    if let Ok(status) = answer.parse::<u16>() {
        return refused(StatusCode::from_u16(status).unwrap());
    }
    if answer.is_empty() {
        return DOWN;
    }
    s.has_refunded(&id, asked["amount"].as_i64().unwrap(), answer, 0);
    drop(s.held.read().await);
    let made = s.refunds.lock().unwrap()[&id].last().unwrap().clone();
    (StatusCode::CREATED, Json(made))
}
