use std::sync::LazyLock;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use platform::Error;
use platform::config::GithubConfig;
use platform::http::{FetchError, Limits, SafeClient};
use regex::Regex;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, LOCATION, RETRY_AFTER};
use reqwest::{Method, RequestBuilder, Url, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Problem;
use crate::themes::archive::MAX_UPLOAD_BYTES;

const RETURN_PATH: &str = "/themes/github/return";
const API_VERSION: &str = "2026-03-10";
const STATUS_CONTEXT: &str = "shop theme";
/// GitHub refuses a longer description of a commit status.
const MAX_STATUS_CHARS: usize = 140;
const TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD: Limits = Limits {
    max_bytes: MAX_UPLOAD_BYTES as u64,
    timeout: Duration::from_secs(120),
};
const MAX_ANSWER: usize = 32 * 1024 * 1024;
const PER_PAGE: usize = 100;
pub(super) const MAX_REPOSITORIES: usize = 500;
const SHORTEST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

static FULL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9._-]{1,99}/[A-Za-z0-9._-]{1,100}$").unwrap_or_else(|_| unreachable!())
});
static COMMIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40,64}$").unwrap_or_else(|_| unreachable!()));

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

struct Answer {
    status: u16,
    headers: HeaderMap,
    body: Value,
}

impl Answer {
    fn expect(self, status: u16) -> Result<Value, Refusal> {
        if self.status == status {
            return Ok(self.body);
        }
        let message = self.body["message"].as_str().unwrap_or("-");
        tracing::warn!(
            status = self.status,
            message,
            "GitHub did not do what was asked"
        );
        Err(match self.status {
            403 | 404 | 422 => Problem::NoAccess,
            _ => Problem::Unreachable,
        }
        .into())
    }
}

/// The platform's GitHub App. Not `Debug`: it holds secrets.
#[derive(Clone)]
pub struct Github {
    http: reqwest::Client,
    fetch: SafeClient,
    slug: String,
    client_id: String,
    client_secret: String,
    key: EncodingKey,
    webhook_secret: String,
    api: Url,
    web: Url,
    token: Url,
    admin_origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Choice {
    pub id: i64,
    pub installation: i64,
    pub name: String,
    pub default_branch: String,
}

pub(super) struct Reachable {
    pub installations: usize,
    pub repositories: Vec<Choice>,
}

pub(super) struct Commit {
    pub sha: String,
    pub author: String,
    pub message: String,
}

pub(super) enum Head {
    Commit(Commit),
    NoBranch,
    EmptyRepository,
}

pub(super) struct Session<'a> {
    github: &'a Github,
    token: String,
    /// As GitHub calls it now: a repository can be renamed.
    pub repository: String,
}

/// What a commit changes: `None` deletes a file.
pub(super) type Changes<'a> = Vec<(&'a str, Option<&'a [u8]>)>;

fn commit_id(v: &Value) -> Result<String, Refusal> {
    v["sha"]
        .as_str()
        .filter(|sha| COMMIT.is_match(sha))
        .map(str::to_owned)
        .ok_or_else(|| Problem::Unreachable.into())
}

