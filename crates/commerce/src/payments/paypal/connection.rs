use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::settle::{self, Seen, amount, seen};
use super::{MODULE, PayPal, unavailable};
use crate::carriers::decimal;
use crate::modules::{ModuleKind, accounts};
use crate::payments::provider::{Payout, Repay, Sent, Start};
use crate::payments::start::{self, Made, Turn};
use crate::payments::{NextAction, Payments, RefundStatus, refund_row};

const ORDERS: &str = "/v2/checkout/orders";
const MAX_DESCRIPTION: usize = 127;
const FINAL_REFUSALS: [&str; 5] = [
    "INSTRUMENT_DECLINED",
    "MAX_NUMBER_OF_PAYMENT_ATTEMPTS_EXCEEDED",
    "PAYEE_BLOCKED_TRANSACTION",
    "PAYER_ACTION_REQUIRED",
    "TRANSACTION_REFUSED",
];

const REFUSES_A_REFUND: [&str; 8] = [
    "CAPTURE_FULLY_REFUNDED",
    "MAX_NUMBER_OF_REFUNDS_EXCEEDED",
    "PARTIAL_REFUND_NOT_ALLOWED",
    "PAYEE_ACCOUNT_LOCKED_OR_CLOSED",
    "PAYEE_ACCOUNT_RESTRICTED",
    "REFUND_AMOUNT_EXCEEDED",
    "REFUND_CAPTURE_CURRENCY_MISMATCH",
    "REFUND_NOT_ALLOWED",
];

/// PayPal protects a repeated request ID for 6 hours.
fn is_protected(recorded_at: DateTime<Utc>) -> bool {
    Utc::now() - recorded_at < Duration::hours(1)
}

pub(super) fn refund_status(refund: &Value) -> RefundStatus {
    match refund["status"].as_str() {
        Some("COMPLETED") => RefundStatus::Succeeded,
        Some("FAILED" | "CANCELLED") => RefundStatus::Failed,
        _ => RefundStatus::Pending,
    }
}

fn payout(refund: &Value) -> Result<Payout, Error> {
    let reference = refund["id"].as_str();
    let reference = reference.ok_or_else(|| unavailable("a refund without an ID"))?;
    Ok(Payout {
        reference: reference.to_owned(),
        status: refund_status(refund),
    })
}

fn issue(answer: &Value) -> &str {
    let issue = answer.pointer("/details/0/issue");
    issue.and_then(Value::as_str).unwrap_or("-")
}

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
        let issue = issue(&order);
        if status == 422 && FINAL_REFUSALS.contains(&issue) {
            return Ok(json!({ "id": payment, "refused": issue }));
        }
        Err(unavailable(&format!("no capture, HTTP {status}, {issue}")))
    }

    /// Brings in every refund PayPal lists, as a message does. Of an order it no longer shows
    /// nobody knows: such a refund is sent only while PayPal keeps its number.
    pub async fn find_refund(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        r: &Repay,
    ) -> Result<Option<Sent>, Error> {
        let Some(order) = self.read(&r.payment).await? else {
            return Ok((!is_protected(r.recorded_at)).then_some(Sent::LookThere));
        };
        let mut tx = platform::db::tenant_tx(db, tenant).await?;
        settle::apply_refunds(&mut tx, &r.payment, &order).await?;
        let row = refund_row(&mut tx, r.refund_id).await?;
        tx.commit().await?;
        let mut numbers = settle::refunds(&order).filter_map(settle::number_of);
        if row.provider_ref.is_none() && numbers.any(|n| n == r.refund_id) {
            return Err(unavailable("a refund of another amount under our number"));
        }
        Ok(None)
    }

    pub async fn refund(&self, r: &Repay) -> Result<Sent, Error> {
        let capture = r.capture.as_deref().filter(|id| settle::is_id(id));
        let capture = capture.ok_or_else(|| Error::Internal("no PayPal capture ID".into()))?;
        let path = format!("/v2/payments/captures/{capture}/refund");
        let once = r.refund_id.to_string();
        let refund = json!({
            "custom_id": r.refund_id,
            "amount": {"currency_code": r.currency, "value": decimal(r.amount_minor)},
        });
        let request = Some((once.as_str(), &refund));
        let (status, made) = self.call(Method::POST, &path, request).await?;
        if matches!(status, 200 | 201) {
            let asked = Some((r.amount_minor, r.currency.as_str()));
            if amount(&made["amount"]) != asked {
                return Err(unavailable("a refund of another amount under our number"));
            }
            return Ok(Sent::Accepted(payout(&made)?));
        }
        match (status, issue(&made)) {
            (422, "REFUND_FAILED_INSUFFICIENT_FUNDS") => Ok(Sent::NoBalance),
            (422, "REFUND_TIME_LIMIT_EXCEEDED") => Ok(Sent::No("refund_too_late")),
            (422, "TRANSACTION_DISPUTED") => Ok(Sent::No("refund_disputed")),
            (422, no) if REFUSES_A_REFUND.contains(&no) => Ok(Sent::Refused(no.to_owned())),
            (_, other) => Err(unavailable(&format!("no refund, HTTP {status}, {other}"))),
        }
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
                                             AND ask_at IS NOT NULL)))
           OR EXISTS (SELECT 1 FROM refunds r JOIN payment_attempts a ON a.id = r.attempt_id
               WHERE a.method = 'paypal' AND r.status = 'pending'
                 AND r.created_at > now() - interval '8 days') AS "open!""#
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
