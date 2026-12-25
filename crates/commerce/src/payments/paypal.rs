use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::capability;
use crate::carriers::{Field, FieldKind, Module, read_capped};
use crate::modules::accounts::refused;
use crate::money::Currency;

const NAME: &str = "PayPal";
const TIMEOUT: Duration = Duration::from_secs(20);
const FORGET_WITHIN: Duration = Duration::from_secs(10);
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const WEBHOOKS: &str = "/v1/notifications/webhooks";
const EVENTS: [&str; 7] = [
    "CHECKOUT.ORDER.APPROVED",
    "PAYMENT.CAPTURE.COMPLETED",
    "PAYMENT.CAPTURE.PENDING",
    "PAYMENT.CAPTURE.DECLINED",
    "PAYMENT.CAPTURE.DENIED",
    "PAYMENT.CAPTURE.REFUNDED",
    "PAYMENT.CAPTURE.REVERSED",
];

pub(crate) const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";
pub(crate) const ADDRESSES: &str = "ADDRESSES";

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
    key: "paypal",
    services: &[],
    countries: &["CZ", "HU", "PL", "SK"],
    currencies: &[
        Currency::Czk,
        Currency::Dkk,
        Currency::Eur,
        Currency::Huf,
        Currency::Pln,
        Currency::Sek,
    ],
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

/// The address PayPal sends the messages of one shop to. Its random part is known to PayPal only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub id: String,
    pub hash: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// With the address when a new one was registered.
    Passed(Option<Address>),
    Refused,
    NoRoom,
    Unreachable,
}

/// What a removed account leaves at PayPal.
pub struct Left {
    pub(crate) account: BTreeMap<String, String>,
    pub(crate) address: String,
}

#[derive(Debug, Clone)]
pub struct PayPal {
    http: reqwest::Client,
    api: String,
    notify_url: Option<String>,
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

impl PayPal {
    pub fn new(api: &str, notify_url: Option<&str>) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let bare = |url: &str| url.trim_end_matches('/').to_owned();
        Ok(Self {
            http,
            api: bare(api),
            notify_url: notify_url.map(bare),
        })
    }

    /// `known` is the ID of the address registered before.
    pub async fn check(
        &self,
        account: &BTreeMap<String, String>,
        tenant: Uuid,
        known: Option<&str>,
    ) -> Checked {
        let checked = self.ask(account, tenant, known).await;
        checked.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "PayPal check");
            Checked::Unreachable
        })
    }

    async fn ask(
        &self,
        account: &BTreeMap<String, String>,
        tenant: Uuid,
        known: Option<&str>,
    ) -> Result<Checked, Error> {
        let Some(token) = self.token(account).await? else {
            return Ok(Checked::Refused);
        };
        let (status, body) = self.call(&token, Method::GET, WEBHOOKS, None).await?;
        let listed = match (status, body["webhooks"].as_array()) {
            (200, Some(listed)) => listed,
            (401 | 403, _) => return Ok(Checked::Refused),
            _ => return Err(unavailable(&format!("HTTP {status} for the addresses"))),
        };
        let Some(notify) = &self.notify_url else {
            return Ok(Checked::Passed(None));
        };
        let shop = format!("{notify}/{tenant}/");
        let mut kept = false;
        for hook in listed {
            let (Some(id), Some(url)) = (hook["id"].as_str(), hook["url"].as_str()) else {
                continue;
            };
            match (Some(id) == known, url.starts_with(&shop)) {
                (true, true) => kept = true,
                (false, false) => {}
                _ => self.unregister(&token, id).await?,
            }
        }
        if kept {
            return Ok(Checked::Passed(None));
        }
        self.register(&token, &format!("{notify}/{tenant}")).await
    }

    async fn register(&self, token: &str, shop: &str) -> Result<Checked, Error> {
        let secret = capability::mint();
        let address = json!({
            "url": format!("{shop}/{}", secret.token),
            "event_types": EVENTS.map(|name| json!({ "name": name })),
        });
        let made = self.call(token, Method::POST, WEBHOOKS, Some(address));
        let (status, body) = made.await?;
        match (status, body["id"].as_str()) {
            (200 | 201, Some(id)) => Ok(Checked::Passed(Some(Address {
                id: id.to_owned(),
                hash: secret.hash,
            }))),
            (400, _) if body["name"] == "WEBHOOK_NUMBER_LIMIT_EXCEEDED" => Ok(Checked::NoRoom),
            (401 | 403, _) => Ok(Checked::Refused),
            _ => Err(unavailable(&format!("HTTP {status} for our address"))),
        }
    }

    async fn unregister(&self, token: &str, id: &str) -> Result<(), Error> {
        if !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Internal("PayPal address ID".into()));
        }
        let path = format!("{WEBHOOKS}/{id}");
        match self.call(token, Method::DELETE, &path, None).await?.0 {
            200 | 204 | 404 => Ok(()),
            status => Err(unavailable(&format!("HTTP {status} for an old address"))),
        }
    }

    /// Whether nothing of the account stays at PayPal.
    pub async fn forget(&self, left: &Left) -> bool {
        let forget = async {
            let token = self.token(&left.account).await?;
            let token = token.ok_or_else(|| unavailable("the keys are refused"))?;
            self.unregister(&token, &left.address).await
        };
        let done = tokio::time::timeout(FORGET_WITHIN, forget).await;
        let done = done.unwrap_or_else(|_| Err(unavailable("no answer in time")));
        done.inspect_err(|e| tracing::warn!(error = %e, "PayPal address stays"))
            .is_ok()
    }

    async fn token(&self, account: &BTreeMap<String, String>) -> Result<Option<String>, Error> {
        let part = |key| account.get(key).map_or("", String::as_str);
        let url = format!("{}/v1/oauth2/token", self.api);
        let request = self
            .http
            .post(url)
            .basic_auth(part(CLIENT_ID), Some(part(CLIENT_SECRET)))
            .form(&[("grant_type", "client_credentials")]);
        let (status, body) = answer(request).await?;
        match (status, body["access_token"].as_str()) {
            (200, Some(token)) => Ok(Some(token.to_owned())),
            (400 | 401 | 403, _) => Ok(None),
            _ => Err(unavailable(&format!("HTTP {status} for a token"))),
        }
    }

    async fn call(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), Error> {
        let request = self.http.request(method, format!("{}{path}", self.api));
        let request = request.bearer_auth(token);
        answer(match body {
            Some(body) => request.json(&body),
            None => request,
        })
        .await
    }
}

async fn answer(request: reqwest::RequestBuilder) -> Result<(u16, Value), Error> {
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
    let status = response.status().as_u16();
    let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}