/// The text of a commit, fit for the database and for one row of a page.
fn line(v: &Value, max: usize) -> String {
    let text = v.as_str().unwrap_or_default();
    let text = text.lines().next().unwrap_or_default();
    text.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

impl Github {
    pub fn new(
        config: &GithubConfig,
        fetch: SafeClient,
        admin_origin: &str,
    ) -> Result<Self, Error> {
        let key = EncodingKey::from_rsa_pem(config.private_key.as_bytes()).map_err(|_| {
            Error::Internal("GITHUB_APP_PRIVATE_KEY is not an RSA key in PEM".into())
        })?;
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(
            "x-github-api-version",
            HeaderValue::from_static(API_VERSION),
        );
        Ok(Self {
            http: reqwest::Client::builder()
                .default_headers(headers)
                .redirect(redirect::Policy::none())
                .timeout(TIMEOUT)
                .user_agent("commerce-platform")
                .build()
                .map_err(|e| Error::Internal(e.to_string()))?,
            fetch,
            slug: config.slug.clone(),
            client_id: config.client_id.clone(),
            client_secret: config.client_secret.clone(),
            key,
            webhook_secret: config.webhook_secret.clone(),
            api: config.api_url.clone(),
            web: config.web_url.clone(),
            token: config.token_url.clone(),
            admin_origin: admin_origin.trim_end_matches('/').to_owned(),
        })
    }

    pub(super) fn admin(&self, path: &str) -> String {
        format!("{}{path}", self.admin_origin)
    }

    pub(super) fn web(&self, path: &str) -> String {
        format!("{}/{path}", self.web.as_str().trim_end_matches('/'))
    }

    pub(super) fn sign_in_url(&self, state: &str, verifier: &str) -> Result<String, Error> {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        self.link(
            "login/oauth/authorize",
            &[
                ("client_id", &self.client_id),
                ("redirect_uri", &self.admin(RETURN_PATH)),
                ("state", state),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ],
        )
    }

    pub(super) fn install_url(&self, state: &str) -> Result<String, Error> {
        let path = format!("apps/{}/installations/new", self.slug);
        self.link(&path, &[("state", state)])
    }

    fn link(&self, path: &str, query: &[(&str, &str)]) -> Result<String, Error> {
        Url::parse_with_params(&self.web(path), query)
            .map(String::from)
            .map_err(|e| Error::Internal(e.to_string()))
    }

    /// Whether GitHub signed exactly these bytes (`X-Hub-Signature-256`).
    pub fn signed(&self, body: &[u8], signature: &str) -> bool {
        let given = signature.strip_prefix("sha256=").map(hex::decode);
        let mac = Hmac::<Sha256>::new_from_slice(self.webhook_secret.as_bytes());
        let (Some(Ok(given)), Ok(mac)) = (given, mac) else {
            return false;
        };
        mac.chain_update(body).verify_slice(&given).is_ok()
    }

    async fn send(&self, request: RequestBuilder) -> Result<Answer, Refusal> {
        let unreachable = |e: reqwest::Error| {
            tracing::warn!(error = %e.without_url(), "GitHub gave no answer");
            Refusal::from(Problem::Unreachable)
        };
        let mut res = request.send().await.map_err(unreachable)?;
        let (status, headers) = (res.status().as_u16(), res.headers().clone());
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(unreachable)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                tracing::warn!("an answer of GitHub is too large");
                return Err(Problem::Unreachable.into());
            }
            body.extend_from_slice(&chunk);
        }
        if let Some(wait) = slow_down(status, &headers) {
            return Err(Refusal {
                problem: Problem::Busy,
                wait: Some(wait),
            });
        }
        match status {
            401 => Err(Problem::PlatformKey.into()),
            500.. => Err(Problem::Unreachable.into()),
            _ => Ok(Answer {
                status,
                headers,
                body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            }),
        }
    }

    fn at(&self, path: &[&str]) -> Result<Url, Refusal> {
        let mut url = self.api.clone();
        url.path_segments_mut()
            .map_err(|()| Problem::Unreachable)?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }

    /// The person behind a `code`, as a token that only this call uses.
    pub(super) async fn person(
        &self,
        code: &str,
        verifier: Option<&str>,
    ) -> Result<Option<String>, Refusal> {
        let redirect = self.admin(RETURN_PATH);
        let mut form = vec![
            ("client_id", self.client_id.as_str()),
            ("client_secret", &self.client_secret),
            ("code", code),
            ("redirect_uri", &redirect),
        ];
        form.extend(verifier.map(|v| ("code_verifier", v)));
        let request = self.http.post(self.token.clone()).form(&form);
        let answer = self.send(request.header(ACCEPT, "application/json")).await;
        let body = answer?.body;
        if body["error"] == "incorrect_client_credentials" {
            tracing::warn!("GitHub refuses the client secret of the app");
            return Err(Problem::PlatformKey.into());
        }
        Ok(body["access_token"].as_str().map(str::to_owned))
    }

    /// The repositories the person may push to, among those that let the app in.
    pub(super) async fn reachable(&self, person: &str) -> Result<Reachable, Refusal> {
        let installations = self
            .pages(person, &["user", "installations"], "installations")
            .await?;
        let mut repositories: Vec<Choice> = vec![];
        for one in installations.iter().filter(|i| i["suspended_at"].is_null()) {
            let Some(installation) = one["id"].as_i64() else {
                continue;
            };
            let id = installation.to_string();
            let path = ["user", "installations", &id, "repositories"];
            let found = self.pages(person, &path, "repositories").await?;
            repositories.extend(found.iter().filter_map(|r| {
                let usable = r["permissions"]["push"] == true
                    && r["archived"] != true
                    && r["disabled"] != true;
                let name = r["full_name"].as_str().filter(|n| FULL_NAME.is_match(n))?;
                usable.then_some(Choice {
                    id: r["id"].as_i64()?,
                    installation,
                    name: name.to_owned(),
                    default_branch: r["default_branch"].as_str().unwrap_or("main").to_owned(),
                })
            }));
        }
        repositories.sort_by_key(|r| r.name.to_lowercase());
        repositories.truncate(MAX_REPOSITORIES);
        Ok(Reachable {
            installations: installations.len(),
            repositories,
        })
    }

    async fn pages(&self, person: &str, path: &[&str], list: &str) -> Result<Vec<Value>, Refusal> {
        let mut all = vec![];
        for page in 1..=MAX_REPOSITORIES / PER_PAGE {
            let mut url = self.at(path)?;
            url.set_query(Some(&format!("per_page={PER_PAGE}&page={page}")));
            let request = self.http.get(url).bearer_auth(person);
            let mut answer = self.send(request).await?.expect(200)?;
            let Value::Array(found) = answer[list].take() else {
                return Err(Problem::Unreachable.into());
            };
            let last = found.len() < PER_PAGE;
            all.extend(found);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// A token for one repository, good for an hour.
    pub(super) async fn open(
        &self,
        installation: i64,
        repository: i64,
    ) -> Result<Session<'_>, Refusal> {
        let now = Utc::now().timestamp();
        let claims = json!({ "iss": self.client_id, "iat": now - 60, "exp": now + 540 });
        let app = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|_| Problem::PlatformKey)?;
        let id = installation.to_string();
        let request = self
            .http
            .post(self.at(&["app", "installations", &id, "access_tokens"])?)
            .bearer_auth(app)
            .json(&json!({
                "repository_ids": [repository],
                "permissions": {
                    "contents": "write", "statuses": "write", "pull_requests": "write",
                    "metadata": "read",
                },
            }));
        let answer = self.send(request).await?.expect(201)?;
        let name = answer["repositories"][0]["full_name"].as_str();
        Ok(Session {
            github: self,
            token: answer["token"]
                .as_str()
                .ok_or(Problem::Unreachable)?
                .to_owned(),
            repository: name
                .filter(|n| FULL_NAME.is_match(n))
                .ok_or(Problem::Unreachable)?
                .to_owned(),
        })
    }
}

