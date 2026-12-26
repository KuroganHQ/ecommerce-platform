pub(crate) mod connection;
pub mod events;

use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::carriers::{Field, FieldKind, Module, read_capped};
use crate::markets::{all_bytes, invalid};
use crate::modules::accounts::refused;
use crate::money::Currency;

const NAME: &str = "PayU";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

pub const CURRENCIES: [Currency; 3] = [Currency::Eur, Currency::Czk, Currency::Pln];

const POS_ID: &str = "pos_id";
const CLIENT_SECRET: &str = "client_secret";
const SECOND_KEY: &str = "second_key";

const fn field(currency: Currency, key: &'static str, secret: bool) -> Field {
    let kind = if secret {
        FieldKind::Password
    } else {
        FieldKind::Text
    };
    Field {
        key,
        group: Some(currency),
        kind,
        secret,
        required: false,
        min_length: if secret { 32 } else { 1 },
        max_length: if secret { 32 } else { 20 },
    }
}

pub(crate) const MODULE: Module = Module {
    key: "payu",
    services: &[],
    countries: &["SK", "CZ", "PL"],
    currencies: &CURRENCIES,
    fields: &[
        field(Currency::Eur, "eur_pos_id", false),
        field(Currency::Eur, "eur_client_secret", true),
        field(Currency::Eur, "eur_second_key", true),
        field(Currency::Czk, "czk_pos_id", false),
        field(Currency::Czk, "czk_client_secret", true),
        field(Currency::Czk, "czk_second_key", true),
        field(Currency::Pln, "pln_pos_id", false),
        field(Currency::Pln, "pln_client_secret", true),
        field(Currency::Pln, "pln_second_key", true),
    ],
    test_mode: false,
    normalize: |_| Ok(()),
    public_key: |_| None,
};

fn key(currency: Currency, part: &str) -> String {
    part_key(currency.code(), part)
}

fn part_key(currency: &str, part: &str) -> String {
    format!("{}_{part}", currency.to_ascii_lowercase())
}

pub(crate) fn pos_key(currency: &str) -> String {
    part_key(currency, POS_ID)
}

pub fn account(
    mut sent: BTreeMap<String, String>,
    stored: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, Error> {
    let mut account = BTreeMap::new();
    for currency in CURRENCIES {
        let pos_key = key(currency, POS_ID);
        let secret_keys = [CLIENT_SECRET, SECOND_KEY].map(|part| key(currency, part));
        let mut take = |key: &str| sent.remove(key).map(|typed| typed.trim().to_owned());
        let pos_id = take(&pos_key);
        let typed = secret_keys.each_ref().map(|key| take(key));
        if pos_id.is_none() && typed.iter().all(Option::is_none) {
            for key in secret_keys.into_iter().chain([pos_key]) {
                account.extend(stored.get(&key).cloned().map(|value| (key, value)));
            }
            continue;
        }
        let emptied = pos_id.as_deref() == Some("");
        if emptied
            && (stored.contains_key(&pos_key) || typed.iter().flatten().all(String::is_empty))
        {
            continue;
        }
        let pos_id = pos_id.unwrap_or_default();
        if !all_bytes(&pos_id, 1..=20, |b| b.is_ascii_digit()) {
            return Err(refused(&pos_key, "the POS ID has only digits"));
        }
        let same = stored.get(&pos_key) == Some(&pos_id);
        for (key, typed) in secret_keys.into_iter().zip(typed) {
            let typed = typed.unwrap_or_default();
            let kept = stored.get(&key).filter(|_| same && typed.is_empty());
            let value = kept.cloned().unwrap_or(typed);
            if !all_bytes(&value, 32..=32, |b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(refused(&key, "32 characters, 0-9 and a-f"));
            }
            account.insert(key, value);
        }
        account.insert(pos_key, pos_id);
    }
    if let Some(unknown) = sent.keys().next() {
        let detail = format!("{unknown}: not a field of PayU");
        return Err(invalid("invalid_carrier_account", detail));
    }
    if account.is_empty() {
        let first = key(CURRENCIES[0], POS_ID);
        return Err(refused(&first, "fill in at least one currency"));
    }
    Ok(account)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    Passed,
    Refused(Currency),
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct PayU {
    http: reqwest::Client,
    api: String,
    notify_url: Option<String>,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct Methods {
    #[serde(rename = "payByLinks")]
    _pay_by_links: Vec<IgnoredAny>,
}

impl PayU {
    pub fn new(api: &str, notify_url: Option<&str>) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("PayU HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        let notify_url = notify_url.map(|url| url.trim_end_matches('/').to_owned());
        Ok(Self {
            http,
            api,
            notify_url,
        })
    }

    pub fn takes_payments(&self) -> bool {
        self.notify_url.is_some()
    }

    pub(super) fn livemode(&self) -> bool {
        self.api == "https://secure.payu.com"
    }

    fn token(&self, pos_id: &str, secret: &str) -> reqwest::RequestBuilder {
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", pos_id),
            ("client_secret", secret),
        ];
        let url = format!("{}/pl/standard/user/oauth/authorize", self.api);
        self.http.post(url).form(&form)
    }

    /// PayU's answers prove neither the second key nor the currency of the POS.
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
        let Some(token) = answer::<Token>(self.token(pos_id, secret)).await? else {
            return Ok(false);
        };
        let url = format!("{}/api/v2_1/paymethods", self.api);
        let methods = self.http.get(url).bearer_auth(token.access_token);
        Ok(answer::<Methods>(methods).await?.is_some())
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
