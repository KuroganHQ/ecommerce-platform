use chrono::{DateTime, Utc};
use platform::Error;
use platform::config::DomainConfig;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;

use crate::catalog::products::{self, ProductFilter, ProductStatus};
use crate::first_steps::{FirstStep, first_steps};
use crate::inventory::StockFilter;
use crate::orders::{self, OrderFilter};
use crate::payments::{Payments, bank};
use crate::storefront::PublicUrls;
use crate::{reviews, withdrawals};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Todo {
    /// Orders staff still have to send or hand over: status `confirmed` (paid, or cash on delivery) or
    /// `processing`, and not fully refunded. The list: `GET /admin/v1/orders?to_ship=true`.
    pub orders_to_ship: i64,
    /// When the oldest order to ship was placed.
    pub oldest_order_at: Option<DateTime<Utc>>,
    /// Bank transactions waiting for a person plus orders with money somebody still has to send
    /// back. The list `GET /admin/v1/payment-exceptions` also has those only waiting for the card
    /// processor or to be closed.
    pub payment_exceptions: i64,
    /// Withdrawals still to refund. The list: `GET /admin/v1/withdrawals?open=true`.
    pub withdrawals: i64,
    /// The soonest refund deadline of those withdrawals money is still owed for.
    pub next_refund_due_at: Option<DateTime<Utc>>,
    /// Active products with a variant that runs low or is sold out and may not be sold when nothing
    /// is available. The list: `GET /admin/v1/products?status=active&stock=low&allow_backorder=false`.
    pub products_to_restock: i64,
    /// Reviews waiting for moderation. The list: `GET /admin/v1/reviews?status=pending`.
    pub reviews: i64,
    /// When the oldest waiting review was written.
    pub oldest_review_at: Option<DateTime<Utc>>,
    /// What the shop still needs before its first order, in the order to do it. Empty once it has a
    /// real order, whatever became of it: one placed with cash on delivery or a bank transfer, or one
    /// paid online while the provider moved real money.
    pub first_steps: Vec<FirstStep>,
}

pub async fn todo(
    tx: &mut TenantTx,
    payments: &Payments,
    domains: &DomainConfig,
    urls: &PublicUrls,
) -> Result<Todo, Error> {
    let to_ship = OrderFilter {
        to_ship: true,
        ..OrderFilter::default()
    };
    let (orders_to_ship, oldest_order_at) = orders::count(tx, &to_ship).await?;
    let to_decide = orders::undecided_exceptions(tx).await?;
    let open_transactions = bank::count_open(tx).await?;
    let returns = withdrawals::open_returns(tx, None).await?;
    let to_restock = ProductFilter {
        status: vec![ProductStatus::Active],
        stock: vec![StockFilter::Low],
        allow_backorder: Some(false),
        ..ProductFilter::default()
    };
    let products_to_restock = products::count(tx, &to_restock).await?;
    let (reviews, oldest_review_at) = reviews::count_pending(tx).await?;
    Ok(Todo {
        orders_to_ship,
        oldest_order_at,
        payment_exceptions: open_transactions + to_decide,
        withdrawals: returns.len() as i64,
        next_refund_due_at: returns.iter().filter_map(|r| r.refund_due_at).min(),
        products_to_restock,
        reviews,
        oldest_review_at,
        first_steps: first_steps(tx, payments, domains, urls).await?,
    })
}
