use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use platform::Error;
use platform::config::SearchConsoleConfig;
use reqwest::header::RETRY_AFTER;
use reqwest::{RequestBuilder, Url, redirect};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Problem, WINDOW_DAYS};

const SCOPE: &str = "https://www.googleapis.com/auth/webmasters.readonly";
const TOKEN_SECS: i64 = 600;
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ANSWER: usize = 32 * 1024 * 1024;
/// The most rows of one answer, and the most answers of one day: Google keeps no more than
/// 50,000 rows a day. <https://developers.google.com/webmaster-tools/v1/how-tos/all-your-data>
pub(super) const ROWS: usize = 25_000;
pub(super) const PAGES: usize = 2;
/// Google's advice after a refusal for load:
/// <https://developers.google.com/webmaster-tools/limits>
const WAIT: Duration = Duration::from_secs(15 * 60);
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refusal {
    pub problem: Problem,
    pub wait: Option<Duration>,
}

impl From<Problem> for Refusal {
    fn from(problem: Problem) -> Self {
        Self {
            problem,
            wait: None,
        }
    }
}

#[derive(Clone)]
pub struct SearchConsole {
    http: reqwest::Client,
    pub(super) email: String,
    key: EncodingKey,
    api: Url,
    token: Url,
}

pub(super) struct Session<'a> {
    google: &'a SearchConsole,
    token: String,
    property: &'a str,
}

#[derive(Debug, Deserialize)]
pub(super) struct Row {
    pub keys: [String; 2],
    pub clicks: f64,
    pub impressions: f64,
    pub position: f64,
}

#[derive(Deserialize)]
struct Rows {
    #[serde(default)]
    rows: Vec<Row>,
}

impl SearchConsole {
    pub fn new(config: &SearchConsoleConfig) -> Result<Self, Error> {
        let key = EncodingKey::from_rsa_pem(config.private_key.as_bytes()).map_err(|_| {
            Error::Internal("SEARCH_CONSOLE_PRIVATE_KEY is not an RSA key in PEM".into())
        })?;
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(redirect::Policy::none())
                .timeout(TIMEOUT)
                .build()
                .map_err(|e| Error::Internal(e.to_string()))?,
            email: config.email.clone(),
            key,
            api: config.api_url.clone(),
            token: config.token_url.clone(),
        })
    }

    pub(super) async fn open<'a>(&'a self, property: &'a str) -> Result<Session<'a>, Refusal> {
        let now = Utc::now().timestamp();
        let claims = json!({
            "iss": self.email,
            "scope": SCOPE,
            "aud": self.token.as_str(),
            "iat": now,
            "exp": now + TOKEN_SECS,
        });
        let assertion = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|_| Problem::PlatformKey)?;
        let form = [
            ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
            ("assertion", &assertion),
        ];
        let answer = self.send(self.http.post(self.token.clone()).form(&form));
        let answer = answer.await.map_err(|refused| match refused.problem {
            Problem::NoAccess => Problem::PlatformKey.into(),
            _ => refused,
        })?;
        let token = answer["access_token"].as_str();
        Ok(Session {
            google: self,
            token: token.ok_or(Problem::PlatformKey)?.to_owned(),
            property,
        })
    }

    async fn send(&self, request: RequestBuilder) -> Result<Value, Refusal> {
        let unreachable = |e: reqwest::Error| {
            tracing::warn!(error = %e.without_url(), "Google gave no answer");
            Refusal::from(Problem::Unreachable)
        };
        let mut res = request.send().await.map_err(unreachable)?;
        let status = res.status().as_u16();
        let wait = res.headers().get(RETRY_AFTER);
        let wait = wait.and_then(|v| v.to_str().ok()?.trim().parse().ok());
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                tracing::warn!("an answer of Google is too large");
                return Err(Problem::Unreachable.into());
            }
            body.extend_from_slice(&chunk);
        }
        let answer = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if status == 200 && !answer.is_null() {
            return Ok(answer);
        }
        let reason = answer["error"]["errors"][0]["reason"].as_str();
        let reason = reason.or(answer["error"].as_str()).unwrap_or("-");
        tracing::warn!(status, reason, "Google refused a request");
        Err(refused(status, reason, wait))
    }
}

