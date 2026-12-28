//! The platform's one client at Google (OpenID Connect, authorization code flow with PKCE) and the
//! one address Google sends browsers back to. No token of Google is stored or logged.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use commerce::customers::google::{self, OpenAttempt, Person, Started};
use jsonwebtoken::{Algorithm, Validation};
use platform::Error;
use platform::config::GoogleSignInConfig;
use platform::db::tenant_tx;
use reqwest::Url;
use serde::Deserialize;
use tokio::sync::RwLock;
use utoipa_axum::router::OpenApiRouter;

use crate::AppState;
use crate::jwks::Jwks;

const RETURN: &str = "/sign-in/google/return";
const DISCOVERY_TTL: Duration = Duration::from_secs(60 * 60);
const KEYS_TTL: Duration = Duration::from_secs(60 * 60);
const KEY_RETRY: Duration = Duration::from_secs(30);

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().route(RETURN, get(back_from_google))
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

struct Endpoints {
    authorization: Url,
    token: Url,
    keys: Jwks,
    read_at: Instant,
}

pub struct GoogleSignIn {
    http: reqwest::Client,
    cfg: GoogleSignInConfig,
    validation: Validation,
    key_retry: Duration,
    endpoints: RwLock<Option<Arc<Endpoints>>>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    id_token: String,
}

#[derive(Deserialize)]
struct IdToken {
    #[serde(rename = "aud")]
    _aud: String,
    sub: String,
    nonce: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<Verified>,
}

/// Google's documentation shows the claim as a string, its tokens carry a boolean.
#[derive(Deserialize)]
#[serde(untagged)]
enum Verified {
    Flag(bool),
    Text(String),
}

impl Verified {
    fn yes(&self) -> bool {
        match self {
            Self::Flag(verified) => *verified,
            Self::Text(verified) => verified == "true",
        }
    }
}

impl GoogleSignIn {
    pub fn new(http: reqwest::Client, cfg: GoogleSignInConfig) -> Self {
        let mut validation = Validation::new(Algorithm::RS256);
        // Google signs with either spelling of its issuer.
        let short = cfg.issuer.trim_start_matches("https://");
        validation.set_issuer(&[cfg.issuer.as_str(), short]);
        validation.set_audience(&[&cfg.client_id]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.leeway = 60;
        Self {
            http,
            cfg,
            validation,
            key_retry: KEY_RETRY,
            endpoints: RwLock::default(),
        }
    }

    #[must_use]
    pub fn with_key_retry(mut self, key_retry: Duration) -> Self {
        self.key_retry = key_retry;
        self
    }

    pub async fn address(&self, started: &Started, locale: &str) -> Result<Url, Error> {
        let endpoints = self.endpoints().await.map_err(|e| {
            tracing::warn!(error = %e, "Google sign-in cannot start");
            Error::Unavailable("Google sign-in".into())
        })?;
        let mut url = endpoints.authorization.clone();
        url.query_pairs_mut()
            .append_pair("client_id", &self.cfg.client_id)
            .append_pair("redirect_uri", self.cfg.return_url.as_str())
            .append_pair("response_type", "code")
            .append_pair("scope", "openid email")
            .append_pair("state", &started.state)
            .append_pair("nonce", &started.nonce)
            .append_pair("code_challenge", &started.code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", "select_account")
            .append_pair("hl", locale);
        Ok(url)
    }

    async fn endpoints(&self) -> Result<Arc<Endpoints>, String> {
        let known = self.endpoints.read().await.clone();
        if let Some(known) = &known
            && known.read_at.elapsed() < DISCOVERY_TTL
        {
            return Ok(Arc::clone(known));
        }
        match self.discover().await {
            Ok(found) => {
                let found = Arc::new(found);
                *self.endpoints.write().await = Some(Arc::clone(&found));
                Ok(found)
            }
            Err(e) => known.ok_or(e),
        }
    }

    async fn discover(&self) -> Result<Endpoints, String> {
        let at = format!("{}/.well-known/openid-configuration", self.cfg.issuer);
        let found: Discovery = answer(self.http.get(at)).await?;
        if found.issuer != self.cfg.issuer {
            return Err("the discovery document names another issuer".into());
        }
        let url = |raw: &str| Url::parse(raw).map_err(|e| e.to_string());
        let keys = url(&found.jwks_uri)?;
        Ok(Endpoints {
            authorization: url(&found.authorization_endpoint)?,
            token: url(&found.token_endpoint)?,
            keys: Jwks::with_timing(self.http.clone(), keys, KEYS_TTL, self.key_retry),
            read_at: Instant::now(),
        })
    }

    async fn person(&self, code: &str, attempt: &OpenAttempt) -> Result<Person, String> {
        let endpoints = self.endpoints().await?;
        let ask = self.http.post(endpoints.token.clone()).form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &self.cfg.client_id),
            ("client_secret", &self.cfg.client_secret),
            ("redirect_uri", self.cfg.return_url.as_str()),
            ("code_verifier", &attempt.code_verifier),
        ]);
        let TokenAnswer { id_token } = answer(ask).await?;
        let kid = jsonwebtoken::decode_header(&id_token)
            .map_err(|e| e.to_string())?
            .kid
            .ok_or("the ID token names no key")?;
        let key = endpoints.keys.key(&kid).await.map_err(|e| e.to_string())?;
        let key = key.ok_or("the ID token is signed with an unpublished key")?;
        let token = jsonwebtoken::decode::<IdToken>(&id_token, &key, &self.validation)
            .map_err(|e| e.to_string())?
            .claims;
        if token.nonce != attempt.nonce {
            return Err("the ID token is for another attempt".into());
        }
        if token.sub.is_empty() || token.sub.len() > 255 {
            return Err("the ID token names nobody".into());
        }
        let verified = token.email_verified.is_some_and(|v| v.yes());
        Ok(Person {
            issuer: self.cfg.issuer.clone(),
            subject: token.sub,
            email: token.email.filter(|_| verified),
        })
    }
}

