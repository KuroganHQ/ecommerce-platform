use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::account::{StripeAccount, account};
use super::client::{IntentRequest, PaymentIntent, Stripe, application_fee};
use crate::payments::provider::{Cancel, Payout, Sent, Start};
use crate::payments::{Intent, NextAction, Payments, RefundStatus, unavailable};

pub(crate) struct Connection {
    client: Stripe,
    account: StripeAccount,
}

impl Connection {
    pub async fn open(tx: &mut TenantTx, payments: &Payments) -> Result<Option<Self>, Error> {
        let Some(client) = payments.stripe.clone() else {
            return Ok(None);
        };
        let account = account(tx).await?;
        Ok(account.map(|account| Self { client, account }))
    }

    pub fn ready(&self) -> bool {
        self.account.ready && self.account.livemode == self.client.livemode()
    }

    pub async fn start(&self, a: &Start, stored_reference: Option<&str>) -> Result<Intent, Error> {
        if !self.ready() {
            return Err(unavailable());
        }
        let (s, account) = (&self.client, &self.account.account_id);
        // A stored intent is reused (the idempotency key expires after 24 h).
        let pi = match stored_reference {
            Some(id) if s.simulator() => PaymentIntent {
                id: id.to_owned(),
                client_secret: None,
                status: None,
            },
            Some(id) => s.retrieve_intent(account, id).await?,
            None => {
                s.create_intent(
                    account,
                    &IntentRequest {
                        tenant_id: a.tenant_id,
                        order_id: a.order_id,
                        attempt_id: a.attempt_id,
                        amount_minor: a.amount_minor,
                        currency: a.currency.clone(),
                        application_fee_minor: application_fee(a.amount_minor, a.platform_fee_bps),
                        description: a.description.clone(),
                    },
                )
                .await?
            }
        };
        if pi.customer_is_done() {
            return Ok(Intent {
                provider_ref: pi.id,
                action: NextAction::None,
            });
        }
        let action = match (s.simulator(), s.publishable_key(), pi.client_secret) {
            (true, _, _) => NextAction::StripeSimulator,
            (false, Some(pk), Some(secret)) => NextAction::Stripe {
                publishable_key: pk.to_owned(),
                account_id: account.clone(),
                client_secret: secret,
            },
            _ => return Err(Error::Unavailable("stripe: no client secret".into())),
        };
        Ok(Intent {
            provider_ref: pi.id,
            action,
        })
    }

    pub async fn cancel(&self, intent: &str) -> Result<Cancel, Error> {
        let account = &self.account.account_id;
        self.client.cancel_intent(account, intent).await
    }

    pub async fn refund(&self, intent: &str, id: Uuid, amount_minor: i64) -> Result<Sent, Error> {
        let account = &self.account.account_id;
        match self.client.refund(account, intent, amount_minor, id).await {
            Ok(refund) => Ok(Sent::Accepted(payout(refund))),
            Err(Error::Conflict { detail, .. }) => Ok(Sent::Refused(detail)),
            Err(unknown) => Err(unknown),
        }
    }

    pub async fn find_refund(&self, intent: &str, id: Uuid) -> Result<Option<Payout>, Error> {
        let account = &self.account.account_id;
        let found = self.client.find_refund(account, intent, id).await?;
        Ok(found.map(payout))
    }
}

fn payout((reference, status): (String, String)) -> Payout {
    Payout {
        reference,
        status: refund_status(&status),
    }
}

/// Stripe's refund states.
pub(super) fn refund_status(s: &str) -> RefundStatus {
    match s {
        "succeeded" => RefundStatus::Succeeded,
        "failed" | "canceled" => RefundStatus::Failed,
        _ => RefundStatus::Pending,
    }
}

pub async fn not_ready(
    tx: &mut TenantTx,
    payments: &Payments,
) -> Result<Option<&'static str>, Error> {
    let connection = Connection::open(tx, payments).await?;
    let ready = connection.is_some_and(|c| c.ready());
    Ok((!ready).then_some("stripe_onboarding"))
}
