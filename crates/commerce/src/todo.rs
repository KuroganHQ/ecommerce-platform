use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;

use crate::orders::{self, OrderFilter};
use crate::payments::bank;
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
    /// Reviews waiting for moderation. The list: `GET /admin/v1/reviews?status=pending`.
    pub reviews: i64,
    /// When the oldest waiting review was written.
    pub oldest_review_at: Option<DateTime<Utc>>,
    /// The shop has no product or no order yet.
    pub new_shop: bool,
}

pub async fn todo(tx: &mut TenantTx) -> Result<Todo, Error> {
    let to_ship = OrderFilter {
        to_ship: true,
        ..OrderFilter::default()
    };
    let (orders_to_ship, oldest_order_at) = orders::count(tx, &to_ship).await?;
    let to_decide = orders::undecided_exceptions(tx).await?;
    let open_transactions = bank::count_open(tx).await?;
    let returns = withdrawals::open_returns(tx, None).await?;
    let (reviews, oldest_review_at) = reviews::count_pending(tx).await?;
    let new_shop = sqlx::query_scalar!(
        r#"SELECT NOT (EXISTS (SELECT FROM products) AND EXISTS (SELECT FROM orders))
               AS "new_shop!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(Todo {
        orders_to_ship,
        oldest_order_at,
        payment_exceptions: open_transactions + to_decide,
        withdrawals: returns.len() as i64,
        next_refund_due_at: returns.iter().filter_map(|r| r.refund_due_at).min(),
        reviews,
        oldest_review_at,
        new_shop,
    })
}
