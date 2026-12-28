use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::questions::{self, Asked};
use super::state::{State, state};
use super::{CLIENT_ID, CLIENT_SECRET, TRANSFER, TatraPay, method_named, unavailable};
use crate::carriers::decimal;
use crate::modules::{ModuleKind, accounts};
use crate::payments::events::Message;
use crate::payments::provider::{Cancel, ProviderKind, Start};
use crate::payments::start::{self, Made, Turn};
use crate::payments::{NextAction, Payments};

pub(crate) async fn banks(tx: &mut TenantTx) -> Result<Vec<String>, Error> {
    let banks =
        sqlx::query_scalar!("SELECT check_banks FROM carrier_accounts WHERE carrier = 'tatrapay'");
    Ok(banks.fetch_optional(&mut **tx).await?.unwrap_or_default())
}

pub(crate) struct Connection {
    client: TatraPay,
    client_id: String,
    client_secret: String,
}

pub(crate) struct Answer {
    pub state: State,
    pub said: Value,
}

impl Asked for Connection {
    const PROVIDER: ProviderKind = ProviderKind::Tatrapay;

    async fn status(&self, payment: &str, _: Option<DateTime<Utc>>) -> Result<Answer, Error> {
        Connection::status(self, payment).await
    }

    fn message(&self, tenant: Uuid, payment: &str, answer: Answer) -> Message {
        Connection::message(self, tenant, payment, answer)
    }
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let (Some(client), Some(secrets)) = (&payments.tatrapay, &payments.secrets) else {
            return Ok(None);
        };
        let account = accounts::opened(tx, secrets, ModuleKind::Tatrapay).await?;
        Ok(account.map(|mut account| Self {
            client: client.clone(),
            client_id: account.remove(CLIENT_ID).unwrap_or_default(),
            client_secret: account.remove(CLIENT_SECRET).unwrap_or_default(),
        }))
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        with: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<(u16, Value), Error> {
        for last_try in [false, true] {
            let token = self.client.token(&self.client_id, &self.client_secret);
            let token = token.await?;
            let token = token.ok_or_else(|| unavailable("the keys are refused"))?;
            let request = self.client.request(method.clone(), path, &token);
            let (status, body) = super::answer(with(request)).await?;
            if status != 401 {
                return Ok((status, body));
            }
            self.client.forget(&self.client_id, &self.client_secret);
            if last_try {
                break;
            }
        }
        Err(unavailable("no token is accepted"))
    }

    pub async fn start(&self, db: &sqlx::PgPool, start: &Start) -> Result<NextAction, Error> {
        questions::will_be_asked(db, start).await?;
        loop {
            let link = match start::turn(db, start).await? {
                Turn::Link(link) => {
                    questions::link_must_still_work(db, start.tenant_id, start.attempt_id, self)
                        .await?;
                    Some(link)
                }
                Turn::Mine(number) => {
                    let made = self.create(start).await;
                    start::store(db, start, number, made).await?
                }
            };
            if let Some(url) = link {
                return Ok(NextAction::Redirect { url });
            }
        }
    }

    async fn create(&self, start: &Start) -> Result<Made, Error> {
        let back = self.client.return_url.as_deref();
        let back = back.ok_or_else(|| unavailable("payments are off"))?;
        let ip = start.customer_ip;
        let ip = ip.ok_or_else(|| unavailable("the customer's address is not known"))?;
        let amount: Value = serde_json::from_str(&decimal(start.amount_minor))
            .map_err(|e| Error::Internal(e.to_string()))?;
        let payment = json!({
            "basePayment": {
                "instructedAmount": {"amountValue": amount, "currency": start.currency},
                "endToEnd": {"variableSymbol": start.order_number},
            },
            "bankTransfer": {},
        });
        let (status, made) = self
            .call(Method::POST, "/v1/payments", |request| {
                request
                    .header("IP-Address", ip.to_string())
                    .header("Redirect-URI", back)
                    .header("Preferred-Method", TRANSFER)
                    .header("Accept-Language", language(&start.locale))
                    .json(&payment)
            })
            .await?;
        let offers = made["availablePaymentMethods"].as_array();
        let offers = offers
            .into_iter()
            .flatten()
            .find(|m| method_named(m, TRANSFER));
        let offered = offers.is_some_and(|m| m["isAvailable"] == true);
        let link = made["tatraPayPlusUrl"].as_str();
        let link = link.filter(|link| link.starts_with("https://") || link.starts_with("http://"));
        match (status, made["paymentId"].as_str(), link) {
            (201, Some(id), Some(link)) if offered => Ok(Made {
                reference: id.to_owned(),
                link: link.to_owned(),
            }),
            _ => {
                let word = |field: &str| made[field].as_str().unwrap_or("-");
                let (code, why) = (word("errorCode"), word("errorDescription"));
                Err(unavailable(&format!(
                    "no start, HTTP {status}, {code}: {why}"
                )))
            }
        }
    }

