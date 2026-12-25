use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use serde_json::Value;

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
    /// The banks of the contract, by the names Tatra banka gives.
    Passed(Vec<String>),
    Refused,
    NoTransfers,
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct TatraPay {
    http: reqwest::Client,
    api: String,
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

impl TatraPay {
    pub fn new(api: &str) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        Ok(Self { http, api })
    }

    /// The bank's answers do not prove that the return address is registered.
    pub async fn check(&self, account: &BTreeMap<String, String>) -> Checked {
        let part = |key| account.get(key).map_or("", String::as_str);
        let checked = self.ask(part(CLIENT_ID), part(CLIENT_SECRET)).await;
        checked.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "TatraPay check");
            Checked::Unreachable
        })
    }

    async fn ask(&self, client_id: &str, client_secret: &str) -> Result<Checked, Error> {
        let form = [
            ("grant_type", "client_credentials"),
            ("scope", "TATRAPAYPLUS"),
            (CLIENT_ID, client_id),
            (CLIENT_SECRET, client_secret),
        ];
        let url = format!("{}/auth/oauth/v2/token", self.api);
        let (status, body) = answer(self.http.post(url).form(&form)).await?;
        let token = match (status, body["access_token"].as_str()) {
            (200, Some(token)) => token,
            (400 | 401 | 403, _) => return Ok(Checked::Refused),
            _ => return Err(unavailable(&format!("HTTP {status} for a token"))),
        };
        let methods = self
            .http
            .get(format!("{}/v1/payments/methods", self.api))
            .bearer_auth(token)
            .header("X-Request-ID", crate::id::new_id().to_string());
        let (status, body) = answer(methods).await?;
        match (status, body["paymentMethods"].as_array()) {
            (200, Some(methods)) => Ok(match banks(methods) {
                banks if banks.is_empty() => Checked::NoTransfers,
                banks => Checked::Passed(banks),
            }),
            (400, _) if body["errorCode"] == "NO_CONTRACT" => Ok(Checked::NoTransfers),
            (401 | 403, _) => Ok(Checked::Refused),
            _ => Err(unavailable(&format!("HTTP {status} for the methods"))),
        }
    }
}

/// The specification writes `paymentmethod`, the bank's examples `paymentMethod`.
fn banks(methods: &[Value]) -> Vec<String> {
    let named = |m: &&Value| {
        let name = m.get("paymentMethod").or_else(|| m.get("paymentmethod"));
        name.and_then(Value::as_str) == Some(TRANSFER)
    };
    let in_euros = |m: &&Value| {
        let currencies = m["supportedCurrency"].as_array();
        currencies.is_none_or(|list| list.iter().any(|c| c == Currency::Eur.code()))
    };
    let transfer = methods.iter().filter(named).find(in_euros);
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