fn refused(status: u16, reason: &str, wait: Option<u64>) -> Refusal {
    let busy = Refusal {
        problem: Problem::Busy,
        wait: Some(wait.map_or(WAIT, |s| {
            Duration::from_secs(s).clamp(Duration::from_secs(60), LONGEST_WAIT)
        })),
    };
    match (status, reason) {
        (429, _) => busy,
        (403, r) if r.ends_with("Exceeded") => busy,
        (401, _) | (403, "accessNotConfigured") => Problem::PlatformKey.into(),
        (400, r) if r.starts_with("invalid_") || r.ends_with("_client") => {
            Problem::PlatformKey.into()
        }
        (403 | 404, _) => Problem::NoAccess.into(),
        _ => Problem::Unreachable.into(),
    }
}

impl Session<'_> {
    fn url(&self, rest: &[&str]) -> Result<Url, Refusal> {
        let mut url = self.google.api.clone();
        url.path_segments_mut()
            .map_err(|()| Problem::Unreachable)?
            .pop_if_empty()
            .extend(["sites", self.property])
            .extend(rest);
        Ok(url)
    }

    pub async fn readable(&self) -> Result<bool, Refusal> {
        let request = self.google.http.get(self.url(&[])?);
        let site = self.google.send(request.bearer_auth(&self.token)).await?;
        let level = site["permissionLevel"].as_str().unwrap_or_default();
        Ok(["siteOwner", "siteFullUser", "siteRestrictedUser"].contains(&level))
    }

    async fn query(&self, body: &Value) -> Result<Value, Refusal> {
        let url = self.url(&["searchAnalytics", "query"])?;
        let request = self.google.http.post(url).json(body);
        self.google.send(request.bearer_auth(&self.token)).await
    }

    /// The last day whose numbers do not change any more. Google names the first unfinished day
    /// when its answer has one, and leaves out days without numbers. Its days are in Pacific time,
    /// 7 or 8 hours behind UTC: <https://developers.google.com/webmaster-tools/v1/searchanalytics/query>
    pub async fn finished(&self, now: DateTime<Utc>) -> Result<Option<NaiveDate>, Refusal> {
        let today = (now - TimeDelta::hours(8)).date_naive();
        let answer = self
            .query(&json!({
                "startDate": today - TimeDelta::days(i64::from(WINDOW_DAYS)),
                "endDate": today,
                "dimensions": ["date"],
                "dataState": "all",
            }))
            .await?;
        let date = |v: &Value| v.as_str()?.parse::<NaiveDate>().ok();
        if let Some(unfinished) = date(&answer["metadata"]["first_incomplete_date"]) {
            return Ok(unfinished.pred_opt());
        }
        let rows = answer["rows"].as_array().into_iter().flatten();
        Ok(rows.filter_map(|row| date(&row["keys"][0])).max())
    }

    pub async fn rows(
        &self,
        day: NaiveDate,
        start: usize,
        pages: &str,
    ) -> Result<Vec<Row>, Refusal> {
        let answer = self
            .query(&json!({
                "startDate": day,
                "endDate": day,
                "type": "web",
                "dimensions": ["page", "query"],
                "dataState": "final",
                "rowLimit": ROWS,
                "startRow": start,
                "dimensionFilterGroups": [{ "filters": [{
                    "dimension": "page",
                    "operator": "includingRegex",
                    "expression": pages,
                }] }],
            }))
            .await?;
        let answer: Rows = serde_json::from_value(answer).map_err(|e| {
            tracing::warn!(error = %e, "Google answered in an unknown form");
            Problem::Unreachable
        })?;
        Ok(answer.rows)
    }
}
