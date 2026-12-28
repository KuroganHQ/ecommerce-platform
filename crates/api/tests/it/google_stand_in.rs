//! Google as its documentation describes it: a discovery document, published keys and a token
//! endpoint that gives an ID token once for a code, its PKCE verifier and the registered address.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::common::now;

pub(crate) const RETURN: &str = "http://api.test/sign-in/google/return";
const CLIENT: &str = "platform.apps.googleusercontent.com";
const SECRET: &str = "google-secret";
pub(crate) const SLOW: Duration = Duration::from_millis(1500);

const KEY_A: &str = "-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC1OBT0NLWz9x4i
ZbUuaPgD/dXfRkj+0ddz5war4x3qAr4hR4c5zyMjgrpiyfPJthLGcGNcBi2YLCLj
pRoe9b0CuHSwPG/cOwgFbioUyi0BT+0vveomPVZ/PaGBTrviGf7uNC9D2qL/23zY
PVo7VOyz9u+LunjPQxWFEUCvWvP40ZfabcAd17hQj3a+kaRc+648b+chZG5TbGbj
b0V/2NdyR9L7+kKi3I7iEP5ntvLmpwhLlHvZP4USK4hC0Bx19JkocXYtkg584kzN
vrXgOecPilv4NWZqxj0N8qzWsmixWd/MMqtEPf/bpHiFUQCH+snfZWrgaJm3e4rO
B1YBDl2zAgMBAAECggEAFpaj/gCn+YO/DNiSqfNJnu2///G53ZF4gqj0au6HZwjq
fCl3UJxiK+X6p5+2tJjuZC/UIr9eZY5y1t9Yjy1gXvtxCBqwcsok6NBfjHHbBEPb
M80/Z37Tzk53WC/hOYC2BykYDyQslynbuPSEz8p5KsGIAGnA70zUXN7WqkTzDjuT
5vADJVu7HU7fUEyLsKQ3ryRjWMWilpRjxD2oaI5Eq6chja8kZxsW/i2Nx1//U8qw
Xw+BCS+o4W9fPwiixY8czSAXyAKerpvTGgTYwInTGL8WIlC6Uh7FGGNSwMZyPRZo
lk417v6Lj9Wwt36aqDtCdkyPoVwO/iPb7cdF4EPqWQKBgQDwPBo468Tulngqbr2O
tz4VclgBAV+HCIwXnHY/ThjGc2S/I5faRpOsGGFM5cCjehL0Sowz9WwpFaOdWSkP
qDPV6gSB/gYOGQ+xltIpuUEw+YhUDZk4tLepnxmq2sQ+9u4BUT+8Qs05eRl9ohGG
3eDdXchXNTy9r6x3JGW9IyULJQKBgQDBHIbrdy1xGhRlQGIb0K0yZZ8bZQalqfzZ
BO4pMTJBQjUNHQYtX+eMCTD2xE/KHnPLfuvCnoP6ZaFvzewP9nbzTxHDY6Y9thGq
22sxAmHMiZOhhczTln8qokKcwmM1vsnUniXZsHrBG7YNbxltGmNLsY9aXp9UNJhz
2aqCCTIZ9wKBgGAmTgB2LK2pP5MMG4YhRRHkX+CXIhqziw5wKsuPgE79JFdz8XUF
RllcsKTMV9uWIjvwEklBcvbGmGODqfGASq7VKNS2TMobsbJMQPU+Fh9539x0TNzr
R472BJnjUSQ6RGv2juHUgrr8Av3LfeRSrYsr2+E7h4IL66ULxkR66nqZAoGBAIUW
Ee3JLqoZ3SCCpJqi0BpBasvIbjJR2o3+FdyRqR7McB9fd1hiFgOuee43EP4syoTe
LcDs2ewBiqaw9hVyODwqrAVKcdFp3vcvTMpz5868qd/RhH315CIPvXSnixQJLrO3
YkKKm67mWCsd/Bny66fI8RDI0WmI7eA5jIcdq0e1AoGBALhU8NqWUKHgdAiyaKHf
Q+Vzk2pR5YFAT3q+VnU6tFLv0boyJmS7XaM2hsPIadUIRrAT0iRA6lH2cHvVXGNn
enn9RjoqPqDnU8tF8KzI0iYv0HwbEbqEOEJcf6jCcFX8SK4zTCnoSra7FDfWN4wV
SduFpIrdKxXi0fJXZ0fJVdaA
-----END PRIVATE KEY-----";
const KEY_B: &str = "-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC4JGncYloTKKA1
SFevN166zEW8hh1Sxzq6n3EEAxpmt/pKzTH+tJyD7DylEbX+hC8Dcv7sBfTlbdwe
rFs76FnsiJLMvB0C5Lmcsm0JhhBT4itJfpGO75iMJa6w1inqr9TcyN/A7LYi5/fP
8XtE+Cq8z0dFTwE6mdQu8OxjEwMbNM4PXdhEhjxdGwLW8PeHz5BkhlRG/ukt1qRP
Z2ZcbpSdtq9yobZ0aKob2PTOjT4mIvlENGY8xYjebX0ikm5ZF1rKP0gS1hir44lG
1LBD7i1bkOpsMhcOqqJJ66WneISSE+Usvv6GeSUv6U+7EPQSkSF/ggaZPl2lU0aG
GZLyop7JAgMBAAECggEAEdVc9z4DMTXPBjoCW/LF1ttvqYlnj5vB4U8Nt/DA/s+0
isgCnoNJYTFg0i+763FLyE67x4nwJMQV/FZ+43dmNhUn+nIBcUVLgJR7IN/99tHB
lXWPjUNBB9miaHflSVhMCjHeEaYbIZhLlLTzVkOeh/ifE2RKXy2EsiMdEZ9Gvryc
8mFoJUHFXVvTO7yOS5hB3NzHRnKg+/aHXzH0rkDcxf5eb7wcUJ0o7bmyJNaSnIRM
GAcFCEhSQILpC7yq+qRtFyuKQRJx3a4Yul83aoGVNGyI+xsO8uyzUKVQLNQZSTot
CwmNspDeMO73NwRmgEHFF5UkMygNZr9btQh1BO1b8QKBgQD7Y1kWCSUurYzjUIKh
EYTyCMeW/ambOM46EJ5ysuEEoLCJ1xkADAEszNsevofkg+ondNisHHZmT2P9HDsR
hPiB8h5Aldy9FWFWV+LzTB8YiIlVfNYeIWZls24Yb7uBskC4SjFCd9bJUwveZXpq
yfO13eb8qvgpkUCJd48QD61PVQKBgQC7hT5LTO2DAx6dtSVz8K7Uhaqlwzn7IKdR
SiVcrwQ5W1G3KzjZY3bgDQUup6Xcg5JgdVQFVkMDYyWrzSi/eRxRGKNU0vpzBFbx
xmks/JvUFoTXyG9zlU/sgsg3lTi2Bl2XPLdpC4F0wcEU+FnvBRW5BJ2//IrUVWI3
8FMCcpKJpQKBgQDojOUSf29IGQAmIIpXGe/UPs70HMBTeV89U7ZgAJ4sO8JUIQld
g71qhi+F51eqy2VHDs6JmOLmjja/JOh3snx5KVNXB8tll2uuBitKSnbRqSzySkOB
KACjwDLupB3fQtigIvIivN2S7CIkn9d5Bk1PRnGx9y8OtPHwuQs9HmOC6QKBgQCH
BYD+TUzzucpQuj9WhSYNppViN/lGxpNTZ/UREIAVIJjtL/UGKqVM3HMvzc0Sw7Yh
ODoggaVNChX054uAmx71ka0BhcyKBsTn3/qZRuaZRwGuMgd2DTv4S48I3qxv/JNl
M3XI8FztihmSFOUEwv+KMjW4KIp6K2TGbIgIyiCTdQKBgEN8qjuDgQXk/wyWMWbn
eQLrBzm4ASic71VO5j5ZSrg4kC1a1eA5SwIZYkZ1MkKj5BA4Vn7V4VRWPYhu7kbV
Gf+ozxY9f8XWxxHa57tdveE+ZkTI8tYNjaJzaYs8tt/r5Xg6aqCHj3L2EKlK8fib
om1JwCDl9lS2jc2vzcvQAPLU
-----END PRIVATE KEY-----";
const N_A: &str = "tTgU9DS1s_ceImW1Lmj4A_3V30ZI_tHXc-cGq-Md6gK-IUeHOc8jI4K6YsnzybYSxnBjXAYtmCwi46UaHvW9Arh0sDxv3DsIBW4qFMotAU_tL73qJj1Wfz2hgU674hn-7jQvQ9qi_9t82D1aO1Tss_bvi7p4z0MVhRFAr1rz-NGX2m3AHde4UI92vpGkXPuuPG_nIWRuU2xm429Ff9jXckfS-_pCotyO4hD-Z7by5qcIS5R72T-FEiuIQtAcdfSZKHF2LZIOfOJMzb614DnnD4pb-DVmasY9DfKs1rJosVnfzDKrRD3_26R4hVEAh_rJ32Vq4GiZt3uKzgdWAQ5dsw";
const N_B: &str = "uCRp3GJaEyigNUhXrzdeusxFvIYdUsc6up9xBAMaZrf6Ss0x_rScg-w8pRG1_oQvA3L-7AX05W3cHqxbO-hZ7IiSzLwdAuS5nLJtCYYQU-IrSX6Rju-YjCWusNYp6q_U3MjfwOy2Iuf3z_F7RPgqvM9HRU8BOpnULvDsYxMDGzTOD13YRIY8XRsC1vD3h8-QZIZURv7pLdakT2dmXG6UnbavcqG2dGiqG9j0zo0-JiL5RDRmPMWI3m19IpJuWRdayj9IEtYYq-OJRtSwQ-4tW5DqbDIXDqqiSeulp3iEkhPlLL7-hnklL-lPuxD0EpEhf4IGmT5dpVNGhhmS8qKeyQ";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Key {
    A,
    B,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Trouble {
    None,
    Down,
    Slow,
}

struct Grant {
    id_token: String,
    challenge: String,
}

#[derive(Clone)]
pub(crate) struct Google {
    pub(crate) issuer: String,
    pub(crate) trouble: Arc<Mutex<Trouble>>,
    pub(crate) published: Arc<Mutex<Vec<Key>>>,
    pub(crate) exchanges: Arc<Mutex<usize>>,
    grants: Arc<Mutex<HashMap<String, Grant>>>,
}

pub(crate) struct Person {
    pub(crate) sub: &'static str,
    pub(crate) email: &'static str,
}

pub(crate) struct Answer {
    pub(crate) state: String,
    pub(crate) code: String,
}

impl Answer {
    pub(crate) fn path(&self) -> String {
        format!(
            "/sign-in/google/return?state={}&code={}&scope=email+openid&authuser=0",
            self.state, self.code
        )
    }
}

fn jwk(key: Key) -> Value {
    let (kid, n) = match key {
        Key::A => ("a", N_A),
        Key::B => ("b", N_B),
    };
    json!({"kty": "RSA", "alg": "RS256", "use": "sig", "kid": kid, "n": n, "e": "AQAB"})
}

impl Google {
    pub(crate) async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let google = Self {
            issuer: format!("http://{}", listener.local_addr().unwrap()),
            trouble: Arc::new(Mutex::new(Trouble::None)),
            published: Arc::new(Mutex::new(vec![Key::A])),
            exchanges: Arc::default(),
            grants: Arc::default(),
        };
        let router = axum::Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/certs", get(certs))
            .route("/token", post(token))
            .with_state(google.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        google
    }

    pub(crate) fn client(&self) -> api::google::GoogleSignIn {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        api::google::GoogleSignIn::new(
            http,
            platform::config::GoogleSignInConfig {
                client_id: CLIENT.into(),
                client_secret: SECRET.into(),
                return_url: RETURN.parse().unwrap(),
                issuer: self.issuer.clone(),
            },
        )
        .with_key_retry(Duration::ZERO)
    }

    pub(crate) fn agrees(&self, url: &str, person: &Person) -> Answer {
        self.answers(url, person, Key::A, |_| {})
    }

    pub(crate) fn answers(
        &self,
        url: &str,
        person: &Person,
        key: Key,
        change: impl FnOnce(&mut Value),
    ) -> Answer {
        let asked = Asked::parse(&self.issuer, url);
        let mut claims = json!({
            "iss": self.issuer,
            "azp": CLIENT,
            "aud": CLIENT,
            "sub": person.sub,
            "email": person.email,
            "email_verified": true,
            "nonce": asked.nonce,
            "iat": now(),
            "exp": now() + 3600,
        });
        change(&mut claims);
        let (kid, pem) = match key {
            Key::A => ("a", KEY_A),
            Key::B => ("b", KEY_B),
        };
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
        header.kid = Some(kid.into());
        let signer = jsonwebtoken::EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap();
        let id_token = jsonwebtoken::encode(&header, &claims, &signer).unwrap();
        self.grants(&asked, id_token)
    }

    pub(crate) fn answers_with_token(&self, url: &str, id_token: String) -> Answer {
        self.grants(&Asked::parse(&self.issuer, url), id_token)
    }

    fn grants(&self, asked: &Asked, id_token: String) -> Answer {
        let code = format!("4/{}", uuid::Uuid::new_v4().simple());
        let grant = Grant {
            id_token,
            challenge: asked.challenge.clone(),
        };
        self.grants.lock().unwrap().insert(code.clone(), grant);
        Answer {
            state: asked.state.clone(),
            code,
        }
    }
}

pub(crate) struct Asked {
    pub(crate) state: String,
    pub(crate) nonce: String,
    challenge: String,
}

impl Asked {
    pub(crate) fn parse(issuer: &str, url: &str) -> Self {
        let url = reqwest::Url::parse(url).unwrap();
        assert!(
            url.as_str().starts_with(&format!("{issuer}/auth?")),
            "{url}"
        );
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], CLIENT);
        assert_eq!(q["redirect_uri"], RETURN);
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["scope"], "openid email");
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(q["state"].len() >= 32 && q["nonce"].len() >= 32);
        Self {
            state: q["state"].clone(),
            nonce: q["nonce"].clone(),
            challenge: q["code_challenge"].clone(),
        }
    }
}

