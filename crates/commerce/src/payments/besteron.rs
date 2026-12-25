pub(crate) mod connection;
pub(crate) mod state;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use platform::Error;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use uuid::Uuid;

use crate::carriers::{Field, FieldKind, Module, read_capped};
use crate::modules::accounts::refused;
use crate::money::Currency;

const NAME: &str = "Besteron";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

const CLIENT_ID: &str = "client_id";
const PAYMENT_KEY: &str = "payment_key";
const API_KEY: &str = "api_key";
const METHODS: &str = "methods";

const EUR: &[Currency] = &[Currency::Eur];
const CZK: &[Currency] = &[Currency::Czk];
const CURRENCIES: &[Currency] = &[Currency::Eur, Currency::Czk];

pub(crate) struct Offered {
    pub code: &'static str,
    /// `None`: a card, which has a word in every language.
    pub name: Option<&'static str>,
    pub currencies: &'static [Currency],
}

const fn offered(
    code: &'static str,
    name: &'static str,
    currencies: &'static [Currency],
) -> Offered {
    Offered {
        code,
        name: Some(name),
        currencies,
    }
}

/// Besteron's codes. No call of Besteron names the ones in a merchant's contract.
pub(crate) const PAYMENT_METHODS: [Offered; 16] = [
    offered("TATRSKBX", "Tatra banka", EUR),
    offered("GIBASKBX", "Slovenská sporiteľňa", EUR),
    offered("SUBASKBX", "VÚB banka", EUR),
    offered("POBNSKBA", "Poštová banka", EUR),
    offered("VIAMO", "Viamo", EUR),
    offered("QRPAY", "QR Pay", EUR),
    offered("GIBACZPX", "Česká spořitelna", CZK),
    offered("KOMBCZPP", "Komerční banka", CZK),
    offered("RZBCCZPP", "Raiffeisenbank", CZK),
    offered("AGBACZPP", "MONETA Money Bank", CZK),
    offered("FIOBCZPP", "Fio banka", CZK),
    offered("BACXCZPP", "UniCredit Bank", CZK),
    offered("BREXCZPPM", "mBank", CZK),
    Offered {
        code: "CARD",
        name: None,
        currencies: CURRENCIES,
    },
    offered("APPLEPAY", "Apple Pay", CURRENCIES),
    offered("GOOGLEPAY", "Google Pay", CURRENCIES),
];

pub(crate) fn codes(account: &Account) -> Vec<String> {
    let ticked = account.get(METHODS).map_or("", String::as_str);
    ticked.split(',').map(str::to_owned).collect()
}

pub(crate) fn ticked(account: &Account, currency: &str) -> impl Iterator<Item = &'static Offered> {
    let codes = codes(account);
    PAYMENT_METHODS.iter().filter(move |m| {
        codes.iter().any(|code| code == m.code) && m.currencies.iter().any(|c| c.code() == currency)
    })
}

const fn field(key: &'static str, kind: FieldKind, secret: bool) -> Field {
    Field {
        key,
        group: None,
        kind,
        secret,
        required: true,
        min_length: 1,
        max_length: 200,
    }
}

pub(crate) const MODULE: Module = Module {
    key: "besteron",
    services: &[],
    countries: &["SK", "CZ"],
    currencies: CURRENCIES,
    fields: &[
        field(CLIENT_ID, FieldKind::Text, false),
        field(PAYMENT_KEY, FieldKind::Password, true),
        field(API_KEY, FieldKind::Password, true),
        field(METHODS, FieldKind::PaymentMethods, false),
    ],
    test_mode: false,
    normalize: |account| {
        if !account.get(CLIENT_ID).bytes().all(|b| b.is_ascii_digit()) {
            return Err(refused(CLIENT_ID, "digits only"));
        }
        for key in [PAYMENT_KEY, API_KEY] {
            if !account.get(key).bytes().all(|b| b.is_ascii_graphic()) {
                return Err(refused(key, "no spaces and no accented letters"));
            }
        }
        let ticked: Vec<_> = account.get(METHODS).split(',').collect();
        let known = PAYMENT_METHODS.each_ref().map(|m| m.code);
        if let Some(unknown) = ticked.iter().find(|code| !known.contains(code)) {
            return Err(refused(
                METHODS,
                format!("{unknown}: not a method of Besteron"),
            ));
        }
        let ticked = known.into_iter().filter(|code| ticked.contains(code));
        let ticked = ticked.collect::<Vec<_>>().join(",");
        account.set(METHODS, ticked);
        Ok(())
    },
    public_key: |_| None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    Passed,
    Refused(&'static str),
    Unreachable,
}

#[derive(Clone, Copy)]
enum Service {
    Gate,
    Passive,
}

impl Service {
    fn host(self) -> &'static str {
        match self {
            Self::Gate => "gate",
            Self::Passive => "passive",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Gate => PAYMENT_KEY,
            Self::Passive => API_KEY,
        }
    }

    fn refused_part(self) -> &'static str {
        match self {
            Self::Gate => "PAYMENT_KEY",
            Self::Passive => "API_KEY",
        }
    }
}

