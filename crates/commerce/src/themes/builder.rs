use std::time::Duration;

use serde::Deserialize;

/// Covers the wait for another shop's quick check in front (each is stopped after 4 minutes).
const QUICK_CHECK_TIMEOUT: Duration = Duration::from_secs(500);

/// The theme builder service (WP23). Not `Debug`: it holds the service token.
#[derive(Clone)]
pub struct ThemeBuilder {
    pub url: reqwest::Url,
    pub token: String,
    pub http: reqwest::Client,
}

#[derive(Deserialize)]
struct QuickCheck {
    failures: Vec<String>,
}

impl ThemeBuilder {
    /// Contract lint and types of a source archive: why it fails, empty when it passes.
    pub async fn quick_check(&self, source: Vec<u8>) -> Result<Vec<String>, reqwest::Error> {
        let mut url = self.url.clone();
        url.set_path("/quick-checks");
        let answer: QuickCheck = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .timeout(QUICK_CHECK_TIMEOUT)
            .body(source)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(answer.failures)
    }
}
