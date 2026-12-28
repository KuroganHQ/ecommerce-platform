use md5::digest::CtOutput;
use md5::{Digest, Md5};
use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::connection::{Connection, is_open, refund_status, text};
use crate::payments::events::{
    Amount, Message, PaymentReport, Processed, RefundReport, payment_reported, refund_reported,
    store,
};
use crate::payments::provider::ProviderKind;
use crate::payments::{Outcome, Payments, RefundStatus, is_final};

const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const STATUSES: [&str; 5] = [
    "NEW",
    "PENDING",
    "WAITING_FOR_CONFIRMATION",
    "COMPLETED",
    "CANCELED",
];

fn refused() -> Error {
    Error::Unauthorized {
        code: "invalid_signature",
    }
}

/// PayU documents no other signature than MD5, so a message is only a hint: [`confirmed`] asks
/// PayU.
fn verify(header: &str, body: &[u8], second_key: &str) -> Result<(), Error> {
    let part = |name: &str| {
        let mut parts = header.split(';').filter_map(|p| p.trim().split_once('='));
        parts.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let given = part("signature").and_then(|s| hex::decode(s).ok());
    let given: Option<[u8; 16]> = given.and_then(|s| s.try_into().ok());
    let given = given.filter(|_| part("algorithm") == Some("MD5"));
    let given = given.ok_or_else(refused)?;
    let expected = Md5::new().chain_update(body).chain_update(second_key);
    let same = CtOutput::<Md5>::new(expected.finalize()) == CtOutput::new(given.into());
    same.then_some(()).ok_or_else(refused)
}

pub async fn receive(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    currency: &str,
    signature: &str,
    raw: &[u8],
) -> Result<bool, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let connection = Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let connection = connection.filter(|c| c.takes(currency));
    let connection = connection.ok_or(Error::NotFound)?;
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(refused());
    }
    verify(signature, raw, connection.second_key(currency)?)?;
    let body: Value = serde_json::from_slice(raw).map_err(|_| Error::Validation {
        code: "invalid_event",
        detail: "the message is not JSON".into(),
    })?;
    let Some(news) = News::of(&body) else {
        return Ok(false);
    };
    if !is_ours(db, tenant, &news, currency).await? {
        return Ok(false);
    }
    let News {
        payment,
        refund,
        status,
    } = news;
    let (about, kind, payload) = match refund {
        Some(refund) => (
            format!("{payment}:{refund}"),
            "refund",
            json!({ "orderId": payment, "extRefundId": refund }),
        ),
        None => (payment.to_owned(), "order", json!({ "orderId": payment })),
    };
    let message = Message {
        id: format!("{tenant}:{currency}:{about}:{status}"),
        kind: format!("{kind}.{status}"),
        account: Some(format!("{tenant}:{currency}")),
        livemode: payments.payu.as_ref().is_some_and(super::PayU::livemode),
        payload,
    };
    store(db, ProviderKind::Payu, message).await
}

struct News<'a> {
    payment: &'a str,
    refund: Option<Uuid>,
    status: &'a str,
}

impl<'a> News<'a> {
    fn of(body: &'a Value) -> Option<Self> {
        if let Some(refund) = body.get("refund") {
            return Some(Self {
                payment: text(body, "orderId")?,
                refund: Some(text(refund, "extRefundId")?.parse().ok()?),
                status: text(refund, "status").filter(|s| ["FINALIZED", "CANCELED"].contains(s))?,
            });
        }
        let order = &body["order"];
        Some(Self {
            payment: text(order, "orderId")?,
            refund: None,
            status: text(order, "status").filter(|s| STATUSES.contains(s))?,
        })
    }
}

async fn is_ours(
    db: &sqlx::PgPool,
    tenant: Uuid,
    news: &News<'_>,
    currency: &str,
) -> Result<bool, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let ours = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM payment_attempts a
             WHERE method = 'payu' AND provider_ref = $1 AND currency = $2
               AND ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM refunds r
                   WHERE r.id = $3 AND r.attempt_id = a.id))) AS "ours!""#,
        news.payment,
        currency,
        news.refund
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ours)
}

pub(crate) fn tenant_of(account: &str) -> Option<Uuid> {
    account.split_once(':')?.0.parse().ok()
}

pub(crate) async fn confirmed(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    mut message: Message,
) -> Result<Message, Error> {
    let gone = || Error::Unavailable("PayU: the account of this message is gone".into());
    let account = message.account.as_deref().unwrap_or_default();
    let currency = account.split_once(':').map_or("", |(_, currency)| currency);
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let connection = Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let connection = connection.ok_or_else(gone)?;
    let id = text(&message.payload, "orderId").unwrap_or_default();
    if let Some(refund) = refund_of(&message.payload) {
        let found = connection.read_refund(id, currency, refund).await?;
        let ended = found.filter(|r| refund_status(r) != RefundStatus::Pending);
        let ended = ended.ok_or_else(|| Error::Conflict {
            code: "refund_pending",
            detail: "PayU does not show the end of the refund yet".into(),
        })?;
        message.payload["refund"] = ended;
        return Ok(message);
    }
    let order = connection.read_and_receive(id, currency).await?;
    if message.kind == "order.COMPLETED" && is_open(&order) {
        return Err(Error::Conflict {
            code: "payment_pending",
            detail: "PayU does not show the payment yet".into(),
        });
    }
    message.payload = order;
    Ok(message)
}

fn refund_of(payload: &Value) -> Option<Uuid> {
    text(payload, "extRefundId")?.parse().ok()
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    if let Some(refund_id) = refund_of(&message.payload) {
        let refund = &message.payload["refund"];
        let amount = text(refund, "amount").and_then(|a| a.parse().ok());
        let report = RefundReport {
            refund_id: Some(refund_id),
            reference: text(refund, "refundId").unwrap_or_default(),
            payment: text(&message.payload, "orderId").unwrap_or_default(),
            amount_minor: amount.unwrap_or_default(),
            currency: text(refund, "currencyCode").unwrap_or_default(),
            status: refund_status(refund),
            made_at: None,
        };
        return refund_reported(tx, ProviderKind::Payu, report).await;
    }
    let order = &message.payload;
    let outcome = match text(order, "status") {
        Some("COMPLETED") => Outcome::Succeeded,
        Some("CANCELED") => Outcome::Failed,
        other => return Ok(Processed::Ignored(format!("order is {other:?}"))),
    };
    let ours = text(order, "extOrderId").and_then(|id| id.split_once('-'));
    let ours = ours.and_then(|(attempt, _)| attempt.parse().ok());
    let amount = text(order, "totalAmount").and_then(|a| a.parse().ok());
    let (Some(attempt_id), Some(amount_minor)) = (ours, amount) else {
        return Ok(Processed::Rejected("not an order of ours".into()));
    };
    let report = PaymentReport {
        kind: &message.kind,
        attempt_id,
        payment: text(order, "orderId").unwrap_or_default(),
        amount: Amount::Told {
            minor: amount_minor,
            currency: text(order, "currencyCode").unwrap_or_default(),
        },
        outcome,
    };
    let payment = report.payment;
    let processed = payment_reported(tx, ProviderKind::Payu, report).await?;
    is_final(tx, ProviderKind::Payu, payment).await?;
    Ok(processed)
}
