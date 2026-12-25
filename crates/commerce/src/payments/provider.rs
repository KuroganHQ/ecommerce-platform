//! What a payment provider has to do for an order. A provider is one variant and one folder; the
//! compiler asks for every answer below. No call here takes a transaction, and every `Err` means
//! that the outcome is unknown: a refusal is an answer of its own.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::events::{Message, Processed};
use super::{Intent, MethodKind, Payments, RefundStatus, stripe};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Stripe,
}

/// A provider with the shop's present account.
pub(crate) enum Connection {
    Stripe(stripe::Connection),
}

/// One attempt to be paid. Starting it again gives the same payment.
#[derive(Debug, Clone)]
pub struct Start {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub attempt_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub description: String,
    pub platform_fee_bps: i32,
    /// Relative path on the checkout origin to come back to (the order page).
    pub return_path: String,
    pub expires_at: Option<DateTime<Utc>>,
}

pub(crate) enum Cancel {
    /// Nobody can pay it any more.
    Cancelled,
    /// The customer is paying or has paid.
    TooLate,
}

pub(crate) struct Payout {
    pub reference: String,
    pub status: RefundStatus,
}

pub(crate) enum Sent {
    Accepted(Payout),
    /// Surely not made, with the provider's reason.
    Refused(String),
}

impl MethodKind {
    /// `None`: the shop moves the money itself, so a refund is done when it is recorded.
    pub fn provider(self) -> Option<ProviderKind> {
        match self {
            Self::Stripe => Some(ProviderKind::Stripe),
            Self::BankTransfer | Self::Cod | Self::Fake => None,
        }
    }
}

impl MethodKind {
    /// Where refunded money arrives, in the words of the e-mails.
    pub(crate) fn refunded_to(self, iban: Option<&str>) -> &'static str {
        match self {
            Self::Stripe => "card",
            Self::BankTransfer | Self::Cod | Self::Fake if iban.is_some() => "bank",
            Self::BankTransfer | Self::Cod | Self::Fake => "other",
        }
    }
}

impl ProviderKind {
    pub const ALL: [Self; 1] = [Self::Stripe];

    /// Stored with refunds, events and activity.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stripe => "stripe",
        }
    }

    pub(crate) fn parse(s: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str() == s)
            .ok_or_else(|| Error::Internal(format!("unknown payment provider {s}")))
    }

    pub(crate) fn methods(self) -> Vec<String> {
        let own = MethodKind::ALL.into_iter();
        let own = own.filter(|m| m.provider() == Some(self));
        own.map(|m| m.as_str().to_owned()).collect()
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Stripe => "Stripe",
        }
    }

    /// `None` without a key in this installation or without an account of the shop.
    pub(crate) async fn connect(
        self,
        tx: &mut TenantTx,
        payments: &Payments,
    ) -> Result<Option<Connection>, Error> {
        Ok(match self {
            Self::Stripe => stripe::Connection::open(tx, payments)
                .await?
                .map(Connection::Stripe),
        })
    }

    /// The shop a message belongs to, by the account it names.
    pub(crate) async fn tenant_of(
        self,
        db: &sqlx::PgPool,
        account: &str,
    ) -> Result<Option<Uuid>, Error> {
        match self {
            Self::Stripe => stripe::tenant_of(db, account).await,
        }
    }

    pub(crate) async fn apply(
        self,
        tx: &mut TenantTx,
        message: &Message,
    ) -> Result<Processed, Error> {
        match self {
            Self::Stripe => stripe::apply(tx, message).await,
        }
    }

    /// Why new payments cannot be taken now.
    pub(crate) async fn not_ready(
        self,
        tx: &mut TenantTx,
        payments: &Payments,
    ) -> Result<Option<&'static str>, Error> {
        let ready = match self.connect(tx, payments).await? {
            Some(Connection::Stripe(c)) => c.ready(),
            None => false,
        };
        Ok((!ready).then_some(match self {
            Self::Stripe => "stripe_onboarding",
        }))
    }
}

impl Connection {
    /// `known` is the reference an earlier start of the attempt stored.
    pub async fn start(&self, attempt: &Start, known: Option<&str>) -> Result<Intent, Error> {
        match self {
            Self::Stripe(c) => c.start(attempt, known).await,
        }
    }

    pub async fn cancel(&self, payment: &str) -> Result<Cancel, Error> {
        match self {
            Self::Stripe(c) => c.cancel(payment).await,
        }
    }

    pub async fn refund(
        &self,
        payment: &str,
        refund_id: Uuid,
        amount_minor: i64,
    ) -> Result<Sent, Error> {
        match self {
            Self::Stripe(c) => c.refund(payment, refund_id, amount_minor).await,
        }
    }

    /// `None`: the provider surely never got this refund.
    pub async fn find_refund(
        &self,
        payment: &str,
        refund_id: Uuid,
    ) -> Result<Option<Payout>, Error> {
        match self {
            Self::Stripe(c) => c.find_refund(payment, refund_id).await,
        }
    }
}
