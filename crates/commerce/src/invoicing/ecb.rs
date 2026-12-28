//! ECB euro reference rates for the EUR recap of a Slovak VAT payer's documents in another
//! currency. § 26(1) of Slovak Act No. 222/2004: the rate set and published on the day before the
//! tax point. When none was published that day (weekend, TARGET holiday), the last one before it
//! is still valid (Finančná správa, <https://www.financnasprava.sk/sk/podnikatelia/dane/dan-z-pridanej-hodnoty/dopr-prostr-obchod-eu>).
//!
//! Source: the ECB Data Portal API, `{url}/D.CZK.EUR.SP00.A?format=csvdata`. Rates come out around
//! 16:00 CET on the day before the tax point at the latest, so issuing never waits for one.

use chrono::{Days, NaiveDate};
use platform::Error;
use sqlx::PgPool;

use super::document::EurRate;
use crate::money::Currency;

/// Longer than any run of days without a rate (Easter and Christmas give four or five).
const LOOK_BACK_DAYS: u64 = 14;
const MICRO_PLACES: usize = 6;

fn unavailable(detail: impl std::fmt::Display) -> Error {
    Error::Unavailable(format!("ECB rates: {detail}"))
}

/// "24.493" → 24493000.
fn micro(value: &str) -> Option<i64> {
    let (units, fraction) = value.split_once('.').unwrap_or((value, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if units.is_empty() || fraction.len() > MICRO_PLACES || !digits(units) || !digits(fraction) {
        return None;
    }
    format!("{units}{fraction:0<MICRO_PLACES$}")
        .parse()
        .ok()
        .filter(|rate| *rate > 0)
}

/// The last rate up to `until` in the API's CSV. Days without a rate can be listed as `NaN`.
fn last_rate(csv: &str, until: NaiveDate) -> Result<Option<(NaiveDate, i64)>, String> {
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().unwrap_or_default().split(',').collect();
    let column = |name: &str| {
        let found = header.iter().position(|h| *h == name);
        found.ok_or_else(|| format!("no column {name}"))
    };
    let (day, value) = (column("TIME_PERIOD")?, column("OBS_VALUE")?);
    let mut last = None;
    for line in lines.filter(|l| !l.is_empty()) {
        let cells: Vec<&str> = line.split(',').collect();
        let (Some(date), Some(rate)) = (cells.get(day), cells.get(value)) else {
            return Err(format!("row {line}"));
        };
        if matches!(*rate, "" | "NaN") {
            continue;
        }
        let date: NaiveDate = date.parse().map_err(|_| format!("row {line}"))?;
        let rate = micro(rate).ok_or_else(|| format!("row {line}"))?;
        if date <= until && last.is_none_or(|(d, _)| d < date) {
            last = Some((date, rate));
        }
    }
    Ok(last)
}

async fn fetch(
    http: &reqwest::Client,
    url: &str,
    currency: Currency,
    until: NaiveDate,
) -> Result<(NaiveDate, i64), Error> {
    let url = reqwest::Url::parse_with_params(
        &format!("{}/D.{currency}.EUR.SP00.A", url.trim_end_matches('/')),
        [
            (
                "startPeriod",
                (until - Days::new(LOOK_BACK_DAYS - 1)).to_string(),
            ),
            ("endPeriod", until.to_string()),
            ("detail", "dataonly".into()),
            ("format", "csvdata".into()),
        ],
    )
    .map_err(|e| Error::Internal(format!("ECB_RATES_URL: {e}")))?;
    let res = http
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(unavailable)?;
    if !res.status().is_success() {
        return Err(unavailable(format!("HTTP {} for {currency}", res.status())));
    }
    let csv = res.text().await.map_err(unavailable)?;
    last_rate(&csv, until)
        .map_err(unavailable)?
        .ok_or_else(|| unavailable(format!("none for {currency} up to {until}")))
}

/// The rate for a supply in `currency` whose tax point is `tax_point`: the stored one of the day
/// before, else the ECB's last one up to that day.
pub async fn rate_for(
    db: &PgPool,
    http: &reqwest::Client,
    url: &str,
    currency: Currency,
    tax_point: NaiveDate,
) -> Result<EurRate, Error> {
    let day_before = tax_point - Days::new(1);
    let stored = sqlx::query_scalar!(
        "SELECT rate_micro FROM platform.ecb_rates WHERE currency = $1 AND fixing_date = $2",
        currency.code(),
        day_before
    )
    .fetch_optional(db)
    .await?;
    let (fixing_date, rate_micro) = match stored {
        Some(rate) => (day_before, rate),
        None => {
            let (date, rate) = fetch(http, url, currency, day_before).await?;
            sqlx::query!(
                "INSERT INTO platform.ecb_rates (currency, fixing_date, rate_micro)
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
                currency.code(),
                date,
                rate
            )
            .execute(db)
            .await?;
            (date, rate)
        }
    };
    Ok(EurRate {
        currency,
        fixing_date,
        rate_micro,
    })
}