#[derive(Clone)]
pub struct Besteron {
    http: reqwest::Client,
    api: String,
    notify_url: Option<String>,
    tokens: Arc<Mutex<Tokens>>,
}

impl std::fmt::Debug for Besteron {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Besteron")
            .field("api", &self.api)
            .field("notify_url", &self.notify_url)
            .finish_non_exhaustive()
    }
}

type Tokens = HashMap<[u8; 32], (String, Instant)>;
pub(crate) type Account = BTreeMap<String, String>;

fn token_key(service: Service, account: &Account) -> [u8; 32] {
    let of = |key| account.get(key).map_or("", String::as_str);
    Sha256::digest(format!(
        "{}\0{}\0{}",
        service.host(),
        of(CLIENT_ID),
        of(service.key())
    ))
    .into()
}

impl Besteron {
    /// `SERVICE` in `api` stands for the name of one of Besteron's services.
    pub fn new(api: &str, notify_url: Option<&str>) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        let notify_url = notify_url.map(|url| url.trim_end_matches('/').to_owned());
        Ok(Self {
            http,
            api,
            notify_url,
            tokens: Arc::default(),
        })
    }

    pub fn takes_payments(&self) -> bool {
        self.notify_url.is_some()
    }

    fn livemode(&self) -> bool {
        self.api == "https://SERVICE.besteron.com/api/v1"
    }

    fn url(&self, service: Service, path: &str) -> String {
        format!("{}/{path}", self.api.replace("SERVICE", service.host()))
    }

    /// Proves both keys and that payments may be asked for. Starts no payment, and cannot tell
    /// which methods the contract has.
    pub async fn check(&self, account: &Account) -> Checked {
        self.forget(Service::Gate, account);
        self.forget(Service::Passive, account);
        let gate = async {
            self.token(Service::Gate, account)
                .await
                .map(|t| t.is_some())
        };
        let (gate, passive) = tokio::join!(gate, self.answers_questions(account));
        let mut result = Checked::Passed;
        for (service, accepted) in [(Service::Gate, gate), (Service::Passive, passive)] {
            match accepted {
                Ok(true) => {}
                Ok(false) => return Checked::Refused(service.refused_part()),
                Err(e) => {
                    tracing::warn!(service = service.host(), error = %e, "Besteron check");
                    result = Checked::Unreachable;
                }
            }
        }
        result
    }

    async fn token(&self, service: Service, account: &Account) -> Result<Option<String>, Error> {
        let key = token_key(service, account);
        if let Ok(tokens) = self.tokens.lock()
            && let Some((token, until)) = tokens.get(&key)
            && *until > Instant::now()
        {
            return Ok(Some(token.clone()));
        }
        let of = |key| account.get(key).map_or("", String::as_str);
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", of(CLIENT_ID)),
            ("client_secret", of(service.key())),
        ];
        let request = self.http.post(self.url(service, "oauth2/token"));
        let (status, body) = answer(request.form(&form)).await?;
        let token = match (status, body["access_token"].as_str()) {
            (200, Some(token)) => token.to_owned(),
            (401 | 403, _) => return Ok(None),
            _ => return Err(unavailable(&format!("HTTP {status} for a token"))),
        };
        let seconds = body["expires_in"].as_u64().unwrap_or(0).min(86_400);
        let until = Instant::now() + Duration::from_secs(seconds.saturating_sub(60));
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.retain(|_, (_, until)| *until > Instant::now());
            tokens.insert(key, (token.clone(), until));
        }
        Ok(Some(token))
    }

    fn forget(&self, service: Service, account: &Account) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.remove(&token_key(service, account));
        }
    }

    async fn answers_questions(&self, account: &Account) -> Result<bool, Error> {
        let Some(token) = self.token(Service::Passive, account).await? else {
            return Ok(false);
        };
        let nobodys = format!("payment-intents/{}", Uuid::new_v4());
        let question = self.http.post(self.url(Service::Passive, &nobodys));
        match answer(question.bearer_auth(token)).await?.0 {
            200 | 204 => Ok(true),
            401 | 403 => Ok(false),
            status => Err(unavailable(&format!("HTTP {status} for a question"))),
        }
    }
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

async fn answer(request: reqwest::RequestBuilder) -> Result<(u16, Value), Error> {
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
    let status = response.status().as_u16();
    let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admin_offers_each_method_under_its_currency() {
        let admin = include_str!("../../../../apps/admin/src/lib/besteron.ts");
        let offered = |heading: &str| {
            let (_, rest) = admin.split_once(&format!("{heading}: {{")).unwrap();
            let (group, _) = rest.split_once('}').unwrap();
            let entries = group.split(',').filter_map(|entry| entry.split_once(':'));
            entries
                .map(|(code, _)| code.trim().to_owned())
                .collect::<Vec<_>>()
        };
        for (heading, currencies) in [("EUR", EUR), ("CZK", CZK), ("\"EUR, CZK\"", CURRENCIES)] {
            let known = PAYMENT_METHODS
                .iter()
                .filter(|m| m.currencies == currencies);
            let known: Vec<_> = known.map(|m| m.code.to_owned()).collect();
            assert_eq!(offered(heading), known, "{heading}");
        }
    }
}
