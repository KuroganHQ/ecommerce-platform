//! VIES, the European Commission's VAT number check
//! (<https://ec.europa.eu/taxation_customs/vies/#/technical-information>).

use std::time::Duration;

use reqwest::Url;
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde_json::json;

use crate::company::ViesStatus;

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_ANSWER: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Vies {
    http: reqwest::Client,
    url: String,
}

#[derive(Deserialize)]
struct Answer {
    valid: bool,
}

impl Vies {
    pub fn new(base: &Url) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(Policy::none())
                .timeout(TIMEOUT)
                .build()?,
            url: format!("{}/check-vat-number", base.as_str().trim_end_matches('/')),
        })
    }

    pub async fn check(&self, vat_number: &str) -> ViesStatus {
        match self.ask(vat_number).await {
            Ok(true) => ViesStatus::Valid,
            Ok(false) => ViesStatus::Invalid,
            Err(reason) => {
                tracing::warn!(%reason, "VIES gave no usable answer; VAT is charged");
                ViesStatus::Unavailable
            }
        }
    }

    async fn ask(&self, vat_number: &str) -> Result<bool, String> {
        let (country, number) = vat_number
            .split_at_checked(2)
            .ok_or("the number has no country prefix")?;
        let mut res = self
            .http
            .post(&self.url)
            .json(&json!({ "countryCode": country, "vatNumber": number }))
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !res.status().is_success() {
            return Err(format!("HTTP {}", res.status()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|e| e.without_url().to_string())? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_ANSWER {
                return Err("the answer is too long".into());
            }
        }
        serde_json::from_slice::<Answer>(&body)
            .map(|a| a.valid)
            .map_err(|_| "the answer has no `valid` field".into())
    }
}
