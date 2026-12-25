use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use serde_json::Value;

use crate::carriers::{Field, FieldKind, Module, read_capped};
use crate::modules::accounts::refused;
use crate::money::Currency;

const NAME: &str = "GoPay";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

const GOID: &str = "goid";
const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
const PAYMENTS: &str = "payment:read payment:write";
const EVENTS: &str = "event:read";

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
    key: "gopay",
    services: &[],
    countries: &["CZ", "SK"],
    currencies: &[Currency::Czk, Currency::Eur],
    fields: &[
        field(GOID, FieldKind::Text, false),
        field(CLIENT_ID, FieldKind::Text, false),
        field(CLIENT_SECRET, FieldKind::Password, true),
    ],
    test_mode: false,
    normalize: |account| {
        if !account.get(GOID).bytes().all(|b| b.is_ascii_digit()) {
            return Err(refused(GOID, "digits only"));
        }
        let sent = |b: u8| b.is_ascii_graphic();
        if !account.get(CLIENT_ID).bytes().all(|b| sent(b) && b != b':') {
            return Err(refused(CLIENT_ID, "no spaces, colons or accented letters"));
        }
        if !account.get(CLIENT_SECRET).bytes().all(sent) {
            return Err(refused(CLIENT_SECRET, "no spaces or accented letters"));
        }
        Ok(())
    },
    public_key: |_| None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    Passed,
    /// The keys work, but may not read the events, the only call that tells a GoID is right.
    GoidNotProved,
    WrongKeys,
    NoPayments,
    WrongGoid,
    Unreachable,
}

enum Asked {
    Token(String),
    WrongKeys,
    NotAllowed,
}

#[derive(Clone)]
pub struct GoPay {
    http: reqwest::Client,
    api: String,
}

impl std::fmt::Debug for GoPay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut gopay = f.debug_struct("GoPay");
        gopay.field("api", &self.api).finish_non_exhaustive()
    }
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

impl GoPay {
    pub fn new(api: &str) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        Ok(Self { http, api })
    }

    async fn token(&self, account: &BTreeMap<String, String>, scope: &str) -> Result<Asked, Error> {
        let part = |key| account.get(key).map_or("", String::as_str);
        let form = [("grant_type", "client_credentials"), ("scope", scope)];
        let request = self.http.post(format!("{}/oauth2/token", self.api));
        let request = request.basic_auth(part(CLIENT_ID), Some(part(CLIENT_SECRET)));
        let (status, body) = answer(request.form(&form)).await?;
        match (status, body["access_token"].as_str()) {
            (200, Some(token)) => Ok(Asked::Token(token.to_owned())),
            (400 | 401, _) => Ok(Asked::WrongKeys),
            (403, _) => Ok(Asked::NotAllowed),
            _ => Err(unavailable(&format!("HTTP {status} for a token"))),
        }
    }

    pub async fn check(&self, account: &BTreeMap<String, String>) -> Checked {
        self.ask(account).await.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "GoPay check");
            Checked::Unreachable
        })
    }

    async fn ask(&self, account: &BTreeMap<String, String>) -> Result<Checked, Error> {
        match self.token(account, PAYMENTS).await? {
            Asked::Token(_) => {}
            Asked::WrongKeys => return Ok(Checked::WrongKeys),
            Asked::NotAllowed => return Ok(Checked::NoPayments),
        }
        let Asked::Token(token) = self.token(account, EVENTS).await? else {
            return Ok(Checked::GoidNotProved);
        };
        let goid = account.get(GOID).map_or("", String::as_str);
        let events = format!("{}/eshops/{goid}/events?max_items=1", self.api);
        match answer(self.http.get(events).bearer_auth(token)).await?.0 {
            200 => Ok(Checked::Passed),
            404 => Ok(Checked::WrongGoid),
            403 => Ok(Checked::GoidNotProved),
            status => Err(unavailable(&format!("HTTP {status} for the events"))),
        }
    }
}

async fn answer(request: reqwest::RequestBuilder) -> Result<(u16, Value), Error> {
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
    let status = response.status().as_u16();
    let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}
