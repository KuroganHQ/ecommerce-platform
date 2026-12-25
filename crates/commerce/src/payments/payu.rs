//! PayU Europe, REST API 2.1 (<https://developers.payu.com/europe/api/>). A shop has one point of
//! sale (POS) per currency, each with its own keys.

use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use serde::Deserialize;

use crate::carriers::read_capped;
use crate::markets::{all_bytes, invalid};
use crate::money::Currency;

const NAME: &str = "PayU";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

pub const CURRENCIES: [Currency; 3] = [Currency::Eur, Currency::Czk, Currency::Pln];

const POS_ID: &str = "pos_id";
const CLIENT_SECRET: &str = "client_secret";
const SECOND_KEY: &str = "second_key";

fn key(currency: Currency, part: &str) -> String {
    format!("{}_{part}", currency.code().to_ascii_lowercase())
}

/// The account to store. An empty secret keeps the stored one, but only for the same POS: the
/// check cannot notice a second key left over from another one.
pub fn account(
    mut sent: BTreeMap<String, String>,
    stored: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, Error> {
    let refuse = |detail: &str| invalid("invalid_carrier_account", detail);
    let mut account = BTreeMap::new();
    for currency in CURRENCIES {
        let mut take = |part| {
            let typed = sent.remove(&key(currency, part)).unwrap_or_default();
            typed.trim().to_owned()
        };
        let pos_id = take(POS_ID);
        let secrets = [CLIENT_SECRET, SECOND_KEY].map(|part| (key(currency, part), take(part)));
        let pos_key = key(currency, POS_ID);
        if pos_id.is_empty() && secrets.iter().all(|(_, typed)| typed.is_empty()) {
            continue;
        }
        if !all_bytes(&pos_id, 1..=20, |b| b.is_ascii_digit()) {
            return Err(refuse("the POS ID has only digits").in_field(&pos_key));
        }
        let same = stored.get(&pos_key) == Some(&pos_id);
        for (key, typed) in secrets {
            let kept = stored.get(&key).filter(|_| same && typed.is_empty());
            let value = kept.cloned().unwrap_or(typed);
            if !all_bytes(&value, 32..=32, |b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(refuse("32 characters, 0-9 and a-f").in_field(&key));
            }
            account.insert(key, value);
        }
        account.insert(pos_key, pos_id);
    }
    if let Some(unknown) = sent.keys().next() {
        return Err(refuse(&format!("{unknown}: not a field of PayU")));
    }
    if account.is_empty() {
        let first = key(CURRENCIES[0], POS_ID);
        return Err(refuse("fill in at least one currency").in_field(&first));
    }
    Ok(account)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    Passed,
    Refused(Currency),
    Unreachable,
}

#[derive(Clone)]
pub struct PayU {
    http: reqwest::Client,
    api: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

impl PayU {
    pub fn new(api: &str) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("PayU HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        Ok(Self { http, api })
    }

    /// Asks each POS for a token and its payment methods. That proves neither the second key nor
    /// the currency of the POS.
    pub async fn check(&self, account: &BTreeMap<String, String>) -> Checked {
        let mut result = Checked::Passed;
        for currency in CURRENCIES {
            let part = |part| account.get(&key(currency, part));
            let (Some(pos_id), Some(secret)) = (part(POS_ID), part(CLIENT_SECRET)) else {
                continue;
            };
            match self.accepts(pos_id, secret).await {
                Ok(true) => {}
                Ok(false) => return Checked::Refused(currency),
                Err(e) => {
                    tracing::warn!(currency = currency.code(), error = %e, "PayU check");
                    result = Checked::Unreachable;
                }
            }
        }
        result
    }

    async fn accepts(&self, pos_id: &str, secret: &str) -> Result<bool, Error> {
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", pos_id),
            ("client_secret", secret),
        ];
        let url = format!("{}/pl/standard/user/oauth/authorize", self.api);
        let Some(token) = answer::<Token>(self.http.post(url).form(&form)).await? else {
            return Ok(false);
        };
        let url = format!("{}/api/v2_1/paymethods", self.api);
        let methods = self.http.get(url).bearer_auth(token.access_token);
        Ok(answer::<serde_json::Map<_, _>>(methods).await?.is_some())
    }
}

async fn answer<T: for<'a> Deserialize<'a>>(
    request: reqwest::RequestBuilder,
) -> Result<Option<T>, Error> {
    let unavailable = |e: String| Error::Unavailable(format!("{NAME} is unavailable: {e}"));
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(e.without_url().to_string()))?;
    match response.status().as_u16() {
        400 | 401 | 403 => Ok(None),
        200 => {
            let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
            let read = serde_json::from_slice(&body);
            read.map(Some).map_err(|_| unavailable("not JSON".into()))
        }
        status => Err(unavailable(format!("HTTP {status}"))),
    }
}
