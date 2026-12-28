//! Ecomail API v2 (<https://docs.ecomail.cz>), the calls about one list.

use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use reqwest::header::{HeaderValue, RETRY_AFTER};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

use crate::carriers::read_capped;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
const PER_PAGE: &str = "1000";
const WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

pub(super) const UNSUBSCRIBED: i16 = 2;
pub(super) const HARD_BOUNCE: i16 = 4;
pub(super) const COMPLAINT: i16 = 5;

#[derive(Clone)]
pub struct Ecomail {
    http: reqwest::Client,
    base: Url,
    callback: Option<String>,
    pub(super) secrets: SecretBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum No {
    KeyRefused,
    ListGone,
    Wait(Duration),
    Unreachable,
    ContactRefused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EcomailList {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Contact {
    /// A contact at Ecomail can have a phone number only.
    pub email: Option<String>,
    pub status: i16,
    #[serde(default)]
    list_id: Option<i64>,
    #[serde(default, deserialize_with = "time")]
    pub unsubscribed_at: Option<DateTime<Utc>>,
}

fn time<'de, D: Deserializer<'de>>(value: D) -> Result<Option<DateTime<Utc>>, D::Error> {
    let value = Value::deserialize(value)?;
    Ok(value.as_str().and_then(|at| at.parse().ok()))
}

#[derive(Deserialize)]
struct PageAnswer {
    data: Vec<Contact>,
    per_page: i64,
    total: i64,
}

pub(super) struct Page {
    pub contacts: Vec<Contact>,
    pub last: bool,
}

fn retry_after(value: Option<&HeaderValue>) -> Duration {
    let value = value.and_then(|v| v.to_str().ok()).unwrap_or_default();
    let until = |at: DateTime<chrono::FixedOffset>| (at.to_utc() - Utc::now()).to_std().ok();
    let asked = value.trim().parse().map(Duration::from_secs).ok();
    let asked = asked.or_else(|| DateTime::parse_from_rfc2822(value).ok().and_then(until));
    asked
        .unwrap_or(WAIT)
        .clamp(Duration::from_secs(1), LONGEST_WAIT)
}

fn parsed<T: for<'a> Deserialize<'a>>(value: Value) -> Result<T, No> {
    serde_json::from_value(value).map_err(|_| No::Unreachable)
}

impl Ecomail {
    pub fn new(base: &Url, callback: Option<&Url>, secrets: SecretBox) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Internal(e.to_string()))?;
        Ok(Self {
            http,
            base: base.clone(),
            callback: callback.map(|url| url.as_str().trim_end_matches('/').to_owned()),
            secrets,
        })
    }

    pub(super) fn callback_url(&self, tenant: uuid::Uuid, secret: &str) -> Option<String> {
        let base = self.callback.as_ref()?;
        Some(format!("{base}/{tenant}/{secret}"))
    }

    async fn call(
        &self,
        key: &str,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value), No> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| No::Unreachable)?
            .pop_if_empty()
            .extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut key = HeaderValue::from_str(key).map_err(|_| No::KeyRefused)?;
        key.set_sensitive(true);
        let mut request = self.http.request(method, url);
        request = request.header("key", key);
        request = match body {
            Some(body) => request.json(body),
            None => request.header("content-type", "application/json"),
        };
        let answer = request.send().await.map_err(|_| No::Unreachable)?;
        let status = answer.status();
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(No::KeyRefused),
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(No::Wait(retry_after(answer.headers().get(RETRY_AFTER))));
            }
            _ if status.is_server_error() || status.is_redirection() => {
                return Err(No::Unreachable);
            }
            _ => {}
        }
        let body = read_capped("Ecomail", answer, MAX_ANSWER_BYTES).await;
        let body = body.map_err(|_| No::Unreachable)?;
        let value = serde_json::from_slice(&body);
        if status.is_success() {
            return Ok((status, value.map_err(|_| No::Unreachable)?));
        }
        Ok((status, value.unwrap_or_default()))
    }

    pub(super) async fn lists(&self, key: &str) -> Result<Vec<EcomailList>, No> {
        let (status, lists) = self.call(key, Method::GET, &["lists"], &[], None).await?;
        if !status.is_success() {
            return Err(No::Unreachable);
        }
        parsed(lists)
    }

    pub(super) async fn contact(
        &self,
        key: &str,
        list: i64,
        email: &str,
    ) -> Result<Option<Contact>, No> {
        let path = ["lists", &list.to_string(), "subscriber", email];
        let (status, mut answer) = self.call(key, Method::GET, &path, &[], None).await?;
        let mut contact: Contact = match status {
            StatusCode::NOT_FOUND => return Ok(None),
            _ if status.is_success() => parsed(answer["subscriber"].take())?,
            _ => return Err(No::ContactRefused),
        };
        if contact.status == UNSUBSCRIBED && contact.unsubscribed_at.is_none() {
            contact.unsubscribed_at = self.left_at(key, list, email).await?;
        }
        Ok(Some(contact))
    }

    /// The contact's own page has no date of leaving; the search has.
    async fn left_at(
        &self,
        key: &str,
        list: i64,
        email: &str,
    ) -> Result<Option<DateTime<Utc>>, No> {
        let body = json!({ "query": email });
        let (status, found) = self
            .call(key, Method::POST, &["search"], &[], Some(&body))
            .await?;
        if !status.is_success() {
            return Err(No::ContactRefused);
        }
        let found: Vec<Contact> = parsed(found)?;
        let here = found.iter().find(|c| {
            let same = c
                .email
                .as_ref()
                .is_some_and(|e| e.eq_ignore_ascii_case(email));
            same && c.list_id == Some(list) && c.status == UNSUBSCRIBED
        });
        Ok(here.and_then(|c| c.unsubscribed_at))
    }

    pub(super) async fn subscribe(
        &self,
        key: &str,
        list: i64,
        email: &str,
        language: &str,
        resubscribe: bool,
    ) -> Result<(), No> {
        let body = json!({
            "subscriber_data": {
                "email": email,
                "custom_fields": { "LANGUAGE": language },
            },
            "update_existing": true,
            "skip_confirmation": true,
            "resubscribe": resubscribe,
            "trigger_autoresponders": false,
            "trigger_notification": false,
        });
        let path = ["lists", &list.to_string(), "subscribe"];
        let (status, _) = self
            .call(key, Method::POST, &path, &[], Some(&body))
            .await?;
        match status {
            StatusCode::NOT_FOUND => Err(No::ListGone),
            _ if status.is_success() => Ok(()),
            _ => Err(No::ContactRefused),
        }
    }

    pub(super) async fn unsubscribe(&self, key: &str, list: i64, email: &str) -> Result<(), No> {
        let path = ["lists", &list.to_string(), "unsubscribe"];
        let body = json!({ "email": email });
        let (status, _) = self
            .call(key, Method::DELETE, &path, &[], Some(&body))
            .await?;
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(No::ContactRefused)
    }

    /// Ecomail can only delete a contact from the whole account, with all its lists.
    pub(super) async fn delete(&self, key: &str, email: &str) -> Result<(), No> {
        let path = ["subscribers", email, "delete"];
        let (status, _) = self.call(key, Method::DELETE, &path, &[], None).await?;
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(No::ContactRefused)
    }

    pub(super) async fn page(
        &self,
        key: &str,
        list: i64,
        status: &str,
        page: i32,
    ) -> Result<Page, No> {
        let path = ["lists", &list.to_string(), "subscribers"];
        let number = page.to_string();
        let query = [
            ("status", status),
            ("page", &number),
            ("per_page", PER_PAGE),
        ];
        let (status, answer) = self.call(key, Method::GET, &path, &query, None).await?;
        match status {
            StatusCode::NOT_FOUND => return Err(No::ListGone),
            _ if !status.is_success() => return Err(No::Unreachable),
            _ => {}
        }
        let answer: PageAnswer = parsed(answer)?;
        Ok(Page {
            last: answer.data.is_empty() || i64::from(page) * answer.per_page >= answer.total,
            contacts: answer.data,
        })
    }
}