impl Google {
    async fn trouble(&self) -> Result<(), StatusCode> {
        let trouble = *self.trouble.lock().unwrap();
        match trouble {
            Trouble::None => Ok(()),
            Trouble::Down => Err(StatusCode::BAD_GATEWAY),
            Trouble::Slow => {
                tokio::time::sleep(SLOW).await;
                Ok(())
            }
        }
    }
}

async fn discovery(State(g): State<Google>) -> Result<Json<Value>, StatusCode> {
    g.trouble().await?;
    let at = |path: &str| format!("{}/{path}", g.issuer);
    Ok(Json(json!({
        "issuer": g.issuer,
        "authorization_endpoint": at("auth"),
        "token_endpoint": at("token"),
        "jwks_uri": at("certs"),
        "response_types_supported": ["code"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "code_challenge_methods_supported": ["plain", "S256"],
    })))
}

async fn certs(State(g): State<Google>) -> Result<Json<Value>, StatusCode> {
    g.trouble().await?;
    let keys: Vec<Value> = g
        .published
        .lock()
        .unwrap()
        .iter()
        .copied()
        .map(jwk)
        .collect();
    Ok(Json(json!({ "keys": keys })))
}

async fn token(
    State(g): State<Google>,
    axum::Form(form): axum::Form<HashMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    *g.exchanges.lock().unwrap() += 1;
    let refused = |status, error: &str| (status, Json(json!({ "error": error })));
    g.trouble().await.map_err(|s| refused(s, "backend_error"))?;
    let field = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    if field("client_id") != CLIENT || field("client_secret") != SECRET {
        return Err(refused(StatusCode::UNAUTHORIZED, "invalid_client"));
    }
    if field("grant_type") != "authorization_code" || field("redirect_uri") != RETURN {
        return Err(refused(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let grant = g.grants.lock().unwrap().remove(field("code"));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(field("code_verifier").as_bytes()));
    match grant.filter(|grant| grant.challenge == challenge) {
        Some(grant) => Ok(Json(json!({
            "access_token": "ya29.unused",
            "expires_in": 3599,
            "scope": "openid https://www.googleapis.com/auth/userinfo.email",
            "token_type": "Bearer",
            "id_token": grant.id_token,
        }))),
        None => Err(refused(StatusCode::BAD_REQUEST, "invalid_grant")),
    }
}
