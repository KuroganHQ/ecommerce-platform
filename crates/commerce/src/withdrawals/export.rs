use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::staff_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ReturnState, Withdrawal, WithdrawalFilter, count, matching, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, day, optional, words, yes_no,
};
use crate::money::Locale;
use crate::portability::product_file::guard;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct WithdrawalExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: WithdrawalFilter,
}

const FILE: Words = words("odstoupeni", "odstupenia", "withdrawals");

fn state(value: ReturnState) -> Words {
    match value {
        ReturnState::Awaited => words(
            "Čeká se na zboží",
            "Čaká sa na tovar",
            "Waiting for the goods",
        ),
        ReturnState::ToRefund => words(
            "Čeká na vrácení peněz",
            "Čaká na vrátenie peňazí",
            "Waiting for the refund",
        ),
        ReturnState::NothingToRefund => {
            words("Není co vracet", "Nie je čo vracať", "Nothing to refund")
        }
        ReturnState::Refunded => words("Peníze vráceny", "Peniaze vrátené", "Refunded"),
    }
}

fn date(at: Option<DateTime<Utc>>) -> String {
    at.map(day).unwrap_or_default()
}

fn goods(withdrawal: &Withdrawal) -> String {
    let line = |l: &super::ReturnLineView| {
        let name = [l.name.as_str(), l.options_label.as_str()];
        let named: Vec<_> = name.into_iter().filter(|n| !n.is_empty()).collect();
        format!("{}× {}", l.quantity, named.join(", "))
    };
    let lines: Vec<_> = withdrawal.lines.iter().map(line).collect();
    lines.join("; ")
}

const COLUMNS: &[Column<Withdrawal>] = &[
    (
        words("Objednávka", "Objednávka", "Order"),
        Value(|w| w.order_number.clone()),
    ),
    (
        words("Zákazník", "Zákazník", "Customer"),
        Value(|w| optional(w.customer_name.as_deref())),
    ),
    (
        words("E-mail", "E-mail", "Email"),
        Value(|w| guard(&w.email)),
    ),
    (
        words("Vracené zboží", "Vracaný tovar", "Returned goods"),
        Value(|w| guard(&goods(w))),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|w| Ok(state(w.state()))),
    ),
    (
        words("Oznámeno", "Oznámené", "Declared"),
        Value(|w| day(w.declared_at)),
    ),
    (
        words(
            "Oznámeno po 14denní lhůtě",
            "Oznámené po 14-dňovej lehote",
            "Declared after the 14-day period",
        ),
        Word(|w| Ok(yes_no(w.late))),
    ),
    (
        words("Zboží přijato", "Tovar prijatý", "Goods received"),
        Value(|w| date(w.goods_received_at)),
    ),
    (
        words(
            "Odeslání doloženo",
            "Odoslanie doložené",
            "Proof of dispatch",
        ),
        Value(|w| date(w.return_proof_at)),
    ),
    (
        words("Peníze vrátit do", "Peniaze vrátiť do", "Refund by"),
        Value(|w| day(w.refund_due_at)),
    ),
    (
        words("Po termínu", "Po termíne", "Overdue"),
        Word(|w| Ok(yes_no(w.overdue))),
    ),
    (
        words("Částka", "Suma", "Amount"),
        Value(|w| {
            let amount = w.amount.as_ref().or(w.failed_amount.as_ref());
            amount
                .map(|a| FORMAT.amount(a.amount_minor))
                .unwrap_or_default()
        }),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|w| {
            let amount = w.amount.as_ref().or(w.failed_amount.as_ref());
            amount.map(|a| a.currency.to_string()).unwrap_or_default()
        }),
    ),
    (
        words("Peníze vráceny", "Peniaze vrátené", "Refunded on"),
        Value(|w| date(w.refunded_at)),
    ),
    (
        words(
            "Účet pro vrácení",
            "Účet na vrátenie",
            "Account for the refund",
        ),
        Value(|w| optional(w.iban.as_deref())),
    ),
    (
        words(
            "Poznámka zákazníka",
            "Poznámka zákazníka",
            "Customer's note",
        ),
        Value(|w| optional(w.note.as_deref())),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &WithdrawalExport,
) -> Result<Vec<u8>, Error> {
    let mut tx = staff_snapshot(db, tenant_id).await?;
    let matching = matching(&mut tx, &request.filter).await?;
    check_size(count(&mut tx, &matching).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = rows(&mut tx, &matching, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|w| w.id);
        for withdrawal in &batch {
            sheet.push(withdrawal)?;
        }
        if batch.len() < BATCH {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "withdrawal.exported",
        "withdrawal",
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
        let states = [
            ("awaited", ReturnState::Awaited),
            ("to_refund", ReturnState::ToRefund),
            ("nothing_to_refund", ReturnState::NothingToRefund),
            ("refunded", ReturnState::Refunded),
        ];
        admin_says(&states.map(|(key, s)| ("returnStates", key.to_owned(), state(s))));
    }
}
