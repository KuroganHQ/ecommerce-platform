use std::time::Duration;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The theme builder service (WP23). Not `Debug`: it holds the service token.
#[derive(Clone)]
pub struct ThemeBuilder {
    pub url: reqwest::Url,
    pub token: String,
    pub http: reqwest::Client,
}

/// Contract lint and types of a source archive: why it fails, empty when it passes.
#[derive(Deserialize)]
pub struct QuickCheck {
    pub failures: Vec<String>,
    /// The same, one entry for each place in the code.
    #[serde(default)]
    pub problems: Vec<CodeProblem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeProblem {
    /// `null`: the problem is not in one file.
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub message: String,
}

impl ThemeBuilder {
    pub async fn quick_check(
        &self,
        source: Vec<u8>,
        timeout: Duration,
    ) -> Result<QuickCheck, reqwest::Error> {
        let mut url = self.url.clone();
        url.set_path("/quick-checks");
        self.http
            .post(url)
            .bearer_auth(&self.token)
            .timeout(timeout)
            .body(source)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
}
