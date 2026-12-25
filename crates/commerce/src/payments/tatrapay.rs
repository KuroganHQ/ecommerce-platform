pub(crate) mod connection;
pub mod questions;
pub(crate) mod state;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use platform::Error;
use reqwest::Method;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::carriers::{Field, FieldKind, Module, read_capped};
use crate::modules::accounts::refused;
use crate::money::Currency;

const NAME: &str = "TatraPay";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const MAX_BANKS: usize = 20;
const MAX_BANK_NAME: usize = 100;

const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
pub(crate) const TRANSFER: &str = "BANK_TRANSFER";

const fn field(key: &'static str, kind: FieldKind, secret: bool) -> Field {
    Field {
        key,
        group: None,
        kind,
        secret,
        required: true,
        min_length: 1,
        max_length: 200,
    }
}

pub(crate) const MODULE: Module = Module {
    key: "tatrapay",
    services: &[],
    countries: &["SK"],
    currencies: &[Currency::Eur],
    fields: &[
        field(CLIENT_ID, FieldKind::Text, false),
        field(CLIENT_SECRET, FieldKind::Password, true),
    ],
    test_mode: false,
    normalize: |account| {
        for key in [CLIENT_ID, CLIENT_SECRET] {
            if !account.get(key).bytes().all(|b| b.is_ascii_graphic()) {
                return Err(refused(key, "no spaces and no accented letters"));
            }
        }
        Ok(())
    },
    public_key: |_| None,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    Passed { banks: Vec<String> },
    Refused,
    NoTransfers,
    Unreachable,
}

/// The bank confirms a payment without its amount: only what is in here can say so.
pub(crate) struct NotTold(());

type Tokens = HashMap<[u8; 32], (String, Instant)>;

#[derive(Clone)]
pub struct TatraPay {
    http: reqwest::Client,
    api: String,
    return_url: Option<String>,
    tokens: Arc<Mutex<Tokens>>,
}

impl std::fmt::Debug for TatraPay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TatraPay")
            .field("api", &self.api)
            .field("return_url", &self.return_url)
            .finish_non_exhaustive()
    }
}

fn account_key(client_id: &str, client_secret: &str) -> [u8; 32] {
    Sha256::digest(format!("{client_id}\0{client_secret}")).into()
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

impl TatraPay {
    pub fn new(api: &str, return_url: Option<&str>) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        Ok(Self {
            http,
            api,
            return_url: return_url.map(str::to_owned),
            tokens: Arc::default(),
        })
    }

    pub fn takes_payments(&self) -> bool {
        self.return_url.is_some()
    }

    pub fn return_url(&self) -> Option<&str> {
        self.return_url.as_deref()
    }

    fn livemode(&self) -> bool {
        self.api.ends_with("/production")
    }

    fn request(&self, method: Method, path: &str, token: &str) -> reqwest::RequestBuilder {
        let request = self.http.request(method, format!("{}{path}", self.api));
        let id = crate::id::new_id().to_string();
        request.bearer_auth(token).header("X-Request-ID", id)
    }

    /// `None`: the bank refuses the keys. A token is good for a day.
    async fn token(&self, client_id: &str, client_secret: &str) -> Result<Option<String>, Error> {
        let key = account_key(client_id, client_secret);
        if let Ok(tokens) = self.tokens.lock()
            && let Some((token, until)) = tokens.get(&key)
            && *until > Instant::now()
        {
            return Ok(Some(token.clone()));
        }
        let form = [
            ("grant_type", "client_credentials"),
            ("scope", "TATRAPAYPLUS"),
            (CLIENT_ID, client_id),
            (CLIENT_SECRET, client_secret),
        ];
        let url = format!("{}/auth/oauth/v2/token", self.api);
        let (status, body) = answer(self.http.post(url).form(&form)).await?;
        let token = match (status, body["access_token"].as_str()) {
            (200, Some(token)) => token.to_owned(),
            (400 | 401 | 403, _) => return Ok(None),
            _ => return Err(unavailable(&format!("HTTP {status} for a token"))),
        };
        let seconds = body["expires_in"].as_u64().unwrap_or(0).min(86_400);
        let until = Instant::now() + Duration::from_secs(seconds.saturating_sub(60));
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.retain(|_, (_, until)| *until > Instant::now());
            tokens.insert(key, (token.clone(), until));
        }
        Ok(Some(token))
    }

    fn forget(&self, client_id: &str, client_secret: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(&account_key(client_id, client_secret));
        }
    }

    pub async fn check(&self, account: &BTreeMap<String, String>) -> Checked {
        let part = |key| account.get(key).map_or("", String::as_str);
        let checked = self.ask(part(CLIENT_ID), part(CLIENT_SECRET)).await;
        checked.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "TatraPay check");
            Checked::Unreachable
        })
    }

    async fn ask(&self, client_id: &str, client_secret: &str) -> Result<Checked, Error> {
        self.forget(client_id, client_secret);
        let Some(token) = self.token(client_id, client_secret).await? else {
            return Ok(Checked::Refused);
        };
        let methods = self.request(Method::GET, "/v1/payments/methods", &token);
        let (status, body) = answer(methods).await?;
        match (status, body["paymentMethods"].as_array()) {
            (200, Some(methods)) => Ok(match banks(methods) {
                banks if banks.is_empty() => Checked::NoTransfers,
                banks => Checked::Passed { banks },
            }),
            (400, _) if body["errorCode"] == "NO_CONTRACT" => Ok(Checked::NoTransfers),
            (401 | 403, _) => Ok(Checked::Refused),
            _ => Err(unavailable(&format!("HTTP {status} for the methods"))),
        }
    }
}

