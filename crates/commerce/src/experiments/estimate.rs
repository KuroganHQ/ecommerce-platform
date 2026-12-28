use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;

use crate::content::legal;

use super::stats::{MAX_DAYS, MIN_MATURE_DAYS, RULE, WINDOW_DAYS};

const LOOKBACK_DAYS: i64 = 56;
const MIN_LOOKBACK_DAYS: i64 = 14;

/// How long a new experiment would take to its first possible result, from the shop's own
/// purchases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = ExperimentEstimate)]
pub struct Estimate {
    /// Different visitors with analytics consent who bought in the last `days` days, without
    /// cancelled and refunded orders.
    pub buyers: u64,
    /// 56, or the days since the shop's first purchase by such a visitor, at least 14.
    pub days: u64,
    /// Rounded up; null without buyers.
    pub weeks: Option<u64>,
    /// The result comes by the 56th day, when the limit stops the experiment.
    pub fits: bool,
    /// The published cookie page covers testing page variants; without it no experiment starts.
    pub cookie_page_ready: bool,
}

pub async fn estimate(tx: &mut TenantTx, now: DateTime<Utc>) -> Result<Estimate, Error> {
    let r = sqlx::query!(
        r#"WITH purchases AS NOT MATERIALIZED (
             SELECT e.at, e.anon_id
             FROM events e JOIN orders o ON o.id = (e.props ->> 'order_id')::uuid
             WHERE e.type = 'purchase'
               AND o.status <> 'cancelled' AND o.payment_status <> 'refunded')
           SELECT (SELECT at FROM purchases ORDER BY at LIMIT 1) AS first,
                  count(DISTINCT anon_id) AS "buyers!"
           FROM purchases WHERE at >= $1 AND at < $2"#,
        now - Duration::days(LOOKBACK_DAYS),
        now
    )
    .fetch_one(&mut **tx)
    .await?;
    let age = r
        .first
        .map_or(LOOKBACK_DAYS, |first| (now - first).num_days());
    Ok(first_result(
        r.buyers as u64,
        age.clamp(MIN_LOOKBACK_DAYS, LOOKBACK_DAYS) as u64,
        legal::cookie_policy_covers_experiments(tx).await?,
    ))
}

fn first_result(buyers: u64, days: u64, cookie_page_ready: bool) -> Estimate {
    let both_arms = 2 * RULE.min_converters;
    let result_day = (buyers > 0).then(|| {
        (both_arms * days)
            .div_ceil(buyers)
            .max(MIN_MATURE_DAYS as u64)
            + WINDOW_DAYS as u64
    });
    Estimate {
        buyers,
        days,
        weeks: result_day.map(|d| d.div_ceil(7)),
        fits: result_day.is_some_and(|d| d <= MAX_DAYS as u64),
        cookie_page_ready,
    }
}
