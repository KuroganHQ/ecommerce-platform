//! The published signing keys of an issuer (JWKS), cached. An unknown `kid` forces a refresh, but
//! fetches (including failed ones) are throttled, so forged kids or an outage at the issuer cannot
//! hammer it or stall requests.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jsonwebtoken::DecodingKey;
use jsonwebtoken::jwk::JwkSet;
use platform::Error;
use reqwest::Url;
use tokio::sync::{Mutex, RwLock};

const JWKS_TTL: Duration = Duration::from_secs(10 * 60);
const MIN_FETCH_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default)]
struct KeyCache {
    keys: HashMap<String, DecodingKey>,
    /// Last successful fetch.
    fetched_at: Option<Instant>,
    /// Last fetch attempt, successful or not.
    last_attempt: Option<Instant>,
    last_failed: bool,
}

pub struct Jwks {
    http: reqwest::Client,
    url: Url,
    ttl: Duration,
    retry_interval: Duration,
    cache: Arc<RwLock<KeyCache>>,
    /// Single flight: one JWKS fetch at a time.
    refresh: Arc<Mutex<()>>,
}

impl Jwks {
    pub fn new(http: reqwest::Client, url: Url) -> Self {
        Self::with_timing(http, url, JWKS_TTL, MIN_FETCH_INTERVAL)
    }

    /// Custom cache timings (tests): `ttl` of a good key set, minimum `retry_interval`
    /// between fetches.
    pub fn with_timing(
        http: reqwest::Client,
        url: Url,
        ttl: Duration,
        retry_interval: Duration,
    ) -> Self {
        Self {
            http,
            url,
            ttl,
            retry_interval,
            cache: Arc::default(),
            refresh: Arc::default(),
        }
    }

    /// `None` when the issuer does not publish `kid`.
    pub async fn key(&self, kid: &str) -> Result<Option<DecodingKey>, Error> {
        {
            let cache = self.cache.read().await;
            if is_fresh(cache.fetched_at, self.ttl)
                && let Some(key) = cache.keys.get(kid)
            {
                return Ok(Some(key.clone()));
            }
        }

        let single_flight = Arc::clone(&self.refresh).lock_owned().await;
        // Every fetch, successful or not, counts against the throttle: neither unknown kids
        // nor an auth outage can make each request wait on a JWKS fetch.
        let fetch = {
            let mut cache = self.cache.write().await;
            let wanted = !is_fresh(cache.fetched_at, self.ttl) || !cache.keys.contains_key(kid);
            let allowed = !is_fresh(cache.last_attempt, self.retry_interval);
            if wanted && allowed {
                cache.last_attempt = Some(Instant::now());
            }
            wanted && allowed
        };
        if fetch {
            let ask = self.http.get(self.url.clone());
            let cache = Arc::clone(&self.cache);
            let load = tokio::spawn(async move {
                let _single_flight = single_flight;
                // No cache lock held here: requests with known, fresh keys are not blocked.
                let fetched = fetch_keys(ask).await;
                let mut cache = cache.write().await;
                match fetched {
                    Ok(keys) => {
                        cache.keys = keys;
                        cache.fetched_at = Some(Instant::now());
                        cache.last_failed = false;
                    }
                    Err(e) => {
                        // Keep serving known keys while the issuer is unreachable.
                        tracing::warn!(error = %e, "JWKS refresh failed");
                        cache.last_failed = true;
                    }
                }
            });
            load.await
                .map_err(|e| Error::Internal(format!("JWKS refresh: {e}")))?;
        }
        let cache = self.cache.read().await;
        match cache.keys.get(kid) {
            Some(key) => Ok(Some(key.clone())),
            None if cache.last_failed => Err(Error::Unavailable("JWKS unavailable".into())),
            None => Ok(None),
        }
    }
}

async fn fetch_keys(ask: reqwest::RequestBuilder) -> Result<HashMap<String, DecodingKey>, String> {
    let set: JwkSet = ask
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(set
        .keys
        .iter()
        .filter_map(|jwk| {
            let kid = jwk.common.key_id.clone()?;
            DecodingKey::from_jwk(jwk).ok().map(|key| (kid, key))
        })
        .collect())
}

fn is_fresh(at: Option<Instant>, max_age: Duration) -> bool {
    at.is_some_and(|t| t.elapsed() < max_age)
}