/// <https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api>
fn slow_down(status: u16, headers: &HeaderMap) -> Option<Duration> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<i64>().ok();
    let after = number(RETRY_AFTER.as_str());
    let spent = number("x-ratelimit-remaining") == Some(0);
    if status != 429 && !(status == 403 && (after.is_some() || spent)) {
        return None;
    }
    let reset = number("x-ratelimit-reset").filter(|_| spent);
    let secs = after.or(reset.map(|at| at - Utc::now().timestamp()));
    let secs = secs.and_then(|s| u64::try_from(s).ok()).unwrap_or(0);
    Some(Duration::from_secs(secs).clamp(SHORTEST_WAIT, LONGEST_WAIT))
}

impl Session<'_> {
    pub fn commit_url(&self, sha: &str) -> String {
        self.github
            .web(&format!("{}/commit/{sha}", self.repository))
    }

    fn at(&self, path: &str) -> Result<Url, Refusal> {
        let mut all = vec!["repos"];
        all.extend(self.repository.split('/'));
        all.extend(path.split('/'));
        self.github.at(&all)
    }

    async fn get(&self, path: &str) -> Result<Answer, Refusal> {
        let request = self.github.http.get(self.at(path)?);
        self.github.send(request.bearer_auth(&self.token)).await
    }

    async fn write(&self, method: Method, path: &str, body: Value) -> Result<Answer, Refusal> {
        let request = self.github.http.request(method, self.at(path)?).json(&body);
        self.github.send(request.bearer_auth(&self.token)).await
    }

    pub async fn head(&self, branch: &str) -> Result<Head, Refusal> {
        let answer = self.get(&format!("commits/heads/{branch}")).await?;
        match answer.status {
            409 => return Ok(Head::EmptyRepository),
            404 | 422 => return Ok(Head::NoBranch),
            _ => {}
        }
        let found = answer.expect(200)?;
        Ok(Head::Commit(Commit {
            sha: commit_id(&found)?,
            author: line(&found["commit"]["author"]["name"], 200),
            message: line(&found["commit"]["message"], 500),
        }))
    }

    /// `None` when the repository is larger than a theme may be.
    pub async fn archive(&self, sha: &str) -> Result<Option<Vec<u8>>, Refusal> {
        let answer = self.get(&format!("tarball/{sha}")).await?;
        let target = answer.headers.get(LOCATION).and_then(|v| v.to_str().ok());
        let Some(target) = target.filter(|_| answer.status == 302).map(str::to_owned) else {
            answer.expect(302)?;
            return Err(Problem::Unreachable.into());
        };
        match self.github.fetch.get(&target, DOWNLOAD).await {
            Ok(file) => Ok(Some(file.bytes)),
            Err(FetchError::TooLarge(_)) => Ok(None),
            Err(e) => {
                tracing::warn!(error = %e, "the archive of a repository could not be read");
                Err(Problem::Unreachable.into())
            }
        }
    }

    pub async fn status(
        &self,
        sha: &str,
        state: &str,
        description: &str,
        link: &str,
    ) -> Result<(), Refusal> {
        let description: String = description.chars().take(MAX_STATUS_CHARS).collect();
        let body = json!({
            "state": state,
            "description": description,
            "target_url": link,
            "context": STATUS_CONTEXT,
        });
        let answer = self
            .write(Method::POST, &format!("statuses/{sha}"), body)
            .await?;
        answer.expect(201).map(drop)
    }

    /// The first commit of an empty repository, on its default branch: GitHub's git endpoints
    /// refuse a repository without one.
    /// <https://docs.github.com/en/rest/guides/using-the-rest-api-to-interact-with-your-git-database>
    pub async fn begin(&self, readme: &[u8]) -> Result<String, Refusal> {
        let body = json!({ "message": "Start the theme", "content": STANDARD.encode(readme) });
        let answer = self
            .write(Method::PUT, "contents/README.md", body)
            .await?
            .expect(201)?;
        commit_id(&answer["commit"])
    }

    /// A commit on top of `parent` that no branch has yet.
    pub async fn commit(
        &self,
        parent: &str,
        changes: Changes<'_>,
        message: &str,
    ) -> Result<String, Refusal> {
        let before = self
            .get(&format!("git/commits/{parent}"))
            .await?
            .expect(200)?;
        let mut entries = vec![];
        for (path, bytes) in changes {
            let mut entry = json!({ "path": path, "mode": "100644", "type": "blob" });
            match bytes.map(|b| (b, std::str::from_utf8(b))) {
                None => entry["sha"] = Value::Null,
                Some((_, Ok(text))) => entry["content"] = text.into(),
                Some((bytes, Err(_))) => {
                    let body = json!({ "content": STANDARD.encode(bytes), "encoding": "base64" });
                    let blob = self.write(Method::POST, "git/blobs", body).await?;
                    entry["sha"] = commit_id(&blob.expect(201)?)?.into();
                }
            }
            entries.push(entry);
        }
        let body = json!({ "base_tree": commit_id(&before["tree"])?, "tree": entries });
        let tree = self.write(Method::POST, "git/trees", body).await?;
        let tree = commit_id(&tree.expect(201)?)?;
        let body = json!({ "message": message, "tree": tree, "parents": [parent] });
        let commit = self.write(Method::POST, "git/commits", body).await?;
        commit_id(&commit.expect(201)?)
    }

    /// Moves the branch forward to `sha`. `false`: it has other commits, or is protected.
    pub async fn advance(&self, branch: &str, sha: &str) -> Result<bool, Refusal> {
        let path = format!("git/refs/heads/{branch}");
        let body = json!({ "sha": sha, "force": false });
        let answer = self.write(Method::PATCH, &path, body).await?;
        match answer.status {
            403 | 409 | 422 => Ok(false),
            _ => answer.expect(200).map(|_| true),
        }
    }

    /// The address of the pull request; `None` when the branch has the commit already.
    pub async fn propose(
        &self,
        branch: &str,
        sha: &str,
        number: i32,
        text: &str,
    ) -> Result<Option<String>, Refusal> {
        let own = format!("shop-version-{number}-{}", &sha[..7]);
        let body = json!({ "ref": format!("refs/heads/{own}"), "sha": sha });
        let made = self.write(Method::POST, "git/refs", body).await?;
        let exists = made.status == 422;
        if !exists {
            made.expect(201)?;
        }
        let body = json!({
            "title": format!("Shop theme: version {number}"),
            "head": own,
            "base": branch,
            "body": text,
        });
        let answer = self.write(Method::POST, "pulls", body).await?;
        let found = if answer.status == 422 {
            let owner = self.repository.split('/').next().unwrap_or_default();
            let mut url = self.at("pulls")?;
            url.set_query(Some(&format!("state=all&head={owner}:{own}")));
            let request = self.github.http.get(url).bearer_auth(&self.token);
            self.github.send(request).await?.expect(200)?[0].take()
        } else {
            answer.expect(201)?
        };
        Ok(found["number"]
            .as_u64()
            .map(|n| self.github.web(&format!("{}/pull/{n}", self.repository))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn githubs_own_example_of_a_signature() {
        let key = include_str!("../../../../../fixtures/github/test-key.pem");
        let config = GithubConfig {
            slug: "s".into(),
            client_id: "c".into(),
            client_secret: "x".into(),
            private_key: key.into(),
            webhook_secret: "It's a Secret to Everybody".into(),
            api_url: "https://api.github.com".parse().unwrap(),
            web_url: "https://github.com".parse().unwrap(),
            token_url: "https://github.com/t".parse().unwrap(),
        };
        let fetch = SafeClient::new(vec![]).unwrap();
        let github = Github::new(&config, fetch, "https://admin.example").unwrap();
        let good = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        assert!(github.signed(b"Hello, World!", good));
        assert!(!github.signed(b"Hello, World?", good));
        for bad in ["", "sha256=", "sha256=zz", &good[7..]] {
            assert!(!github.signed(b"Hello, World!", bad), "{bad}");
        }
    }

    #[test]
    fn only_a_spent_limit_is_a_reason_to_wait() {
        let headers = |pairs: &[(&'static str, String)]| {
            let mut all = HeaderMap::new();
            for (name, value) in pairs {
                all.insert(*name, value.parse().unwrap());
            }
            all
        };
        let secs = |d: Option<Duration>| d.map(|d| d.as_secs());
        assert_eq!(slow_down(403, &headers(&[])), None);
        assert_eq!(
            slow_down(200, &headers(&[("retry-after", "9".into())])),
            None
        );
        assert_eq!(secs(slow_down(429, &headers(&[]))), Some(60));
        let told = headers(&[("retry-after", "120".into())]);
        assert_eq!(secs(slow_down(403, &told)), Some(120));
        let reset = (Utc::now().timestamp() + 600).to_string();
        let spent = headers(&[
            ("x-ratelimit-remaining", "0".into()),
            ("x-ratelimit-reset", reset),
        ]);
        assert!((595..=600).contains(&secs(slow_down(403, &spent)).unwrap()));
    }
}
