use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::refunds::plan_questions;
use super::state::{TIMEOUTED, state};
use super::{GOID, GoPay, MODULE, unavailable};
use crate::modules::{ModuleKind, accounts};
use crate::payments::events::{self, Amount, Message, PaymentReport, Processed, payment_reported};
use crate::payments::provider::{Cancel, EndedBy, ProviderKind, Start};
use crate::payments::start::{self, Made, Turn};
use crate::payments::tatrapay::connection::Answer;
use crate::payments::tatrapay::questions::{self, Asked};
use crate::payments::tatrapay::state::State;
use crate::payments::{NextAction, Outcome, Payments, is_final};

/// An untouched payment ends by itself after this time. One that is older has a QR code out: its
/// money can be on the way while GoPay still calls it untouched.
const UNTOUCHED_FOR: Duration = Duration::hours(1);

pub(crate) struct Connection {
    client: GoPay,
    account: BTreeMap<String, String>,
}

pub(crate) fn is_id(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn path(payment: &str) -> Result<String, Error> {
    if !is_id(payment) {
        return Err(Error::Internal("stored GoPay payment ID".into()));
    }
    Ok(format!("/payments/{payment}"))
}

pub(super) fn no(what: &str, status: u16, answer: &Value) -> Error {
    let word = |field: &str| answer[field].as_str().unwrap_or("-");
    let (message, detail) = (word("message"), word("detail"));
    unavailable(&format!("{what}, HTTP {status}, {message}, {detail}"))
}

impl Asked for Connection {
    const PROVIDER: ProviderKind = ProviderKind::Gopay;

    async fn status(
        &self,
        payment: &str,
        chosen_at: Option<DateTime<Utc>>,
    ) -> Result<Answer, Error> {
        let (status, said) = self.call(Method::GET, &path(payment)?, None).await?;
        if status != 200 || said["id"] != payment {
            return Err(no("no answer about a payment", status, &said));
        }
        let state = state(&said, chosen_at, Utc::now());
        Ok(Answer { state, said })
    }

    fn message(&self, tenant: Uuid, payment: &str, answer: Answer) -> Message {
        let said = answer.said;
        let state = said["state"].as_str().unwrap_or_default().to_owned();
        Message {
            id: format!("{payment}:{state}"),
            kind: format!("payment.{}", state.to_lowercase()),
            account: Some(tenant.to_string()),
            livemode: self.client.livemode(),
            payload: json!({
                "id": payment,
                "state": state,
                "amount": said["amount"],
                "currency": said["currency"],
            }),
        }
    }
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let (Some(client), Some(secrets)) = (&payments.gopay, &payments.secrets) else {
            return Ok(None);
        };
        let account = accounts::opened(tx, secrets, ModuleKind::Gopay).await?;
        Ok(account.map(|account| Self {
            client: client.clone(),
            account,
        }))
    }

    pub(super) async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Error> {
        for last_try in [false, true] {
            let token = self.client.kept_token(&self.account).await?;
            let call = self.client.call(&token, method.clone(), path, body);
            let (status, answer) = call.await?;
            if status != 401 || last_try {
                return Ok((status, answer));
            }
            self.client.forget_token(&self.account);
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
        let payment = json!({
            "amount": start.amount_minor,
            "currency": start.currency,
            "order_number": start.order_number,
            "customer": { "email": start.email },
            "callback": {
                "return_url": format!("{notify}/return"),
                "notification_url": notify,
            },
        });
        let goid = self.account.get(GOID).map_or("", String::as_str);
        let to = format!("/eshops/{goid}/payments");
        let (status, made) = self.call(Method::POST, &to, Some(&payment)).await?;
        let id = made["id"].as_str().filter(|id| is_id(id));
        let link = made["gw_url"].as_str();
        let link = link.filter(|link| link.starts_with("https://") || link.starts_with("http://"));
        match (status, id, link) {
            (201, Some(id), Some(link)) => Ok(Made {
                reference: id.to_owned(),
                link: format!("{link}#paymentId={id}"),
            }),
            _ => Err(no("no start", status, &made)),
        }
    }

    pub async fn cancel(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        payment: &str,
        by: EndedBy,
    ) -> Result<Cancel, Error> {
        let mut tx = platform::db::tenant_tx(db, tenant).await?;
        let a = sqlx::query!(
            r#"SELECT coalesce(asked_since, created_at) AS "started!", chosen_at
               FROM payment_attempts WHERE method = 'gopay' AND provider_ref = $1"#,
            payment
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if by == EndedBy::Person && Utc::now() - a.started < UNTOUCHED_FOR {
            match self.call(Method::DELETE, &path(payment)?, None).await? {
                (204, _) => return Ok(Cancel::Cancelled),
                (409, _) => {}
                (status, said) => return Err(no("the payment goes on", status, &said)),
            }
        }
        let answer = self.status(payment, a.chosen_at).await?;
        questions::heard(db, tenant, Self::PROVIDER, payment, answer.state).await?;
        Ok(match answer.state {
            State::Refused if answer.said["state"] == TIMEOUTED => Cancel::RanOut,
            State::Refused => Cancel::Cancelled,
            State::Paid => {
                let success = self.message(tenant, payment, answer);
                events::store(db, Self::PROVIDER, success.clone()).await?;
                Cancel::AlreadyPaid { success }
            }
            State::New | State::Waiting | State::Authorised => Cancel::TooLate,
        })
    }
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    let said = &message.payload;
    let outcome = match state(said, None, Utc::now()) {
        State::Paid => Outcome::Succeeded,
        State::Refused => Outcome::Failed,
        other => return Ok(Processed::Ignored(format!("payment is {other:?}"))),
    };
    let payment = said["id"].as_str().unwrap_or_default();
    let ours = sqlx::query_scalar!(
        "SELECT id FROM payment_attempts WHERE method = 'gopay' AND provider_ref = $1",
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
            minor: said["amount"].as_i64().unwrap_or(-1),
            currency: said["currency"].as_str().unwrap_or_default(),
        },
        outcome,
    };
    let processed = payment_reported(tx, ProviderKind::Gopay, report).await?;
    if said["state"] == TIMEOUTED {
        questions::over_for_now(tx, ProviderKind::Gopay, payment, Utc::now()).await?;
    } else {
        is_final(tx, ProviderKind::Gopay, payment).await?;
        plan_questions(tx, attempt_id).await?;
    }
    Ok(processed)
}

pub(crate) async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
) -> Result<Option<&'static str>, Error> {
    let on = accounts::enabled(tx).await?.contains(&ModuleKind::Gopay);
    if !on || Connection::open(tx, payments).await?.is_none() {
        return Ok(Some("gopay_off"));
    }
    let currency = sqlx::query_scalar!("SELECT currency FROM markets WHERE id = $1", market)
        .fetch_one(&mut **tx)
        .await?;
    let takes = MODULE.currencies.iter().any(|c| c.code() == currency);
    Ok((!takes).then_some("gopay_currency"))
}

pub(crate) async fn every_payment_is_final(tx: &mut TenantTx) -> Result<(), Error> {
    let open = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM payment_attempts
               WHERE method = 'gopay' AND provider_ref IS NOT NULL
                 AND ask_at IS NOT NULL)
           OR EXISTS (SELECT 1 FROM refunds r JOIN payment_attempts a ON a.id = r.attempt_id
               WHERE a.method = 'gopay' AND r.status = 'pending'
                 AND r.created_at > now() - interval '8 days') AS "open!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if open {
        return Err(Error::Conflict {
            code: "gopay_open_payments",
            detail: "a GoPay payment or refund is not final yet".into(),
        });
    }
    Ok(())
}
