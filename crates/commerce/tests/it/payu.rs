use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use commerce::money::Currency;
use commerce::payments::payu::{self, Checked, PayU};
use serde_json::{Value, json};

const SECRET: &str = "0123456789abcdef0123456789abcdef";
const KEY: &str = "fedcba9876543210fedcba9876543210";
const REFUSED: &str = "ffffffffffffffffffffffffffffffff";
const NO_METHODS: &str = "00000000000000000000000000000000";
const OTHER_ANSWER: &str = "11111111111111111111111111111111";

type Values = BTreeMap<String, String>;

fn values(pairs: &[(&str, &str)]) -> Values {
    let owned = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()));
    owned.collect()
}

fn point_of_sale(currency: &str, pos_id: &str, secret: &str) -> Values {
    values(&[
        (&format!("{currency}_pos_id"), pos_id),
        (&format!("{currency}_client_secret"), secret),
        (&format!("{currency}_second_key"), KEY),
    ])
}

fn refused_field(sent: Values, stored: &Values) -> Option<String> {
    let refused = payu::account(sent, stored).unwrap_err();
    assert_eq!(refused.code(), "invalid_carrier_account");
    match refused {
        platform::Error::Field { field, .. } => Some(field),
        _ => None,
    }
}

#[test]
fn an_account_has_whole_points_of_sale_by_currency() {
    let none = Values::new();
    let mut both = point_of_sale("eur", " 145227 ", SECRET);
    both.extend(point_of_sale("czk", "", ""));
    both.insert("czk_second_key".into(), String::new());
    let eur = payu::account(both, &none).unwrap();
    assert_eq!(eur, point_of_sale("eur", "145227", SECRET));

    for (field, wrong) in [
        ("eur_pos_id", "14x"),
        ("eur_pos_id", ""),
        ("eur_client_secret", "short"),
        ("eur_second_key", ""),
        ("eur_second_key", "gggggggggggggggggggggggggggggggg"),
    ] {
        let mut sent = point_of_sale("eur", "145227", SECRET);
        sent.insert(field.into(), wrong.into());
        assert_eq!(
            refused_field(sent, &none).as_deref(),
            Some(field),
            "{wrong}"
        );
    }
    assert_eq!(
        refused_field(Values::new(), &none).as_deref(),
        Some("eur_pos_id")
    );
    let mut unknown = point_of_sale("eur", "145227", SECRET);
    unknown.insert("huf_pos_id".into(), "1".into());
    assert_eq!(refused_field(unknown, &none), None);
}

#[test]
fn an_empty_secret_keeps_the_stored_one_only_for_the_same_point_of_sale() {
    let mut stored = point_of_sale("eur", "145227", SECRET);
    stored.extend(point_of_sale("czk", "300", REFUSED));
    let same = values(&[("eur_pos_id", "145227"), ("czk_pos_id", "300")]);
    assert_eq!(payu::account(same, &stored).unwrap(), stored);

    let without_czk = values(&[("eur_pos_id", "145227"), ("czk_pos_id", "")]);
    let left = payu::account(without_czk, &stored).unwrap();
    assert_eq!(left, point_of_sale("eur", "145227", SECRET));

    let new_id = values(&[("eur_pos_id", "145228"), ("eur_client_secret", SECRET)]);
    let field = refused_field(new_id, &stored);
    assert_eq!(field.as_deref(), Some("eur_second_key"));
}

#[test]
fn a_currency_that_is_not_sent_stays_as_it_is() {
    let mut stored = point_of_sale("eur", "145227", SECRET);
    stored.extend(point_of_sale("czk", "300", SECRET));
    let sent = values(&[("eur_pos_id", "145227"), ("eur_client_secret", KEY)]);
    let mut expected = stored.clone();
    expected.insert("eur_client_secret".into(), KEY.into());
    assert_eq!(payu::account(sent, &stored).unwrap(), expected);
    assert_eq!(payu::account(Values::new(), &stored).unwrap(), stored);

    let key_alone = values(&[("czk_client_secret", KEY)]);
    assert_eq!(
        refused_field(key_alone, &stored).as_deref(),
        Some("czk_pos_id")
    );
}