async fn answer<T: serde::de::DeserializeOwned>(ask: reqwest::RequestBuilder) -> Result<T, String> {
    let said = async { ask.send().await?.error_for_status()?.json().await }.await;
    said.map_err(|e| e.without_url().to_string())
}

#[derive(Default, Deserialize)]
struct FromGoogle {
    #[serde(default)]
    state: String,
    code: Option<String>,
    iss: Option<String>,
}

async fn back_from_google(
    State(s): State<AppState>,
    query: Result<Query<FromGoogle>, QueryRejection>,
) -> Result<Response, Error> {
    let client = s.google.clone().ok_or(Error::NotFound)?;
    let from = query.map(|Query(q)| q).unwrap_or_default();
    let headers = [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    let Some(state) = google::State::parse(&from.state) else {
        return Ok((StatusCode::BAD_REQUEST, headers, Html(NOT_OURS)).into_response());
    };
    let mut tx = tenant_tx(&s.db, state.tenant_id).await?;
    let returned = google::returned(&mut tx, &state).await?;
    tx.commit().await?;
    let Some(returned) = returned else {
        return Ok((StatusCode::BAD_REQUEST, headers, Html(NOT_OURS)).into_response());
    };
    let meant_for_us = from.iss.is_none_or(|iss| iss == client.cfg.issuer);
    let mut back = returned.back;
    if let Some(attempt) = returned.open {
        let mut person = None;
        if let Some(code) = from.code.filter(|_| meant_for_us) {
            match client.person(&code, &attempt).await {
                Ok(found) => person = Some(found),
                Err(e) => tracing::warn!(error = %e, "Google sign-in failed"),
            }
        }
        let mut tx = tenant_tx(&s.db, state.tenant_id).await?;
        let code = google::answered(&mut tx, &state, person.as_ref()).await?;
        tx.commit().await?;
        back = format!("{back}?code={code}");
    }
    Ok((headers, Redirect::to(&back)).into_response())
}

const NOT_OURS: &str = "<!doctype html><html lang=\"cs\"><meta charset=\"utf-8\">\
    <meta name=\"viewport\" content=\"width=device-width\"><title>Google</title>\
    <main><h1>Přihlášení se nepodařilo</h1>\
    <p>Vraťte se do obchodu a zkuste to znovu.</p>\
    <p lang=\"sk\">Prihlásenie sa nepodarilo. Vráťte sa do obchodu a skúste to znova.</p>\
    <p lang=\"en\">Signing in did not work. Go back to the shop and try again.</p></main></html>";
