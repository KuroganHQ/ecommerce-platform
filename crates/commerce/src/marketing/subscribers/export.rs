use std::collections::HashMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Status, Subscriber, SubscriberFilter, SubscriberSource, by_status, rows, total};
use crate::audit;
use crate::invoicing::prague;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{BATCH, Column, Sheet, Words, check_rows, dated, language, words, yes_no};
use crate::money::Locale;
use crate::portability::product_file::guard;

const MAX_ROWS: usize = 100_000;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SubscriberExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: SubscriberFilter,
}

struct Line {
    subscriber: Subscriber,
    language: String,
    market: String,
    source: String,
}

const FILE: Words = words("odberatele", "odberatelia", "subscribers");

fn status(value: Status) -> Words {
    match value {
        Status::Pending => words(
            "Čeká na potvrzení",
            "Čaká na potvrdenie",
            "Waiting for confirmation",
        ),
        Status::Subscribed => words("Odebírá", "Odoberá", "Subscribed"),
        Status::Unsubscribed => words("Odhlášeno", "Odhlásené", "Unsubscribed"),
        Status::Bounced => words("Nedoručitelné", "Nedoručiteľné", "Undeliverable"),
        Status::Complained => words(
            "Nahlášeno jako spam",
            "Nahlásené ako spam",
            "Marked as spam",
        ),
    }
}

fn source(value: SubscriberSource) -> Words {
    match value {
        SubscriberSource::Form => words("V obchodě", "V obchode", "In the shop"),
        SubscriberSource::Resubscribe => words(
            "Opětovné přihlášení",
            "Opätovné prihlásenie",
            "Signed up again",
        ),
        SubscriberSource::Import => words("Import", "Import", "Import"),
    }
}

fn source_name(stored: &str, locale: Locale) -> String {
    let known = SubscriberSource::ALL
        .into_iter()
        .find(|s| s.as_str() == stored);
    known.map_or_else(|| guard(stored), |s| source(s).text(locale).to_owned())
}

fn moment(at: Option<DateTime<Utc>>) -> String {
    at.map(|at| prague::local(at).format("%d.%m.%Y %H:%M:%S").to_string())
        .unwrap_or_default()
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("E-mail", "E-mail", "Email"),
        Value(|l| guard(&l.subscriber.email)),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|l| Ok(status(l.subscriber.status))),
    ),
    (
        words("Jazyk", "Jazyk", "Language"),
        Value(|l| l.language.clone()),
    ),
    (words("Trh", "Trh", "Market"), Value(|l| guard(&l.market))),
    (
        words("Zákaznický účet", "Zákaznícky účet", "Customer account"),
        Word(|l| Ok(yes_no(l.subscriber.customer_id.is_some()))),
    ),
    (
        words("Přihlášení", "Prihlásenie", "Signed up"),
        Value(|l| moment(Some(l.subscriber.requested_at))),
    ),
    (
        words("Potvrzení", "Potvrdenie", "Confirmed"),
        Value(|l| moment(l.subscriber.confirmed_at)),
    ),
    (
        words("Způsob", "Spôsob", "How"),
        Value(|l| l.source.clone()),
    ),
    (
        words(
            "Verze textu souhlasu",
            "Verzia textu súhlasu",
            "Version of the consent text",
        ),
        Value(|l| guard(&l.subscriber.text_version)),
    ),
    (
        words("Odhlášení", "Odhlásenie", "Unsubscribed"),
        Value(|l| moment(l.subscriber.unsubscribed_at)),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &SubscriberExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    let matching = total(filter, &by_status(&mut tx, filter).await?);
    check_rows(matching, MAX_ROWS, "too_many_subscribers")?;
    let markets: HashMap<Uuid, String> = sqlx::query!("SELECT id, name FROM markets")
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(|m| (m.id, m.name))
        .collect();
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|subscriber| subscriber.id);
        let last = batch.len() < BATCH;
        for subscriber in batch {
            sheet.push(&Line {
                language: language(&subscriber.locale, request.locale),
                market: markets
                    .get(&subscriber.market_id)
                    .cloned()
                    .unwrap_or_default(),
                source: source_name(&subscriber.source, request.locale),
                subscriber,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "subscriber.export",
        "subscriber",
        None,
        &sheet.summary(),
    )
    .await?;
    tx.commit().await?;
    sheet.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_export::tests::admin_says;

    #[test]
    fn the_file_says_what_the_admin_shows() {
        let statuses = [
            Status::Pending,
            Status::Subscribed,
            Status::Unsubscribed,
            Status::Bounced,
            Status::Complained,
        ]
        .map(|s| ("marketing", format!("status_{}", s.as_str()), status(s)));
        let sources = SubscriberSource::ALL
            .map(|s| ("marketing", format!("source_{}", s.as_str()), source(s)));
        admin_says(&[&statuses[..], &sources[..]].concat());
    }
}
