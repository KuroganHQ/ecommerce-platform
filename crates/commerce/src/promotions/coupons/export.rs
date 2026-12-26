use chrono::Utc;
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Coupon, CouponFilter, count, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, moment, words, yes_no,
};
use crate::money::{Currency, Locale};
use crate::portability::product_file::guard;
use crate::pricing::cart::CouponDiscount;
use crate::promotions::{DiscountKind, DiscountState, percent};

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CouponExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: CouponFilter,
}

const FILE: Words = words("kupony", "kupony", "coupons");

fn state(coupon: &Coupon) -> DiscountState {
    let used_up = coupon
        .usage_limit
        .is_some_and(|limit| coupon.used_count >= limit);
    DiscountState::of(coupon.starts_at, coupon.ends_at, used_up, Utc::now())
}

fn kind(coupon: &Coupon) -> DiscountKind {
    match coupon.discount {
        CouponDiscount::Percent { .. } => DiscountKind::Percent,
        CouponDiscount::Fixed { .. } => DiscountKind::Fixed,
        CouponDiscount::FreeShipping => DiscountKind::FreeShipping,
    }
}

fn number(value: Option<i32>) -> String {
    value.map(|n| n.to_string()).unwrap_or_default()
}

const COLUMNS: &[Column<Coupon>] = &[
    (words("Kód", "Kód", "Code"), Value(|c| guard(&c.code))),
    (
        words("Stav", "Stav", "Status"),
        Word(|c| Ok(state(c).words())),
    ),
    (
        words("Druh slevy", "Druh zľavy", "Kind of discount"),
        Word(|c| Ok(kind(c).words())),
    ),
    (
        words("Sleva v %", "Zľava v %", "Discount in %"),
        Value(|c| match c.discount {
            CouponDiscount::Percent { basis_points } => percent(basis_points),
            _ => String::new(),
        }),
    ),
    (
        words("Sleva částkou", "Zľava sumou", "Discount amount"),
        Value(|c| match c.discount {
            CouponDiscount::Fixed { amount_minor } => FORMAT.amount(amount_minor),
            _ => String::new(),
        }),
    ),
    (
        words("Nákup nejméně za", "Nákup najmenej za", "Smallest order"),
        Value(|c| {
            let least = c.min_subtotal_minor;
            least.map(|m| FORMAT.amount(m)).unwrap_or_default()
        }),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|c| {
            c.currency
                .map(Currency::code)
                .unwrap_or_default()
                .to_owned()
        }),
    ),
    (
        words("Platí od", "Platí od", "Starts"),
        Value(|c| moment(c.starts_at)),
    ),
    (
        words("Platí do", "Platí do", "Ends"),
        Value(|c| moment(c.ends_at)),
    ),
    (
        words("Použito", "Použité", "Used"),
        Value(|c| c.used_count.to_string()),
    ),
    (
        words("Nejvýše použití", "Najviac použití", "Most uses"),
        Value(|c| number(c.usage_limit)),
    ),
    (
        words(
            "Nejvýše použití na zákazníka",
            "Najviac použití na zákazníka",
            "Most uses for one customer",
        ),
        Value(|c| number(c.per_customer_limit)),
    ),
    (
        words(
            "Pro všechny zákazníky",
            "Pre všetkých zákazníkov",
            "For all customers",
        ),
        Word(|c| Ok(yes_no(c.published))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &CouponExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|row| row.id);
        for row in &batch {
            sheet.push(row)?;
        }
        if batch.len() < BATCH {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "coupon.exported",
        "coupon",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}
