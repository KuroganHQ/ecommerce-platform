use std::collections::BTreeMap;
use std::time::Duration;

use platform::Error;
use serde::Deserialize;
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

/// Besteron's codes. No call of Besteron names the ones in a merchant's contract.
pub(crate) const PAYMENT_METHODS: [(&str, &[Currency]); 16] = [
    ("TATRSKBX", EUR),
    ("GIBASKBX", EUR),
    ("SUBASKBX", EUR),
    ("POBNSKBA", EUR),
    ("VIAMO", EUR),
    ("QRPAY", EUR),
    ("GIBACZPX", CZK),
    ("KOMBCZPP", CZK),
    ("RZBCCZPP", CZK),
    ("AGBACZPP", CZK),
    ("FIOBCZPP", CZK),
    ("BACXCZPP", CZK),
    ("BREXCZPPM", CZK),
    ("CARD", CURRENCIES),
    ("APPLEPAY", CURRENCIES),
    ("GOOGLEPAY", CURRENCIES),
];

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
        let known = PAYMENT_METHODS.map(|(code, _)| code);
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

#[derive(Debug, Clone)]
pub struct Besteron {
    http: reqwest::Client,
    api: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

type Account = BTreeMap<String, String>;

impl Besteron {
    /// `SERVICE` in `api` stands for the name of one of Besteron's services.
    pub fn new(api: &str) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("{NAME} HTTP client: {e}")))?;
        let api = api.trim_end_matches('/').to_owned();
        Ok(Self { http, api })
    }

    fn url(&self, service: Service, path: &str) -> String {
        format!("{}/{path}", self.api.replace("SERVICE", service.host()))
    }

    /// Proves both keys and that payments may be asked for. Starts no payment, and cannot tell
    /// which methods the contract has.
    pub async fn check(&self, account: &Account) -> Checked {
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
        let of = |key| account.get(key).map_or("", String::as_str);
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", of(CLIENT_ID)),
            ("client_secret", of(service.key())),
        ];
        let request = self
            .http
            .post(self.url(service, "oauth2/token"))
            .form(&form);
        let Some(body) = answer(request).await? else {
            return Ok(None);
        };
        let token = serde_json::from_slice::<Token>(&body);
        token
            .map(|t| Some(t.access_token))
            .map_err(|_| unavailable("unexpected answer to a login"))
    }

    async fn answers_questions(&self, account: &Account) -> Result<bool, Error> {
        let Some(token) = self.token(Service::Passive, account).await? else {
            return Ok(false);
        };
        let nobodys = format!("payment-intents/{}", Uuid::new_v4());
        let question = self.http.post(self.url(Service::Passive, &nobodys));
        Ok(answer(question.bearer_auth(token)).await?.is_some())
    }
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME} is unavailable: {what}"))
}

/// `None`: Besteron refused the keys, or the service is not enabled for the account.
async fn answer(request: reqwest::RequestBuilder) -> Result<Option<Vec<u8>>, Error> {
    let response = request.send().await;
    let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
    match response.status().as_u16() {
        200 | 204 => read_capped(NAME, response, MAX_ANSWER_BYTES)
            .await
            .map(Some),
        401 | 403 => Ok(None),
        status => Err(unavailable(&format!("HTTP {status}"))),
    }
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
            let known = PAYMENT_METHODS.iter().filter(|(_, c)| *c == currencies);
            let known: Vec<_> = known.map(|(code, _)| code.to_string()).collect();
            assert_eq!(offered(heading), known, "{heading}");
        }
    }
}
