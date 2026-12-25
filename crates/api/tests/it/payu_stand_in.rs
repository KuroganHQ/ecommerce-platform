//! PayU answers a start with 302 and shows the link only then. The same `extOrderId` with the same
//! amount gets the same order while it is open, else a refusal. A cancel always says yes: it also
//! ends an order somebody is paying at the bank, and leaves a paid one paid.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use commerce::payments::payu::PayU;
use serde_json::{Value, json};

use crate::order_edits::{SLOW, Trouble};

pub(crate) const NOTIFY: &str = "http://api.test/webhooks/payu";

#[derive(Clone, Default)]
pub(crate) struct PayuStub {
    pub(crate) orders: Arc<Mutex<HashMap<String, Value>>>,
    pub(crate) trouble: Arc<Mutex<Option<Trouble>>>,
    pub(crate) starts: Arc<Mutex<usize>>,
    pub(crate) refuses_starts: Arc<Mutex<bool>>,
    pub(crate) loses_starts: Arc<Mutex<bool>>,
    pub(crate) unexpected_reads: Arc<Mutex<usize>>,
    pub(crate) expected_reads: Arc<Mutex<Vec<String>>>,
    pub(crate) received: Arc<Mutex<usize>>,
    cut_off: Arc<Mutex<Vec<String>>>,
    pub(crate) held: Arc<tokio::sync::RwLock<()>>,
}

type Answer = (StatusCode, Json<Value>);
const DOWN: Answer = (StatusCode::BAD_GATEWAY, Json(Value::Null));

impl PayuStub {
    pub(crate) async fn client(&self) -> PayU {
        let token = async || Json(json!({"access_token": "t", "token_type": "bearer"}));
        let router = axum::Router::new()
            .route("/pl/standard/user/oauth/authorize", post(token))
            .route("/api/v2_1/orders", post(create))
            .route("/api/v2_1/orders/{id}", get(read).delete(cancel))
            .route("/api/v2_1/orders/{id}/captures", post(receive))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        PayU::new(&url, Some(NOTIFY)).unwrap()
    }

    pub(crate) fn status(&self, id: &str) -> String {
        let orders = self.orders.lock().unwrap();
        orders[id]["status"].as_str().unwrap().to_owned()
    }

    pub(crate) fn becomes(&self, id: &str, status: &str) {
        let cut_off = self.cut_off.lock().unwrap().iter().any(|o| o == id);
        assert!(
            !cut_off,
            "cancelled while the customer paid: the money is gone"
        );
        self.orders.lock().unwrap().get_mut(id).unwrap()["status"] = json!(status);
    }
}

async fn create(State(s): State<PayuStub>, Json(order): Json<Value>) -> Answer {
    for field in ["customerIp", "merchantPosId", "description", "products"] {
        assert!(!order[field].is_null(), "PayU requires {field}: {order}");
    }
    if *s.refuses_starts.lock().unwrap() {
        let status = json!({"status": {"statusCode": "ERROR_VALUE_INVALID"}});
        return (StatusCode::BAD_REQUEST, Json(status));
    }
    let id = {
        let mut orders = s.orders.lock().unwrap();
        let same = orders
            .values()
            .find(|o| o["extOrderId"] == order["extOrderId"]);
        if same.is_some_and(|o| o["status"] != "NEW" || o["totalAmount"] != order["totalAmount"]) {
            let status = json!({"status": {"statusCode": "ERROR_ORDER_NOT_UNIQUE"}});
            return (StatusCode::BAD_REQUEST, Json(status));
        }
        let new_id = format!("PAYU{}", orders.len() + 1);
        let id = same.map_or(new_id, |o| o["orderId"].as_str().unwrap().to_owned());
        let mut stored = order.clone();
        stored["orderId"] = json!(id);
        stored["status"] = json!("NEW");
        orders.insert(id.clone(), stored);
        id
    };
    *s.starts.lock().unwrap() += 1;
    drop(s.held.read().await);
    if std::mem::take(&mut *s.loses_starts.lock().unwrap()) {
        return DOWN;
    }
    let answer = json!({"status": {"statusCode": "SUCCESS"}, "orderId": id,
                        "redirectUri": format!("https://payu.test/pay/{id}")});
    (StatusCode::FOUND, Json(answer))
}

async fn read(State(s): State<PayuStub>, Path(id): Path<String>) -> Answer {
    let is_expected = {
        let mut expected = s.expected_reads.lock().unwrap();
        let place = expected.iter().position(|o| *o == id);
        place.map(|place| expected.remove(place)).is_some()
    };
    let trouble = *s.trouble.lock().unwrap();
    if !is_expected {
        *s.unexpected_reads.lock().unwrap() += 1;
    }
    if !is_expected && trouble == Some(Trouble::Slow) {
        tokio::time::sleep(SLOW).await;
    }
    if !is_expected && matches!(trouble, Some(Trouble::Slow | Trouble::Down)) {
        return DOWN;
    }
    let order = s.orders.lock().unwrap()[&id].clone();
    (StatusCode::OK, Json(json!({"orders": [order]})))
}

async fn cancel(State(s): State<PayuStub>, Path(id): Path<String>) -> Answer {
    s.expected_reads.lock().unwrap().push(id.clone());
    match s.status(&id).as_str() {
        "NEW" => s.becomes(&id, "CANCELED"),
        "PENDING" => {
            s.becomes(&id, "CANCELED");
            s.cut_off.lock().unwrap().push(id.clone());
        }
        _ => {}
    }
    drop(s.held.read().await);
    if *s.trouble.lock().unwrap() == Some(Trouble::CancelsWithoutAnswer) {
        return DOWN;
    }
    (StatusCode::OK, Json(json!({"orderId": id})))
}

async fn receive(State(s): State<PayuStub>, Path(id): Path<String>) -> Answer {
    assert_eq!(s.status(&id), "WAITING_FOR_CONFIRMATION");
    *s.received.lock().unwrap() += 1;
    s.expected_reads.lock().unwrap().push(id.clone());
    s.becomes(&id, "COMPLETED");
    (
        StatusCode::OK,
        Json(json!({"status": {"statusCode": "SUCCESS"}})),
    )
}