#[test]
fn an_emptied_pos_id_removes_a_stored_currency_whatever_its_keys_say() {
    let mut stored = point_of_sale("eur", "145227", SECRET);
    stored.extend(point_of_sale("czk", "300", SECRET));
    let emptied = point_of_sale("czk", " ", "half-typed");
    let left = payu::account(emptied.clone(), &stored).unwrap();
    assert_eq!(left, point_of_sale("eur", "145227", SECRET));
    assert_eq!(
        refused_field(emptied.clone(), &left).as_deref(),
        Some("czk_pos_id")
    );
    let only_czk = point_of_sale("czk", "300", SECRET);
    assert_eq!(
        refused_field(emptied, &only_czk).as_deref(),
        Some("eur_pos_id")
    );
}

type Seen = Arc<Mutex<Vec<String>>>;

async fn stand_in() -> (PayU, Seen) {
    async fn token(
        State(seen): State<Seen>,
        headers: HeaderMap,
        body: String,
    ) -> (StatusCode, Json<Value>) {
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        assert!(body.contains("grant_type=client_credentials"), "{body}");
        seen.lock().unwrap().push(body.clone());
        if body.contains(REFUSED) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "invalid_client"})),
            );
        }
        let token = match () {
            () if body.contains(NO_METHODS) => "none",
            () if body.contains(OTHER_ANSWER) => "other",
            () => "good",
        };
        let answer = json!({"access_token": token, "token_type": "bearer",
                            "expires_in": 43199, "grant_type": "client_credentials"});
        (StatusCode::OK, Json(answer))
    }
    async fn methods(State(seen): State<Seen>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
        let token = headers["authorization"].to_str().unwrap().to_owned();
        seen.lock().unwrap().push(token.clone());
        if token == "Bearer other" {
            return (StatusCode::OK, Json(json!({"status": "ok"})));
        }
        if token != "Bearer good" {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(Value::Null));
        }
        (
            StatusCode::OK,
            Json(json!({"payByLinks": [{"value": "tatra", "status": "ENABLED"}]})),
        )
    }
    let seen = Seen::default();
    let router = axum::Router::new()
        .route("/pl/standard/user/oauth/authorize", post(token))
        .route("/api/v2_1/paymethods", get(methods))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (PayU::new(&url, None).unwrap(), seen)
}

#[tokio::test]
async fn the_check_asks_for_every_currency_and_names_the_refused_one() {
    let (payu, seen) = stand_in().await;
    let mut account = point_of_sale("eur", "1", SECRET);
    account.extend(point_of_sale("pln", "2", SECRET));
    assert_eq!(payu.check(&account).await, Checked::Passed);
    let asked = seen.lock().unwrap().join("\n");
    for (part, times) in [("client_id=1&", 1), ("client_id=2&", 1), ("Bearer good", 2)] {
        assert_eq!(asked.matches(part).count(), times, "{part}: {asked}");
    }
    assert!(!asked.contains(KEY), "the second key never leaves the shop");

    account.extend(point_of_sale("czk", "3", REFUSED));
    assert_eq!(payu.check(&account).await, Checked::Refused(Currency::Czk));
    account.extend(point_of_sale("eur", "1", NO_METHODS));
    assert_eq!(payu.check(&account).await, Checked::Refused(Currency::Czk));
    account.extend(point_of_sale("czk", "3", SECRET));
    assert_eq!(payu.check(&account).await, Checked::Unreachable);
    let other = point_of_sale("eur", "1", OTHER_ANSWER);
    assert_eq!(payu.check(&other).await, Checked::Unreachable);
}

#[tokio::test]
async fn a_payu_that_does_not_answer_is_not_a_refusal() {
    let nobody = PayU::new("http://127.0.0.1:1", None).unwrap();
    let account = point_of_sale("eur", "1", SECRET);
    assert_eq!(nobody.check(&account).await, Checked::Unreachable);
}
