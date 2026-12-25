use std::net::IpAddr;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::events::{Message, Processed};
use super::{MethodKind, Payments, RefundStatus, payu, stripe};
use crate::money::Currency;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Stripe,
    Payu,
}

pub(crate) enum Connection {
    Stripe(stripe::Connection),
    Payu(payu::connection::Connection),
}

#[derive(Debug, Clone)]
pub struct Start {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub attempt_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub description: String,
    pub platform_fee_bps: i32,
    pub return_url: String,
    pub customer_ip: Option<IpAddr>,
    pub expires_at: Option<DateTime<Utc>>,
}

pub(crate) enum Cancel {
    Cancelled,
    TooLate,
    AlreadyPaid { success: Message },
}

pub(crate) struct Payout {
    pub reference: String,
    pub status: RefundStatus,
}

pub(crate) struct Repay {
    pub payment: String,
    pub currency: String,
    pub refund_id: Uuid,
    pub amount_minor: i64,
    pub order_number: i64,
}

pub(crate) enum Sent {
    Accepted(Payout),
    Refused(String),
    NoBalance,
}

impl MethodKind {
    /// `None`: the shop moves the money itself, so a refund is done when it is recorded.
    pub fn provider(self) -> Option<ProviderKind> {
        match self {
            Self::Stripe => Some(ProviderKind::Stripe),
            Self::Payu => Some(ProviderKind::Payu),
            Self::BankTransfer | Self::Cod | Self::Fake => None,
        }
    }

    pub(crate) async fn ways(
        self,
        tx: &mut TenantTx,
        currency: Currency,
    ) -> Result<Vec<&'static str>, Error> {
        Ok(match self.provider() {
            Some(ProviderKind::Stripe) => stripe::account(tx)
                .await?
                .map_or_else(Vec::new, |a| a.ways(currency)),
            Some(ProviderKind::Payu) | None => Vec::new(),
        })
    }
}

impl MethodKind {
    pub(crate) fn refunded_to(self, iban: Option<&str>, paid_with: Option<&str>) -> &'static str {
        match self {
            Self::Stripe => match paid_with {
                Some("blik" | "p24") => "account",
                Some("card" | "apple_pay" | "google_pay") => "card",
                _ => "other",
            },
            Self::BankTransfer | Self::Cod | Self::Fake if iban.is_some() => "bank",
            Self::Payu | Self::BankTransfer | Self::Cod | Self::Fake => "other",
        }
    }
}

impl ProviderKind {
    pub const ALL: [Self; 2] = [Self::Stripe, Self::Payu];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stripe => "stripe",
            Self::Payu => "payu",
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
            Self::Payu => "PayU",
        }
    }

    pub(crate) async fn connect(
        self,
        tx: &mut TenantTx,
        payments: &Payments,
    ) -> Result<Option<Connection>, Error> {
        Ok(match self {
            Self::Stripe => stripe::Connection::open(tx, payments)
                .await?
                .map(Connection::Stripe),
            Self::Payu => payu::connection::Connection::open(tx, payments)
                .await?
                .map(Connection::Payu),
        })
    }

    pub(crate) async fn tenant_of(
        self,
        db: &sqlx::PgPool,
        account: &str,
    ) -> Result<Option<Uuid>, Error> {
        match self {
            Self::Stripe => stripe::tenant_of(db, account).await,
            Self::Payu => Ok(payu::events::tenant_of(account)),
        }
    }

    pub(crate) async fn confirmed(
        self,
        db: &sqlx::PgPool,
        payments: &Payments,
        tenant: Uuid,
        message: Message,
    ) -> Result<Message, Error> {
        match self {
            Self::Stripe => Ok(message),
            Self::Payu => payu::events::confirmed(db, payments, tenant, message).await,
        }
    }

    pub(crate) async fn apply(
        self,
        tx: &mut TenantTx,
        message: &Message,
    ) -> Result<Processed, Error> {
        match self {
            Self::Stripe => stripe::apply(tx, message).await,
            Self::Payu => payu::events::apply(tx, message).await,
        }
    }
}

impl Connection {
    pub async fn cancel(&self, payment: &str, currency: &str) -> Result<Cancel, Error> {
        match self {
            Self::Stripe(c) => c.cancel(payment).await,
            Self::Payu(c) => c.cancel(payment, currency).await,
        }
    }

    pub async fn refund(&self, r: &Repay) -> Result<Sent, Error> {
        match self {
            Self::Stripe(c) => c.refund(&r.payment, r.refund_id, r.amount_minor).await,
            Self::Payu(c) => c.refund(r).await,
        }
    }

    pub async fn find_refund(&self, r: &Repay) -> Result<Option<Payout>, Error> {
        match self {
            Self::Stripe(c) => c.find_refund(&r.payment, r.refund_id).await,
            Self::Payu(c) => c.find_refund(&r.payment, &r.currency, r.refund_id).await,
        }
    }
}
