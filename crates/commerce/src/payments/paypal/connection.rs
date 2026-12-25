use std::collections::BTreeMap;

use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::settle::{self, Seen, amount, seen};
use super::{MODULE, PayPal, unavailable};
use crate::carriers::decimal;
use crate::modules::{ModuleKind, accounts};
use crate::payments::provider::Start;
use crate::payments::start::{self, Made, Turn};
use crate::payments::{NextAction, Payments};

const ORDERS: &str = "/v2/checkout/orders";
const MAX_DESCRIPTION: usize = 127;
const FINAL_REFUSALS: [&str; 5] = [
    "INSTRUMENT_DECLINED",
    "MAX_NUMBER_OF_PAYMENT_ATTEMPTS_EXCEEDED",
    "PAYEE_BLOCKED_TRANSACTION",
    "PAYER_ACTION_REQUIRED",
    "TRANSACTION_REFUSED",
];

pub(crate) struct Connection {
    client: PayPal,
    account: BTreeMap<String, String>,
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let (Some(client), Some(secrets)) = (&payments.paypal, &payments.secrets) else {
            return Ok(None);
        };
        let account = accounts::opened(tx, secrets, ModuleKind::Paypal).await?;
        Ok(account.map(|account| Self {
            client: client.clone(),
            account,
        }))
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        request: Option<(&str, &Value)>,
    ) -> Result<(u16, Value), Error> {
        for last_try in [false, true] {
            let token = self.client.kept_token(&self.account).await?;
            let token = token.ok_or_else(|| unavailable("the keys are refused"))?;
            let call = self.client.call(&token, method.clone(), path, request);
            let (status, body) = call.await?;
            if status != 401 || last_try {
                return Ok((status, body));
            }
            self.client.forget_token(&self.account);
        }
        Err(unavailable("no token is accepted"))
    }

    pub fn livemode(&self) -> bool {
        self.client.livemode()
    }

    /// `None`: PayPal no longer knows the order.
    pub async fn read(&self, payment: &str) -> Result<Option<Value>, Error> {
        let path = order_path(payment)?;
        match self.call(Method::GET, &path, None).await? {
            (200, order) => Ok(Some(order)),
            (404, _) => Ok(None),
            (status, _) => Err(unavailable(&format!("HTTP {status} for an order"))),
        }
    }

    pub async fn capture(&self, payment: &str) -> Result<Value, Error> {
        let path = format!("{}/capture", order_path(payment)?);
        let once = format!("capture-{payment}");
        let request = Some((once.as_str(), &json!({})));
        let (status, order) = self.call(Method::POST, &path, request).await?;
        if matches!(status, 200 | 201) {
            return Ok(order);
        }
        let issue = order.pointer("/details/0/issue").and_then(Value::as_str);
        let issue = issue.unwrap_or("-");
        if status == 422 && FINAL_REFUSALS.contains(&issue) {
            return Ok(json!({ "id": payment, "refused": issue }));
        }
        Err(unavailable(&format!("no capture, HTTP {status}, {issue}")))
    }

    pub async fn start(&self, db: &sqlx::PgPool, start: &Start) -> Result<NextAction, Error> {
        loop {
            let link = match start::turn(db, start).await? {
                Turn::Link(link) => {
                    match settle::settle(db, self, start.tenant_id, start.attempt_id).await? {
                        Seen::Open => Some(link),
                        Seen::Unknown => {
                            settle::start_over(db, start).await?;
                            None
                        }
                        _ => return Err(at_provider()),
                    }
                }
                Turn::Mine(number) => {
                    settle::will_be_asked(db, start).await?;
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
        let attempt = start.attempt_id;
        let description = start.description.chars().take(MAX_DESCRIPTION);
        let order = json!({
            "intent": "CAPTURE",
            "purchase_units": [{
                "description": description.collect::<String>(),
                "custom_id": attempt,
                "invoice_id": format!("{}-{}", start.order_number, last_part(attempt)),
                "amount": {
                    "currency_code": start.currency,
                    "value": decimal(start.amount_minor),
                },
            }],
            "payment_source": {"paypal": {"experience_context": {
                "return_url": start.return_url,
                "cancel_url": start.return_url,
                "user_action": "PAY_NOW",
                "shipping_preference": "NO_SHIPPING",
                "payment_method_preference": "IMMEDIATE_PAYMENT_REQUIRED",
                "locale": start.locale,
            }}},
        });
        let once = attempt.to_string();
        let request = Some((once.as_str(), &order));
        let (status, made) = self.call(Method::POST, ORDERS, request).await?;
        let links = made["links"].as_array().into_iter().flatten();
        let mut links = links.filter(|l| l["rel"] == "payer-action" || l["rel"] == "approve");
        let link = links.next().and_then(|l| l["href"].as_str());
        let link = link.filter(|l| l.starts_with("https://") || l.starts_with("http://"));
        let asked = Some((start.amount_minor, start.currency.as_str()));
        let same = amount(&made["purchase_units"][0]["amount"]) == asked;
        match (status, made["id"].as_str(), link) {
            (200 | 201, Some(id), Some(link)) if same && seen(&made) == Seen::Open => Ok(Made {
                reference: id.to_owned(),
                link: link.to_owned(),
            }),
            _ => {
                let issue = made.pointer("/details/0/issue").and_then(Value::as_str);
                let issue = issue.unwrap_or(if same { "-" } else { "another amount" });
                Err(unavailable(&format!("no order, HTTP {status}, {issue}")))
            }
        }
    }
}

fn last_part(attempt: Uuid) -> String {
    attempt.simple().to_string().split_off(20)
}

fn order_path(payment: &str) -> Result<String, Error> {
    if !settle::is_id(payment) {
        return Err(Error::Internal("stored PayPal order ID".into()));
    }
    Ok(format!("{ORDERS}/{payment}"))
}

fn at_provider() -> Error {
    Error::Conflict {
        code: "payment_at_bank",
        detail: "PayPal already has this payment".into(),
    }
}

pub(crate) async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
) -> Result<Option<&'static str>, Error> {
    let on = accounts::enabled(tx).await?.contains(&ModuleKind::Paypal);
    if !on || Connection::open(tx, payments).await?.is_none() {
        return Ok(Some("paypal_off"));
    }
    let currency = sqlx::query_scalar!("SELECT currency FROM markets WHERE id = $1", market)
        .fetch_one(&mut **tx)
        .await?;
    let takes = MODULE.currencies.iter().any(|c| c.code() == currency);
    Ok((!takes).then_some("paypal_currency"))
}

pub(crate) async fn every_payment_is_final(tx: &mut TenantTx) -> Result<(), Error> {
    let open = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM payment_attempts
               WHERE method = 'paypal' AND provider_ref IS NOT NULL AND final_at IS NULL
                 AND (status = 'pending' OR (capture_asked_at IS NOT NULL
                                             AND ask_at IS NOT NULL))) AS "open!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if open {
        return Err(Error::Conflict {
            code: "paypal_open_payments",
            detail: "a PayPal payment is not final yet".into(),
        });
    }
    Ok(())
}
