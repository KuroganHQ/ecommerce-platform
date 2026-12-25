use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    CLIENT_SECRET, MAX_ANSWER_BYTES, NAME, POS_ID, PayU, SECOND_KEY, Token, answer, part_key,
};
use crate::carriers::read_capped;
use crate::modules::accounts;
use crate::orders;
use crate::payments::events::Message;
use crate::payments::provider::{Cancel, Start};
use crate::payments::{AttemptStatus, NextAction, Payments, attempt, not_pending};

const LOOK_AGAIN: Duration = Duration::from_millis(250);
const LOOKS: usize = 100;

pub(crate) struct Connection {
    client: PayU,
    account: BTreeMap<String, String>,
}

fn unavailable(what: &str) -> Error {
    Error::Unavailable(format!("{NAME}: {what}"))
}

pub(crate) fn text<'a>(v: &'a Value, field: &str) -> Option<&'a str> {
    v.get(field).and_then(Value::as_str)
}

pub(crate) fn is_open(order: &Value) -> bool {
    !matches!(text(order, "status"), Some("COMPLETED" | "CANCELED"))
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let (Some(client), Some(secrets)) = (&payments.payu, &payments.secrets) else {
            return Ok(None);
        };
        let account = accounts::payu(tx, secrets).await?;
        Ok(account.map(|account| Self {
            client: client.clone(),
            account,
        }))
    }

    fn part(&self, currency: &str, part: &str) -> Result<&str, Error> {
        let key = part_key(currency, part);
        let value = self.account.get(&key).map(String::as_str);
        value.ok_or_else(|| unavailable("no point of sale for this currency"))
    }

    pub fn takes(&self, currency: &str) -> bool {
        self.part(currency, POS_ID).is_ok()
    }

    pub fn second_key(&self, currency: &str) -> Result<&str, Error> {
        self.part(currency, SECOND_KEY)
    }

    async fn call(
        &self,
        currency: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), Error> {
        let pos_id = self.part(currency, POS_ID)?;
        let secret = self.part(currency, CLIENT_SECRET)?;
        let token = answer::<Token>(self.client.token(pos_id, secret)).await?;
        let token = token.ok_or_else(|| unavailable("the keys are refused"))?;
        let url = format!("{}/api/v2_1/orders{path}", self.client.api);
        let mut request = self.client.http.request(method, url);
        request = request.bearer_auth(token.access_token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await;
        let response = response.map_err(|e| unavailable(&e.without_url().to_string()))?;
        let status = response.status().as_u16();
        let body = read_capped(NAME, response, MAX_ANSWER_BYTES).await?;
        Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    async fn create(&self, start: &Start, number: i32) -> Result<(String, String), Error> {
        let notify = self.client.notify_url.as_deref();
        let notify = notify.ok_or_else(|| unavailable("payments are off"))?;
        let ip = start.customer_ip;
        let ip = ip.ok_or_else(|| unavailable("the customer's address is not known"))?;
        let left = start
            .expires_at
            .map(|e| (e - Utc::now()).num_seconds().max(60));
        let amount = start.amount_minor.to_string();
        let order = json!({
            "notifyUrl": format!("{notify}/{}/{}", start.tenant_id, start.currency),
            "continueUrl": start.return_url,
            "customerIp": ip,
            "merchantPosId": self.part(&start.currency, POS_ID)?,
            "extOrderId": format!("{}-{number}", start.attempt_id.simple()),
            "description": start.description,
            "currencyCode": start.currency,
            "totalAmount": amount,
            "validityTime": left.map(|left| left.to_string()),
            "products": [{"name": start.description, "unitPrice": amount, "quantity": "1"}],
        });
        let (status, made) = self
            .call(&start.currency, Method::POST, "", Some(order))
            .await?;
        let web = |link: &&str| link.starts_with("https://") || link.starts_with("http://");
        let link = text(&made, "redirectUri").filter(web);
        match (status, text(&made, "orderId"), link) {
            (200 | 201 | 302, Some(id), Some(link)) => Ok((id.to_owned(), link.to_owned())),
            _ => {
                let code = made.pointer("/status/statusCode").and_then(Value::as_str);
                let code = code.unwrap_or("no order");
                Err(unavailable(&format!("HTTP {status}, {code}")))
            }
        }
    }

    /// Without automatic receipt PayU holds a paid order in WAITING_FOR_CONFIRMATION until the
    /// shop takes the money.
    pub async fn read_and_receive(&self, payment: &str, currency: &str) -> Result<Value, Error> {
        if payment.is_empty() || !payment.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Internal("stored PayU order id".into()));
        }
        let path = format!("/{payment}");
        let order = self.look(&path, currency).await?;
        if text(&order, "status") != Some("WAITING_FOR_CONFIRMATION") {
            return Ok(order);
        }
        let receipt = format!("{path}/captures");
        self.call(currency, Method::POST, &receipt, None).await?;
        self.look(&path, currency).await
    }

    async fn look(&self, path: &str, currency: &str) -> Result<Value, Error> {
        let (status, body) = self.call(currency, Method::GET, path, None).await?;
        match body.pointer("/orders/0") {
            Some(order) if status == 200 => Ok(order.clone()),
            _ => Err(unavailable(&format!("HTTP {status} for an order"))),
        }
    }

    /// PayU also cancels an order whose customer is at the bank, and the bank still sends the
    /// money. So only an order last seen as `NEW` is cancelled.
    pub async fn cancel(&self, payment: &str, currency: &str) -> Result<Cancel, Error> {
        let mut order = self.read_and_receive(payment, currency).await?;
        if text(&order, "status") == Some("NEW") {
            let path = format!("/{payment}");
            self.call(currency, Method::DELETE, &path, None).await?;
            order = self.read_and_receive(payment, currency).await?;
        }
        Ok(match text(&order, "status") {
            Some("CANCELED") => Cancel::Cancelled,
            Some("COMPLETED") => Cancel::AlreadyPaid {
                success: Message {
                    id: payment.to_owned(),
                    kind: "order.COMPLETED".into(),
                    account: None,
                    livemode: self.client.livemode(),
                    payload: order,
                },
            },
            _ => Cancel::TooLate,
        })
    }

    /// PayU documents that it refuses a repeated `extOrderId`, and shows the link of an order only
    /// in answer to a start, so a lost answer needs a new order.
    pub async fn start(&self, db: &sqlx::PgPool, start: &Start) -> Result<NextAction, Error> {
        for _ in 0..LOOKS {
            let number = match self.claim(db, start).await? {
                Claim::Link(url) => return Ok(NextAction::Redirect { url }),
                Claim::Mine(number) => number,
                Claim::Taken => {
                    tokio::time::sleep(LOOK_AGAIN).await;
                    continue;
                }
            };
            let made = self.create(start, number).await;
            let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
            orders::lock(&mut tx, start.order_id).await?;
            let (reference, link) = match &made {
                Ok((reference, link)) => (Some(reference), Some(link)),
                Err(_) => (None, None),
            };
            sqlx::query!(
                "UPDATE payment_attempts SET provider_ref = $3, payment_link = $4, start_at = NULL,
                     updated_at = now()
                 WHERE id = $1 AND start_no = $2 AND status = 'pending'",
                start.attempt_id,
                number,
                reference,
                link
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            made?;
        }
        Err(unavailable("another start is under way"))
    }

    async fn claim(&self, db: &sqlx::PgPool, start: &Start) -> Result<Claim, Error> {
        let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
        orders::lock(&mut tx, start.order_id).await?;
        if attempt(&mut tx, start.attempt_id).await?.status != AttemptStatus::Pending {
            return Err(not_pending());
        }
        let link = sqlx::query_scalar!(
            "SELECT payment_link FROM payment_attempts WHERE id = $1",
            start.attempt_id
        )
        .fetch_one(&mut *tx)
        .await?;
        if let Some(link) = link {
            return Ok(Claim::Link(link));
        }
        let number = sqlx::query_scalar!(
            "UPDATE payment_attempts SET start_no = start_no + 1, start_at = now()
             WHERE id = $1 AND (start_at IS NULL OR start_at < now() - interval '1 minute')
             RETURNING start_no",
            start.attempt_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(number.map_or(Claim::Taken, Claim::Mine))
    }
}

enum Claim {
    Link(String),
    Mine(i32),
    Taken,
}

pub(crate) async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
) -> Result<Option<&'static str>, Error> {
    if !accounts::enabled(tx)
        .await?
        .contains(&crate::modules::ModuleKind::Payu)
    {
        return Ok(Some("payu_off"));
    }
    let currency = sqlx::query_scalar!("SELECT currency FROM markets WHERE id = $1", market)
        .fetch_one(&mut **tx)
        .await?;
    let connection = Connection::open(tx, payments).await?;
    let takes = connection.is_some_and(|c| c.takes(&currency));
    Ok((!takes).then_some("payu_currency"))
}

pub(crate) struct Awaited {
    pub currency: String,
    until: DateTime<Utc>,
}

/// PayU documents 14 days as the longest time a started transfer stays open.
pub(crate) async fn awaited(tx: &mut TenantTx) -> Result<Vec<Awaited>, Error> {
    Ok(sqlx::query_as!(
        Awaited,
        r#"SELECT currency, max(coalesce(expires_at, created_at)) + interval '14 days' AS "until!"
           FROM payment_attempts
           WHERE method = 'payu' AND final_at IS NULL AND status <> 'succeeded'
             AND (status = 'pending' OR provider_ref IS NOT NULL)
             AND coalesce(expires_at, created_at) > now() - interval '14 days'
           GROUP BY currency"#
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub(crate) async fn is_final(tx: &mut TenantTx, payment: &str) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE payment_attempts SET final_at = now()
         WHERE method = 'payu' AND provider_ref = $1 AND final_at IS NULL",
        payment
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) fn in_use(payment: &Awaited) -> Error {
    Error::ConflictOn {
        code: "payu_open_payments",
        detail: format!("a PayU payment in {} is not final yet", payment.currency),
        field: payment.until.to_rfc3339(),
    }
}
