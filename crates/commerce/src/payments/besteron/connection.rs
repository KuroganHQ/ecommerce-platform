use chrono::{Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::state::{TIMEOUTED, state};
use super::{Account, Besteron, PAYMENT_METHODS, Service, answer, ticked, unavailable};
use crate::modules::{ModuleKind, accounts};
use crate::money::Currency;
use crate::payments::events::{Amount, Message, PaymentReport, Processed, payment_reported};
use crate::payments::provider::{Cancel, ProviderKind, Start};
use crate::payments::start::{self, Made, Turn};
use crate::payments::tatrapay::connection::Answer;
use crate::payments::tatrapay::questions::{self, Asked};
use crate::payments::tatrapay::state::State;
use crate::payments::{MethodKind, NextAction, Outcome, Payments, is_final, name_key};
use crate::storefront::messages;

/// Besteron ends no payment for us, so each one ends by itself after this time.
pub(super) const LIVES_FOR: Duration = Duration::minutes(15);

pub(crate) struct Connection {
    client: Besteron,
    account: Account,
}

impl Asked for Connection {
    const PROVIDER: ProviderKind = ProviderKind::Besteron;

    async fn status(&self, payment: &str) -> Result<Answer, Error> {
        let payment: Uuid = payment
            .parse()
            .map_err(|_| Error::Internal("stored Besteron payment id".into()))?;
        let path = format!("payment-intents/{payment}");
        let (status, mut body) = self.call(Service::Passive, &path, None).await?;
        let said = body["transaction"].take();
        if status != 200 || said["transactionId"] != json!(payment) {
            return Err(unavailable(&format!("HTTP {status} for a payment")));
        }
        let state = state(&said, Utc::now());
        Ok(Answer { state, said })
    }

    fn message(&self, tenant: Uuid, payment: &str, answer: Answer) -> Message {
        let said = answer.said;
        let status = said["status"].as_str().unwrap_or_default().to_owned();
        let intent = &said["paymentIntent"];
        Message {
            id: format!("{payment}:{status}"),
            kind: format!("payment.{}", status.to_lowercase()),
            account: Some(tenant.to_string()),
            livemode: self.client.livemode(),
            payload: json!({
                "transactionId": payment,
                "status": status,
                "selectedPaymentMethod": said["selectedPaymentMethod"],
                "totalAmount": intent["totalAmount"],
                "currencyCode": intent["currencyCode"],
            }),
        }
    }
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let (Some(client), Some(secrets)) = (&payments.besteron, &payments.secrets) else {
            return Ok(None);
        };
        let account = accounts::opened(tx, secrets, ModuleKind::Besteron).await?;
        Ok(account.map(|account| Self {
            client: client.clone(),
            account,
        }))
    }

    async fn call(
        &self,
        service: Service,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Error> {
        for last_try in [false, true] {
            let token = self.client.token(service, &self.account).await?;
            let token = token.ok_or_else(|| unavailable("the keys are refused"))?;
            let mut request = self.client.http.post(self.client.url(service, path));
            if let Some(body) = body {
                request = request.json(body);
            }
            let (status, said) = answer(request.bearer_auth(token)).await?;
            if status != 401 {
                return Ok((status, said));
            }
            self.client.forget(service, &self.account);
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
        let notify = self.client.notify_url.as_deref();
        let notify = notify.ok_or_else(|| unavailable("payments are off"))?;
        let methods: Vec<_> = ticked(&self.account, &start.currency)
            .map(|m| m.code)
            .collect();
        let left = start.expires_at.map_or(LIVES_FOR, |at| at - Utc::now());
        let payment = json!({
            "transactionType": "SALE",
            "totalAmount": start.amount_minor,
            "currencyCode": start.currency,
            "orderNumber": start.order_number,
            "language": language(&start.locale),
            "paymentMethods": methods,
            "buyer": { "email": start.email },
            "items": [{
                "name": start.description.chars().take(256).collect::<String>(),
                "type": "ITEM",
                "amount": start.amount_minor,
                "count": 1,
            }],
            "callback": {
                "returnUrl": format!("{notify}/return"),
                "notificationUrl": notify,
            },
            "validityTime": left.clamp(Duration::minutes(1), LIVES_FOR).num_seconds(),
            "setting": { "hideRepeat": true },
        });
        let (status, made) = self
            .call(Service::Gate, "payment-intents", Some(&payment))
            .await?;
        let id = made["data"]["transactionId"].as_str();
        let id = id.and_then(|id| id.parse::<Uuid>().ok());
        let link = made["data"]["redirectUrl"].as_str();
        let link = link.filter(|link| link.starts_with("https://") || link.starts_with("http://"));
        match (status, id, link) {
            (200, Some(id), Some(link)) => Ok(Made {
                reference: id.to_string(),
                link: format!("{link}#paymentId={id}"),
            }),
            _ => {
                let errors = made["errors"].as_array().into_iter().flatten();
                let why: Vec<_> = errors.filter_map(|e| e["errorMessage"].as_str()).collect();
                let why = why.join(" ");
                Err(unavailable(&format!("no start, HTTP {status}: {why}")))
            }
        }
    }

    pub async fn cancel(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        payment: &str,
    ) -> Result<Cancel, Error> {
        let answer = self.status(payment).await?;
        questions::heard(db, tenant, Self::PROVIDER, payment, answer.state).await?;
        Ok(match answer.state {
            State::Refused if answer.said["status"] == TIMEOUTED => Cancel::RanOut,
            State::Refused => Cancel::Cancelled,
            State::Paid => Cancel::AlreadyPaid {
                success: self.message(tenant, payment, answer),
            },
            State::New | State::Waiting | State::Authorised => Cancel::TooLate,
        })
    }
}

fn language(locale: &str) -> String {
    let language = locale.split('-').next().unwrap_or_default().to_uppercase();
    let known = ["SK", "CS", "EN", "PL", "HU", "DE", "RO", "FR", "SL", "HR"];
    known
        .into_iter()
        .find(|l| *l == language)
        .unwrap_or("EN")
        .to_owned()
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    let said = &message.payload;
    let outcome = match state(said, Utc::now()) {
        State::Paid => Outcome::Succeeded,
        State::Refused => Outcome::Failed,
        other => return Ok(Processed::Ignored(format!("payment is {other:?}"))),
    };
    let payment = said["transactionId"].as_str().unwrap_or_default();
    let ours = sqlx::query_scalar!(
        "SELECT id FROM payment_attempts WHERE method = 'besteron' AND provider_ref = $1",
        payment
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(attempt_id) = ours else {
        return Ok(Processed::Rejected("not a payment of ours".into()));
    };
    let report = PaymentReport {
        kind: &message.kind,
        attempt_id,
        payment,
        amount: Amount::Told {
            minor: said["totalAmount"].as_i64().unwrap_or(-1),
            currency: said["currencyCode"].as_str().unwrap_or_default(),
        },
        outcome,
    };
    let processed = payment_reported(tx, ProviderKind::Besteron, report).await?;
    if said["status"] == TIMEOUTED {
        questions::over_for_now(tx, ProviderKind::Besteron, payment, Utc::now()).await?;
    } else {
        is_final(tx, ProviderKind::Besteron, payment).await?;
    }
    Ok(processed)
}

/// When it runs out again, that is news and not the same word once more.
pub(crate) async fn not_over_after_all(tx: &mut TenantTx, payment: &str) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE platform.provider_events SET event_id = event_id || ':' || id
         WHERE provider = 'besteron' AND event_id = $1 AND processed_at IS NOT NULL",
        format!("{payment}:{TIMEOUTED}")
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The ticked methods, as the last check stored them beside the sealed keys.
pub(crate) async fn ways(
    tx: &mut TenantTx,
    currency: Currency,
    locale: &str,
) -> Result<Vec<String>, Error> {
    let codes =
        sqlx::query_scalar!("SELECT check_banks FROM carrier_accounts WHERE carrier = 'besteron'");
    let codes = codes.fetch_optional(&mut **tx).await?.unwrap_or_default();
    let offered = PAYMENT_METHODS
        .iter()
        .filter(|m| m.currencies.contains(&currency));
    let offered = offered.filter(|m| codes.iter().any(|code| code == m.code));
    let card = || messages::text(locale, &name_key(MethodKind::Stripe, Some("card"))).to_owned();
    Ok(offered
        .map(|m| m.name.map_or_else(card, str::to_owned))
        .collect())
}

pub(crate) async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
) -> Result<Option<&'static str>, Error> {
    let on = accounts::enabled(tx).await?.contains(&ModuleKind::Besteron);
    let Some(connection) = Connection::open(tx, payments).await?.filter(|_| on) else {
        return Ok(Some("besteron_off"));
    };
    let currency = sqlx::query_scalar!("SELECT currency FROM markets WHERE id = $1", market)
        .fetch_one(&mut **tx)
        .await?;
    let nothing = ticked(&connection.account, &currency).next().is_none();
    Ok(nothing.then_some("besteron_currency"))
}

pub(crate) async fn every_payment_is_final(tx: &mut TenantTx) -> Result<(), Error> {
    let open = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM payment_attempts
               WHERE method = 'besteron' AND provider_ref IS NOT NULL
                 AND ask_at IS NOT NULL) AS "open!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if open {
        return Err(Error::Conflict {
            code: "besteron_open_payments",
            detail: "a Besteron payment is not final yet".into(),
        });
    }
    Ok(())
}
