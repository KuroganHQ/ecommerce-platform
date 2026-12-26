use chrono::NaiveDate;
use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{BankTransaction, TxFilter, TxReason, TxStatus, count, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, EMPTY, FORMAT, Sheet, Words, check_size, dated, optional, words,
};
use crate::money::Locale;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct TxExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: TxFilter,
}

const FILE: Words = words(
    "bankovni-transakce",
    "bankove-transakcie",
    "bank-transactions",
);

fn status(value: TxStatus) -> Words {
    match value {
        TxStatus::Matched => words("Spárováno", "Spárované", "Matched"),
        TxStatus::Unmatched => words("Nespárováno", "Nespárované", "Not matched"),
        TxStatus::Partial => words("Částečná platba", "Čiastočná platba", "Partial payment"),
        TxStatus::Overpaid => words("Přeplatek", "Preplatok", "Overpayment"),
        TxStatus::Dismissed => words("Odloženo", "Odložené", "Set aside"),
    }
}

fn reason(value: TxReason) -> Words {
    match value {
        TxReason::NoVariableSymbol => words(
            "Bez variabilního symbolu",
            "Bez variabilného symbolu",
            "No variable symbol",
        ),
        TxReason::UnknownVariableSymbol => words(
            "Taková objednávka není",
            "Taká objednávka nie je",
            "No such order",
        ),
        TxReason::CurrencyMismatch => words("Jiná měna", "Iná mena", "Other currency"),
        TxReason::AlreadyPaid => words(
            "Objednávka už je zaplacená",
            "Objednávka je už zaplatená",
            "Order already paid",
        ),
        TxReason::AmountShort => words(
            "Méně než částka objednávky",
            "Menej ako suma objednávky",
            "Less than the order total",
        ),
        TxReason::AmountOver => words(
            "Více než částka objednávky",
            "Viac ako suma objednávky",
            "More than the order total",
        ),
        TxReason::Manual => words("Ručně spárováno", "Ručne spárované", "Matched by hand"),
    }
}

fn origin(source: &str) -> Words {
    if source == "fio_api" {
        words("Přímo z banky", "Priamo z banky", "Directly from the bank")
    } else {
        words("Nahraný výpis", "Nahraný výpis", "Uploaded statement")
    }
}

pub(crate) fn booked(day: NaiveDate) -> String {
    day.format("%d.%m.%Y").to_string()
}

const COLUMNS: &[Column<BankTransaction>] = &[
    (
        words("Datum", "Dátum", "Date"),
        Value(|t| booked(t.booked_on)),
    ),
    (
        words("Plátce", "Platiteľ", "Payer"),
        Value(|t| optional(t.counterparty_name.as_deref())),
    ),
    (
        words("Účet plátce", "Účet platiteľa", "Payer's account"),
        Value(|t| optional(t.counterparty.as_deref())),
    ),
    (
        words("Variabilní symbol", "Variabilný symbol", "Variable symbol"),
        Value(|t| optional(t.variable_symbol.as_deref())),
    ),
    (
        words("Zpráva", "Správa", "Message"),
        Value(|t| optional(t.message.as_deref())),
    ),
    (
        words("Částka", "Suma", "Amount"),
        Value(|t| FORMAT.amount(t.amount_minor)),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|t| t.currency.clone()),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|t| Ok(status(t.status))),
    ),
    (
        words("Důvod", "Dôvod", "Reason"),
        Word(|t| Ok(t.reason.map_or(EMPTY, reason))),
    ),
    (
        words("Objednávka", "Objednávka", "Order"),
        Value(|t| t.order_number.clone().unwrap_or_default()),
    ),
    (
        words("Poznámka", "Poznámka", "Note"),
        Value(|t| optional(t.note.as_deref())),
    ),
    (
        words("Původ", "Pôvod", "Source"),
        Word(|t| Ok(origin(&t.source))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &TxExport,
) -> Result<Vec<u8>, Error> {
    let filter = &request.filter;
    filter.check()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, filter).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, filter, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|t| t.id);
        for transaction in &batch {
            sheet.push(transaction)?;
        }
        if batch.len() < BATCH {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "bank_transaction.exported",
        "bank_transaction",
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
        let statuses = TxStatus::ALL.map(|s| ("txStatuses", s.as_str().to_owned(), status(s)));
        let reasons = TxReason::ALL.map(|r| ("txReasons", r.as_str().to_owned(), reason(r)));
        let origins = [("connection", "fio_api"), ("statement", "gpc")]
            .map(|(key, source)| ("txSources", key.to_owned(), origin(source)));
        admin_says(&[&statuses[..], &reasons[..], &origins[..]].concat());
    }
}
