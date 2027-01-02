use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use chrono::{TimeDelta, Utc};
use platform::http::{Answer, FetchError, KeyedClient, Limits, SafeClient};
use reqwest::header::{HeaderMap, HeaderValue};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::note;
use crate::moving::reader::ReadError;

/// The newest version Shopify calls stable. Its schema is in `fixtures/shopify/schema.graphql`,
/// written by `apps/mocks/scripts/shopify-schema.ts`.
pub const API_VERSION: &str = "2026-10";
/// The [`ReadError::Scope`] of names, e-mails, phones and addresses that Shopify holds back.
pub const CUSTOMER_DATA: &str = "protected_customer_data";

const LIMITS: Limits = Limits {
    max_bytes: 32 * 1024 * 1024,
    timeout: Duration::from_secs(60),
};
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const TRY_AGAIN: TimeDelta = TimeDelta::seconds(60);

/// What opens the shop. Sealed by the caller, never logged.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// The merchant's own app: its token lasts a day and is asked for again.
    App {
        client_id: String,
        client_secret: String,
    },
    /// A token of an app made in the shop's admin before 2026.
    Token(String),
}

pub(super) struct Query {
    pub name: &'static str,
    pub text: &'static str,
}

#[derive(Default)]
struct Pace {
    left: f64,
    rate: f64,
    at: Option<Instant>,
    costs: HashMap<&'static str, f64>,
}

impl Pace {
    fn wait(&self, query: &Query) -> Duration {
        let (Some(at), Some(cost)) = (self.at, self.costs.get(query.name)) else {
            return Duration::ZERO;
        };
        let missing = cost - self.left - at.elapsed().as_secs_f64() * self.rate;
        Duration::from_secs_f64((missing / self.rate.max(1.0)).clamp(0.0, 3600.0))
    }

