//! When the shop hands parcels over: its dispatch weekdays, the cut-off hour of the day and the
//! days it is closed. Every promised delivery date is counted here, in Czech and Slovak time.

use chrono::{DateTime, Datelike, Days, NaiveDate, NaiveTime, Utc, Weekday};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use crate::audit;
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::shipping;

const MAX_CLOSED_DAYS: usize = 400;
const MAX_DAYS_AHEAD: u64 = 3 * 366;

/// The default is a shop without the setting: Monday to Friday, no cut-off hour, never closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchCalendar {
    /// Days on which parcels leave the shop: 1 is Monday, 7 is Sunday. At least one.
    #[schema(example = json!([1, 2, 3, 4, 5]))]
    pub weekdays: Vec<i16>,
    /// An order placed before this time of a dispatch day (Czech and Slovak time) leaves the same
    /// day. `null` takes orders until midnight.
    #[schema(example = "14:00:00")]
    pub cutoff: Option<NaiveTime>,
    /// Days without dispatch, public holidays included. They do not count as working days.
    pub closed_days: Vec<NaiveDate>,
}

impl Default for DispatchCalendar {
    fn default() -> Self {
        Self {
            weekdays: vec![1, 2, 3, 4, 5],
            cutoff: None,
            closed_days: Vec::new(),
        }
    }
}

impl DispatchCalendar {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn cutoff_on(&self, day: NaiveDate) -> Option<DateTime<Utc>> {
        self.cutoff
            .map(|time| prague::from_local(day.and_time(time)))
    }

    fn dispatches_on(&self, day: NaiveDate) -> bool {
        let weekday = day.weekday().number_from_monday();
        self.weekdays
            .iter()
            .any(|d| u32::from(d.unsigned_abs()) == weekday)
            && !self.closed_days.contains(&day)
    }

    fn is_working_day(&self, day: NaiveDate) -> bool {
        !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) && !self.closed_days.contains(&day)
    }

    pub(crate) fn working_days_after_dispatch(&self, at: DateTime<Utc>, days: u16) -> NaiveDate {
        let mut day = prague::date(at);
        if self.cutoff_on(day).is_some_and(|cutoff| at >= cutoff) {
            day = day + Days::new(1);
        }
        while !self.dispatches_on(day) {
            day = day + Days::new(1);
        }
        for _ in 0..days {
            day = day + Days::new(1);
            while !self.is_working_day(day) {
                day = day + Days::new(1);
            }
        }
        day
    }

    pub(crate) fn dates_hold_until(&self, at: DateTime<Utc>) -> DateTime<Utc> {
        let today = prague::date(at);
        self.cutoff_on(today)
            .filter(|cutoff| *cutoff > at)
            .unwrap_or_else(|| prague::midnight(today + Days::new(1)))
    }
}

pub async fn get(tx: &mut TenantTx) -> Result<DispatchCalendar, Error> {
    Ok(sqlx::query_as!(
        DispatchCalendar,
        "SELECT weekdays, cutoff, closed_days FROM dispatch_calendars"
    )
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or_default())
}