/// The specification writes `paymentmethod`, the bank's answers `paymentMethod`.
fn method_named(method: &Value, name: &str) -> bool {
    let field = method.get("paymentMethod");
    let field = field.or_else(|| method.get("paymentmethod"));
    field.and_then(Value::as_str) == Some(name)
}

fn banks(methods: &[Value]) -> Vec<String> {
    let in_euros = |m: &&Value| {
        let currencies = m["supportedCurrency"].as_array();
        currencies.is_none_or(|list| list.iter().any(|c| c == Currency::Eur.code()))
    };
    let transfer = methods.iter().filter(|m| method_named(m, TRANSFER));
    let transfer = transfer.filter(in_euros).next();
    let banks = transfer.and_then(|m| m["allowedBankProviders"].as_array());
    let names = banks.into_iter().flatten();
    let names = names.filter_map(|bank| bank["providerName"].as_str());
    let names = names.map(|name| name.trim().chars().take(MAX_BANK_NAME).collect());
    names
        .filter(|name: &String| !name.is_empty())
        .take(MAX_BANKS)
        .collect()
}

async fn answer(request: reqwest::RequestBuilder) -> Result<(u16, Value), Error> {
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
    let status = response.status().as_u16();
    let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn banks_come_from_the_transfer_in_euros_under_either_spelling() {
        let bank = json!([{"providerName": " Tatra banka "}, {"providerName": ""}, {}]);
        let method = |field: &str, name: &str, currency: Value| json!({field: name, "supportedCurrency": currency, "allowedBankProviders": bank});
        for (methods, expected) in [
            (vec![method("paymentMethod", TRANSFER, json!(["EUR"]))], 1),
            (vec![method("paymentmethod", TRANSFER, Value::Null)], 1),
            (vec![method("paymentMethod", TRANSFER, json!(["CZK"]))], 0),
            (vec![method("paymentMethod", "QR_PAY", json!(["EUR"]))], 0),
            (vec![json!({"paymentMethod": TRANSFER})], 0),
            (vec![], 0),
        ] {
            assert_eq!(banks(&methods).len(), expected, "{methods:?}");
        }
        let named = banks(&[method("paymentMethod", TRANSFER, json!(["EUR"]))]);
        assert_eq!(named, ["Tatra banka"]);
    }
}
