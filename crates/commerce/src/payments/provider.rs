use std::net::IpAddr;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::events::{Message, Processed};
use super::{MethodKind, Payments, RefundStatus, besteron, gopay, paypal, payu, stripe, tatrapay};
use crate::money::Currency;
use crate::storefront::messages;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Stripe,
    Payu,
    Tatrapay,
    Paypal,
    Besteron,
    Gopay,
}

pub(crate) enum Connection {
    Stripe(stripe::Connection),
    Payu(payu::connection::Connection),
    Tatrapay(tatrapay::connection::Connection),
    Paypal(paypal::connection::Connection),
    Besteron(besteron::connection::Connection),
    Gopay(gopay::connection::Connection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EndedBy {
    Deadline,
    Person,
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
    pub order_number: String,
    pub email: String,
    pub locale: String,
    pub checkout_origin: String,
    pub return_url: String,
    pub customer_ip: Option<IpAddr>,
    pub expires_at: Option<DateTime<Utc>>,
}

pub(crate) enum Cancel {
    Cancelled,
    RanOut,
    TooLate,
    AlreadyPaid { success: Message },
}

pub(crate) struct Payout {
    pub reference: String,
    pub status: RefundStatus,
}

pub(crate) struct Repay {
    pub payment: String,
    /// The ID of the money itself where the provider gives it one (PayPal).
    pub capture: Option<String>,
    pub currency: String,
    pub refund_id: Uuid,
    pub amount_minor: i64,
    pub order_number: i64,
    pub recorded_at: DateTime<Utc>,
}

pub(crate) enum Sent {
    Accepted(Payout),
    Refused(String),
    NoBalance,
    /// Refused for a reason staff can act on, by the code of its words.
    No(&'static str),
    /// Only a look into the provider's own pages tells whether the refund was made.
    LookThere,
    /// Sent a moment ago without an answer; a repeat could pay twice.
    JustAsked,
}

impl MethodKind {
    /// `None`: the shop moves the money itself, so a refund is done when it is recorded.
    pub fn provider(self) -> Option<ProviderKind> {
        match self {
            Self::Stripe => Some(ProviderKind::Stripe),
            Self::Payu => Some(ProviderKind::Payu),
            Self::Tatrapay => Some(ProviderKind::Tatrapay),
            Self::Paypal => Some(ProviderKind::Paypal),
            Self::Besteron => Some(ProviderKind::Besteron),
            Self::Gopay => Some(ProviderKind::Gopay),
            Self::BankTransfer | Self::Cod | Self::Fake => None,
        }
    }

    pub(crate) async fn ways(
        self,
        tx: &mut TenantTx,
        currency: Currency,
        locale: &str,
    ) -> Result<Vec<String>, Error> {
        Ok(match self.provider() {
            Some(ProviderKind::Stripe) => stripe::account(tx)
                .await?
                .map_or_else(Vec::new, |a| a.ways(currency))
                .into_iter()
                .map(|way| messages::text(locale, &super::name_key(self, Some(way))).to_owned())
                .collect(),
            Some(ProviderKind::Tatrapay) => tatrapay::connection::banks(tx).await?,
            Some(ProviderKind::Besteron) => {
                besteron::connection::ways(tx, currency, locale).await?
            }
            Some(ProviderKind::Payu | ProviderKind::Paypal | ProviderKind::Gopay) | None => {
                Vec::new()
            }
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
            Self::Tatrapay | Self::Besteron | Self::BankTransfer | Self::Cod | Self::Fake
                if iban.is_some() =>
            {
                "bank"
            }
            Self::Payu
            | Self::Tatrapay
            | Self::Paypal
            | Self::Besteron
            | Self::Gopay
            | Self::BankTransfer
            | Self::Cod
            | Self::Fake => "other",
        }
    }
}

impl ProviderKind {
    pub const ALL: [Self; 6] = [
        Self::Stripe,
        Self::Payu,
        Self::Tatrapay,
        Self::Paypal,
        Self::Besteron,
        Self::Gopay,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stripe => "stripe",
            Self::Payu => "payu",
            Self::Tatrapay => "tatrapay",
            Self::Paypal => "paypal",
            Self::Besteron => "besteron",
            Self::Gopay => "gopay",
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
            Self::Tatrapay => "TatraPay",
            Self::Paypal => "PayPal",
            Self::Besteron => "Besteron",
            Self::Gopay => "GoPay",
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
            Self::Tatrapay => tatrapay::connection::Connection::open(tx, payments)
                .await?
                .map(Connection::Tatrapay),
            Self::Paypal => paypal::connection::Connection::open(tx, payments)
                .await?
                .map(Connection::Paypal),
            Self::Besteron => besteron::connection::Connection::open(tx, payments)
                .await?
                .map(Connection::Besteron),
            Self::Gopay => gopay::connection::Connection::open(tx, payments)
                .await?
                .map(Connection::Gopay),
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
            Self::Tatrapay | Self::Paypal | Self::Besteron | Self::Gopay => {
                Ok(account.parse().ok())
            }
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
            Self::Stripe | Self::Tatrapay | Self::Paypal | Self::Besteron | Self::Gopay => {
                Ok(message)
            }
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
            Self::Tatrapay => tatrapay::questions::apply(tx, message).await,
            Self::Paypal => paypal::settle::apply(tx, message).await,
            Self::Besteron => besteron::connection::apply(tx, message).await,
            Self::Gopay => gopay::connection::apply(tx, message).await,
        }
    }
}

impl Connection {
    pub async fn cancel(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        payment: &str,
        currency: &str,
        by: EndedBy,
    ) -> Result<Cancel, Error> {
        match self {
            Self::Stripe(c) => c.cancel(payment).await,
            Self::Payu(c) => c.cancel(payment, currency).await,
            Self::Tatrapay(c) => c.cancel(db, tenant, payment).await,
            Self::Paypal(c) => paypal::settle::cancel(db, c, tenant, payment).await,
            Self::Besteron(c) => c.cancel(db, tenant, payment).await,
            Self::Gopay(c) => c.cancel(db, tenant, payment, by).await,
        }
    }

    pub async fn refund(&self, db: &sqlx::PgPool, tenant: Uuid, r: &Repay) -> Result<Sent, Error> {
        match self {
            Self::Stripe(c) => c.refund(&r.payment, r.refund_id, r.amount_minor).await,
            Self::Payu(c) => c.refund(r).await,
            Self::Tatrapay(_) => Ok(Sent::Refused(
                "TatraPay returns no money: send it from your bank".into(),
            )),
            Self::Paypal(c) => c.refund(r).await,
            Self::Besteron(_) => Ok(Sent::Refused(
                "refunds through Besteron are made by hand".into(),
            )),
            Self::Gopay(c) => c.refund(db, tenant, r).await,
        }
    }

    pub async fn find_refund(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        r: &Repay,
    ) -> Result<Option<Sent>, Error> {
        let found = match self {
            Self::Stripe(c) => c.find_refund(&r.payment, r.refund_id).await?,
            Self::Payu(c) => c.find_refund(&r.payment, &r.currency, r.refund_id).await?,
            Self::Tatrapay(_) | Self::Besteron(_) => None,
            Self::Paypal(c) => return c.find_refund(db, tenant, r).await,
            Self::Gopay(c) => return c.find_refund(db, tenant, r).await,
        };
        Ok(found.map(Sent::Accepted))
    }
}