/// Replaces the calendar. Closing days before `now` are dropped: no new order meets them.
pub async fn put(
    tx: &mut TenantTx,
    actor: &str,
    mut input: DispatchCalendar,
    now: DateTime<Utc>,
) -> Result<DispatchCalendar, Error> {
    const CODE: &str = "invalid_dispatch_calendar";
    input.weekdays.sort_unstable();
    input.weekdays.dedup();
    if input.weekdays.is_empty() || input.weekdays.iter().any(|d| !(1..=7).contains(d)) {
        return Err(invalid(CODE, "weekdays must be 1-7, at least one"));
    }
    let today = prague::date(now);
    input.closed_days.retain(|day| *day >= today);
    input.closed_days.sort_unstable();
    input.closed_days.dedup();
    if input.closed_days.len() > MAX_CLOSED_DAYS
        || input.closed_days.last() > Some(&(today + Days::new(MAX_DAYS_AHEAD)))
    {
        return Err(invalid(
            CODE,
            format!("at most {MAX_CLOSED_DAYS} closed days in the next three years"),
        ));
    }
    let before = get(tx).await?;
    if input.is_default() {
        sqlx::query!("DELETE FROM dispatch_calendars")
            .execute(&mut **tx)
            .await?;
    } else {
        sqlx::query!(
            "INSERT INTO dispatch_calendars (tenant_id, weekdays, cutoff, closed_days)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (tenant_id) DO UPDATE SET weekdays = EXCLUDED.weekdays,
                 cutoff = EXCLUDED.cutoff, closed_days = EXCLUDED.closed_days",
            tx.tenant_id(),
            &input.weekdays,
            input.cutoff,
            &input.closed_days
        )
        .execute(&mut **tx)
        .await?;
    }
    audit::record(
        tx,
        actor,
        "dispatch_calendar.updated",
        "dispatch_calendar",
        None,
        &json!({ "before": before, "after": input }),
    )
    .await?;
    shipping::changed(tx).await?;
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn weekdays_until_two(closed: &[&str]) -> DispatchCalendar {
        DispatchCalendar {
            cutoff: NaiveTime::from_hms_opt(14, 0, 0),
            closed_days: closed.iter().map(|d| day(d)).collect(),
            ..DispatchCalendar::default()
        }
    }

    #[track_caller]
    fn promises(calendar: &DispatchCalendar, at: &str, days: u16, expected: &str) {
        let date = calendar.working_days_after_dispatch(at.parse().unwrap(), days);
        assert_eq!(date, day(expected), "ordered at {at}");
    }

    #[test]
    fn the_hour_decides_whether_an_order_leaves_the_same_day() {
        let c = weekdays_until_two(&[]);
        promises(&c, "2027-01-05T12:59:59Z", 1, "2027-01-06");
        promises(&c, "2027-01-05T13:00:00Z", 1, "2027-01-07");
        promises(&c, "2027-01-05T13:00:00Z", 0, "2027-01-06");
        promises(&c, "2027-01-08T12:00:00Z", 1, "2027-01-11");
        promises(&c, "2027-01-08T19:00:00Z", 1, "2027-01-12");
        promises(&c, "2027-01-09T19:00:00Z", 1, "2027-01-12");
    }

    #[test]
    fn closing_days_move_the_promise_on() {
        let easter = weekdays_until_two(&["2027-03-26", "2027-03-29"]);
        promises(&easter, "2027-03-25T12:00:00Z", 1, "2027-03-30");
        promises(&easter, "2027-03-25T15:00:00Z", 1, "2027-03-31");
        promises(&easter, "2027-03-29T08:00:00Z", 0, "2027-03-30");
        let week = weekdays_until_two(&[
            "2027-02-15",
            "2027-02-16",
            "2027-02-17",
            "2027-02-18",
            "2027-02-19",
        ]);
        promises(&week, "2027-02-12T19:00:00Z", 1, "2027-02-23");
        promises(&week, "2027-02-17T09:00:00Z", 2, "2027-02-24");
    }

    #[test]
    fn the_hour_is_local_across_both_clock_changes() {
        let c = weekdays_until_two(&[]);
        promises(&c, "2027-03-26T12:59:00Z", 0, "2027-03-26");
        promises(&c, "2027-03-26T13:00:00Z", 0, "2027-03-29");
        promises(&c, "2027-03-29T11:59:00Z", 0, "2027-03-29");
        promises(&c, "2027-03-29T12:00:00Z", 0, "2027-03-30");
        promises(&c, "2027-10-29T11:59:00Z", 0, "2027-10-29");
        promises(&c, "2027-10-29T12:00:00Z", 0, "2027-11-01");
        promises(&c, "2027-11-01T12:59:00Z", 0, "2027-11-01");
        promises(&c, "2027-11-01T13:00:00Z", 0, "2027-11-02");
    }

    #[test]
    fn only_the_chosen_weekdays_dispatch() {
        let c = DispatchCalendar {
            weekdays: vec![2, 6],
            ..DispatchCalendar::default()
        };
        promises(&c, "2027-01-04T09:00:00Z", 0, "2027-01-05");
        promises(&c, "2027-01-04T09:00:00Z", 2, "2027-01-07");
        promises(&c, "2027-01-06T09:00:00Z", 0, "2027-01-09");
        promises(&c, "2027-01-06T09:00:00Z", 1, "2027-01-11");
    }

    #[test]
    fn a_promise_holds_until_the_hour_and_then_until_midnight() {
        let holds =
            |c: &DispatchCalendar, at: &str| c.dates_hold_until(at.parse().unwrap()).to_rfc3339();
        let c = weekdays_until_two(&[]);
        assert_eq!(
            holds(&c, "2027-01-05T08:00:00Z"),
            "2027-01-05T13:00:00+00:00"
        );
        assert_eq!(
            holds(&c, "2027-01-05T13:00:00Z"),
            "2027-01-05T23:00:00+00:00"
        );
        assert_eq!(
            holds(&c, "2027-07-05T08:00:00Z"),
            "2027-07-05T12:00:00+00:00"
        );
        let unset = DispatchCalendar::default();
        assert_eq!(
            holds(&unset, "2027-07-05T08:00:00Z"),
            "2027-07-05T22:00:00+00:00"
        );
    }
}
