//! Archived (imported historical) orders: read-only for staff (A28).

pub mod export;

use chrono::{DateTime, NaiveDate, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::list_filter::{check_amounts, check_text, days, page, page_size};
use crate::marketing::subscribers::like_pattern;
use crate::money::Currency;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ArchivedOrder {
    pub id: Uuid,
    /// The old shop's order number.
    pub number: String,
    pub placed_at: DateTime<Utc>,
    pub email: String,
    pub customer_id: Option<Uuid>,
    pub name: Option<String>,
    pub phone: Option<String>,
    pub currency: String,
    pub total_minor: i64,
    /// The old shop's status, as imported.
    pub status_label: Option<String>,
    /// `{name, company, street, city, postal_code, country}`
    #[schema(value_type = Option<Object>)]
    pub address: Option<Value>,
    /// `[{sku, name, quantity, unit_price_minor}]`
    #[schema(value_type = Vec<Object>)]
    pub lines: Value,
    /// Of an order that came with a move: `{number, shipping: {name, amount_minor}, payment,
    /// discount_minor, tax_minor, refunds: [{at, amount_minor, reason}], billing, delivery,
    /// note}`. `number` is the one the customer knows when `number` here was taken.
    #[schema(value_type = Option<Object>)]
    pub details: Option<Value>,
    pub import_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Which archived orders to list or export.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct ArchivedOrderFilter {
    /// Exact order number, or part of the email address or the name (case-insensitive), at most
    /// 100 characters.
    pub q: Option<String>,
    /// The first day the order was placed on, in Czech/Slovak time.
    pub placed_from: Option<NaiveDate>,
    /// The last day the order was placed on (included), in Czech/Slovak time.
    pub placed_to: Option<NaiveDate>,
    pub currency: Option<Currency>,
    /// The smallest total in minor units of `currency`, which it requires.
    pub total_min: Option<i64>,
    /// The largest total (included) in minor units of `currency`, which it requires.
    pub total_max: Option<i64>,
}

impl ArchivedOrderFilter {
    fn check(&self) -> Result<(), Error> {
        check_text(self.q.as_deref())?;
        check_amounts(self.currency, self.total_min, self.total_max)
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ArchivedOrderPage {
    pub items: Vec<ArchivedOrder>,
    pub next_cursor: Option<Uuid>,
    /// Matching orders in total (all pages).
    pub total: i64,
}

macro_rules! matching_archived {
    ($row:ty, $select:literal, $filter:expr, $tail:literal $(, $arg:expr)*) => {{
        let filter: &ArchivedOrderFilter = $filter;
        let (placed_from, placed_before) = days(filter.placed_from, filter.placed_to);
        let number = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
        sqlx::query_as!(
            $row,
            $select
                + " FROM archived_orders a
             WHERE ($1::text IS NULL OR a.number = $1 OR a.details->>'number' = $1
                    OR a.email LIKE $2 OR lower(a.name) LIKE $2)
               AND ($3::timestamptz IS NULL OR a.placed_at >= $3)
               AND ($4::timestamptz IS NULL OR a.placed_at < $4)
               AND ($5::text IS NULL OR a.currency = $5)
               AND ($6::bigint IS NULL OR a.total_minor >= $6)
               AND ($7::bigint IS NULL OR a.total_minor <= $7) "
                + $tail,
            number,
            like_pattern(number),
            placed_from,
            placed_before,
            filter.currency.map(Currency::code),
            filter.total_min,
            filter.total_max
            $(, $arg)*
        )
    }};
}

struct Matching {
    n: i64,
}

async fn count(tx: &mut TenantTx, filter: &ArchivedOrderFilter) -> Result<i64, Error> {
    let counted = matching_archived!(Matching, "SELECT count(*) AS \"n!\"", filter, "");
    Ok(counted.fetch_one(&mut **tx).await?.n)
}

async fn rows(
    tx: &mut TenantTx,
    filter: &ArchivedOrderFilter,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ArchivedOrder>, Error> {
    let rows = matching_archived!(
        ArchivedOrder,
        "SELECT id, number, placed_at, email, customer_id, name, phone, currency, total_minor,
                status_label, address, lines, details, import_id, created_at, updated_at",
        filter,
        "AND ($8::uuid IS NULL OR (a.placed_at, a.id) <
              (SELECT c.placed_at, c.id FROM archived_orders c WHERE c.id = $8))
         ORDER BY a.placed_at DESC, a.id DESC LIMIT $9",
        cursor,
        limit
    );
    Ok(rows.fetch_all(&mut **tx).await?)
}

/// Newest (by placement) first.
pub async fn list(
    tx: &mut TenantTx,
    filter: &ArchivedOrderFilter,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<ArchivedOrderPage, Error> {
    let limit = page_size(limit)?;
    filter.check()?;
    let found = rows(tx, filter, cursor, limit + 1).await?;
    let (items, next_cursor) = page(found, limit, |o| o.id);
    Ok(ArchivedOrderPage {
        items,
        next_cursor,
        total: count(tx, filter).await?,
    })
}