    fn note(&mut self, query: &Query, cost: &Cost) {
        self.left = cost.throttle_status.currently_available;
        self.rate = cost.throttle_status.restore_rate;
        self.at = Some(Instant::now());
        self.costs.insert(query.name, cost.requested_query_cost);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cost {
    requested_query_cost: f64,
    throttle_status: ThrottleStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThrottleStatus {
    currently_available: f64,
    restore_rate: f64,
}

#[derive(Deserialize)]
struct Said {
    data: Option<Value>,
    #[serde(default)]
    errors: Value,
    #[serde(default)]
    extensions: Extensions,
}

#[derive(Default, Deserialize)]
struct Extensions {
    cost: Option<Cost>,
}

pub(super) struct Client {
    http: SafeClient,
    base: String,
    access: Access,
    opened: tokio::sync::Mutex<Option<KeyedClient>>,
    pace: Mutex<Pace>,
}

impl Client {
    pub fn new(http: SafeClient, base: String, access: Access) -> Self {
        Self {
            http,
            base,
            access,
            opened: tokio::sync::Mutex::default(),
            pace: Mutex::default(),
        }
    }

    pub async fn ask<T: DeserializeOwned>(
        &self,
        query: &Query,
        variables: Value,
    ) -> Result<T, ReadError> {
        let path = format!("admin/api/{API_VERSION}/graphql.json");
        let body = json!({ "query": query.text, "variables": variables }).to_string();
        let mut waited = Duration::ZERO;
        let mut renewed = false;
        loop {
            let wait = self.pace(|p| p.wait(query));
            waited += wait;
            if waited > LONGEST_WAIT {
                let wait = TimeDelta::from_std(wait).unwrap_or(TRY_AGAIN);
                return Err(ReadError::RetryAt(Utc::now() + wait));
            }
            tokio::time::sleep(wait).await;
            let opened = self.open().await?;
            let sent = opened.post(&path, "application/json", body.clone().into(), LIMITS);
            let answer = sent.await.map_err(unreachable)?;
            if answer.status == 401 && !renewed && matches!(self.access, Access::App { .. }) {
                *self.opened.lock().await = None;
                renewed = true;
                continue;
            }
            check_status(&answer)?;
            if let Some(got) = answer.header("x-shopify-api-version")
                && got != API_VERSION
            {
                return Err(ReadError::Invalid(note("api_version", None, got)));
            }
            let said: Said = serde_json::from_slice(&answer.body)
                .map_err(|_| ReadError::Blocked("not_shopify".into()))?;
            if let Some(cost) = &said.extensions.cost {
                self.pace(|p| p.note(query, cost));
            }
            if said.errors.is_null() {
                return serde_json::from_value(said.data.unwrap_or_default()).map_err(|e| {
                    ReadError::Invalid(note("unexpected_answer", Some(query.name), e.to_string()))
                });
            }
            if said.errors[0]["extensions"]["code"] != "THROTTLED" {
                return Err(refusal(query, &said.errors));
            }
            if said.extensions.cost.is_none() {
                return Err(ReadError::RetryAt(Utc::now() + TRY_AGAIN));
            }
            waited += Duration::from_secs(1);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    fn pace<T>(&self, f: impl FnOnce(&mut Pace) -> T) -> T {
        f(&mut self.pace.lock().unwrap_or_else(PoisonError::into_inner))
    }

    async fn open(&self) -> Result<KeyedClient, ReadError> {
        let mut opened = self.opened.lock().await;
        if let Some(client) = &*opened {
            return Ok(client.clone());
        }
        let token = match &self.access {
            Access::Token(token) => token.clone(),
            Access::App {
                client_id,
                client_secret,
            } => self.token(client_id, client_secret).await?,
        };
        let key = HeaderValue::from_str(&token).map_err(|_| ReadError::Credentials)?;
        let headers = HeaderMap::from_iter([(
            reqwest::header::HeaderName::from_static("x-shopify-access-token"),
            key,
        )]);
        let client = self.http.keyed(&self.base, headers).map_err(unreachable)?;
        Ok(opened.insert(client).clone())
    }

    async fn token(&self, id: &str, secret: &str) -> Result<String, ReadError> {
        #[derive(Deserialize)]
        struct Grant {
            access_token: String,
        }
        let http = self
            .http
            .keyed(&self.base, HeaderMap::new())
            .map_err(unreachable)?;
        let form = reqwest::Url::parse_with_params(
            "form:",
            [
                ("grant_type", "client_credentials"),
                ("client_id", id),
                ("client_secret", secret),
            ],
        )
        .map_err(|_| ReadError::Credentials)?;
        let body = form.query().unwrap_or_default().as_bytes().to_vec();
        let kind = "application/x-www-form-urlencoded";
        let sent = http.post("admin/oauth/access_token", kind, body, LIMITS);
        let answer = sent.await.map_err(unreachable)?;
        if matches!(answer.status, 400 | 401 | 403) {
            let said = String::from_utf8_lossy(&answer.body);
            let reason = ["app_not_installed", "shop_not_permitted"]
                .into_iter()
                .find(|r| said.contains(r));
            return Err(match reason {
                Some(reason) => ReadError::Blocked(reason.into()),
                None => ReadError::Credentials,
            });
        }
        check_status(&answer)?;
        let grant: Grant = serde_json::from_slice(&answer.body)
            .map_err(|_| ReadError::Blocked("not_shopify".into()))?;
        Ok(grant.access_token)
    }
}

fn unreachable(e: FetchError) -> ReadError {
    match e {
        FetchError::Request(_) => ReadError::RetryAt(Utc::now() + TRY_AGAIN),
        e => ReadError::Blocked(e.to_string()),
    }
}

fn check_status(answer: &Answer) -> Result<(), ReadError> {
    Err(match answer.status {
        200 => return Ok(()),
        300..=399 => ReadError::Blocked("shop_renamed".into()),
        401 => ReadError::Credentials,
        402 => ReadError::Blocked("shop_frozen".into()),
        404 => ReadError::Blocked("no_such_shop".into()),
        423 => ReadError::Blocked("shop_locked".into()),
        status @ (429 | 430 | 500..) => {
            let now = Utc::now();
            tracing::info!(status, "Shopify asks to wait");
            ReadError::RetryAt(answer.retry_at(now).unwrap_or(now + TRY_AGAIN))
        }
        status => ReadError::Blocked(format!("status_{status}")),
    })
}

fn refusal(query: &Query, errors: &Value) -> ReadError {
    let message = errors[0]["message"].as_str().or(errors.as_str());
    let message = message.unwrap_or_default();
    match errors[0]["extensions"]["code"].as_str() {
        Some("ACCESS_DENIED") => ReadError::Scope(
            message
                .split('`')
                .find(|w| w.starts_with("read_"))
                .unwrap_or(CUSTOMER_DATA)
                .into(),
        ),
        Some("INTERNAL_SERVER_ERROR") => ReadError::RetryAt(Utc::now() + TRY_AGAIN),
        Some("SHOP_INACTIVE") => ReadError::Blocked("shop_frozen".into()),
        _ if message.contains("not approved") => ReadError::Scope(CUSTOMER_DATA.into()),
        _ => {
            let message: String = message.chars().take(300).collect();
            ReadError::Invalid(note("shopify_error", Some(query.name), message))
        }
    }
}