    pub async fn status(&self, payment: &str) -> Result<Answer, Error> {
        let payment = payment_id(payment)?;
        let path = format!("/v1/payments/{payment}/status");
        let (status, said) = self.call(Method::GET, &path, |request| request).await?;
        if status != 200 {
            let code = said["errorCode"].as_str().unwrap_or("-");
            return Err(unavailable(&format!("HTTP {status}, {code} for a payment")));
        }
        let state = state(&said);
        Ok(Answer { state, said })
    }

    /// The bank cancels only a payment nobody has started to pay.
    pub async fn cancel(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        payment: &str,
    ) -> Result<Cancel, Error> {
        let mut answer = self.status(payment).await?;
        if answer.state == State::New {
            let path = format!("/v1/payments/{}", payment_id(payment)?);
            self.call(Method::DELETE, &path, |request| request).await?;
            answer = self.status(payment).await?;
        }
        questions::heard(db, tenant, Self::PROVIDER, payment, answer.state).await?;
        Ok(match answer.state {
            State::Refused => Cancel::Cancelled,
            State::Paid => Cancel::AlreadyPaid {
                success: self.message(tenant, payment, answer),
            },
            State::New | State::Waiting | State::Authorised => Cancel::TooLate,
        })
    }

    pub fn message(&self, tenant: Uuid, payment: &str, answer: Answer) -> Message {
        let mut payload = answer.said;
        payload["paymentId"] = json!(payment);
        let word = if answer.state == State::Paid {
            "paid"
        } else {
            "refused"
        };
        Message {
            id: format!("{payment}:{word}"),
            kind: format!("payment.{word}"),
            account: Some(tenant.to_string()),
            livemode: self.client.livemode(),
            payload,
        }
    }
}

fn payment_id(stored: &str) -> Result<Uuid, Error> {
    stored
        .parse()
        .map_err(|_| Error::Internal("stored TatraPay payment id".into()))
}

/// The bank writes Czech as `cz`.
fn language(locale: &str) -> &'static str {
    match locale.split('-').next().unwrap_or_default() {
        "sk" => "sk",
        "cs" => "cz",
        "de" => "de",
        "hu" => "hu",
        "pl" => "pl",
        "es" => "es",
        _ => "en",
    }
}

pub(crate) async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
) -> Result<Option<&'static str>, Error> {
    let on = accounts::enabled(tx).await?.contains(&ModuleKind::Tatrapay);
    if !on || Connection::open(tx, payments).await?.is_none() {
        return Ok(Some("tatrapay_off"));
    }
    let currency = sqlx::query_scalar!("SELECT currency FROM markets WHERE id = $1", market)
        .fetch_one(&mut **tx)
        .await?;
    Ok((currency != "EUR").then_some("tatrapay_currency"))
}

pub(crate) async fn every_payment_is_final(tx: &mut TenantTx) -> Result<(), Error> {
    let open = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM payment_attempts
               WHERE method = 'tatrapay' AND provider_ref IS NOT NULL
                 AND ask_at IS NOT NULL) AS "open!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if open {
        return Err(Error::Conflict {
            code: "tatrapay_open_payments",
            detail: "a TatraPay payment is not final yet".into(),
        });
    }
    Ok(())
}
