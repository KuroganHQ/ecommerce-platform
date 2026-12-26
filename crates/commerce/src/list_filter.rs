use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use platform::Error;
use uuid::Uuid;

use crate::invoicing::prague;
use crate::markets::invalid;
use crate::money::Currency;

const MAX_VALUES: usize = 50;
const MAX_TEXT: usize = 100;

pub(crate) fn check_text(q: Option<&str>) -> Result<(), Error> {
    if q.is_some_and(|q| q.trim().chars().count() > MAX_TEXT) {
        let detail = format!("q is at most {MAX_TEXT} characters");
        return Err(invalid("invalid_query", detail));
    }
    Ok(())
}

pub(crate) fn check_values(lengths: &[usize]) -> Result<(), Error> {
    if lengths.iter().any(|len| *len > MAX_VALUES) {
        let detail = format!("a filter takes at most {MAX_VALUES} values");
        return Err(invalid("too_many_values", detail));
    }
    Ok(())
}

pub(crate) fn check_amounts(
    currency: Option<Currency>,
    min: Option<i64>,
    max: Option<i64>,
) -> Result<(), Error> {
    if currency.is_none() && (min.is_some() || max.is_some()) {
        return Err(invalid("currency_required", "an amount needs a currency"));
    }
    Ok(())
}

pub(crate) type Span = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

pub(crate) fn days(first: Option<NaiveDate>, last: Option<NaiveDate>) -> Span {
    let midnight = |day: NaiveDate| prague::from_local(day.and_time(NaiveTime::MIN));
    let after = last.and_then(|day| day.succ_opt());
    (first.map(midnight), after.map(midnight))
}

pub(crate) fn names<T: Copy>(values: &[T], name: fn(T) -> &'static str) -> Vec<&'static str> {
    values.iter().map(|value| name(*value)).collect()
}

pub(crate) fn page_size(limit: Option<i64>) -> Result<i64, Error> {
    let limit = limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err(invalid("invalid_limit", "limit must be between 1 and 100"));
    }
    Ok(limit)
}

pub(crate) fn page<T>(mut rows: Vec<T>, limit: i64, id: fn(&T) -> Uuid) -> (Vec<T>, Option<Uuid>) {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = rows.last().filter(|_| more).map(id);
    (rows, next)
}
