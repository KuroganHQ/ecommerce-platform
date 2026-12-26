//! The payment exceptions queue: bank transactions waiting for a person and orders holding money
//! they cannot keep (late or duplicate payments, A10).

use chrono::NaiveDate;
use platform::Error;
use platform::db::{TenantTx, tenant_snapshot};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::bank::{self, BankTransaction, TxFilter, TxStatus};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, FORMAT, Sheet, Words, check_size, dated, day, optional, words,
};
use crate::list_filter::check_values;
use crate::money::Locale;
use crate::orders::{self, AdminOrderSummary, OrderException, OrderFilter};
use crate::portability::product_file::guard;

const SHOWN: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaymentProblem {
    /// A transfer that belongs to no order.
    Unmatched,
    /// A transfer of less than the order asked for.
    Partial,
    /// A transfer of more than the order asked for.
    Overpaid,
    /// An order paid after its deadline or cancellation.
    LatePayment,
    /// An order paid twice.
    DuplicatePayment,
}

impl PaymentProblem {
    fn transfer(self) -> Option<TxStatus> {
        match self {
            Self::Unmatched => Some(TxStatus::Unmatched),
            Self::Partial => Some(TxStatus::Partial),
            Self::Overpaid => Some(TxStatus::Overpaid),
            Self::LatePayment | Self::DuplicatePayment => None,
        }
    }

    fn order(self) -> Option<OrderException> {
        match self {
            Self::LatePayment => Some(OrderException::LatePayment),
            Self::DuplicatePayment => Some(OrderException::DuplicatePayment),
            Self::Unmatched | Self::Partial | Self::Overpaid => None,
        }
    }
}

/// Which payment exceptions to list or export. Different fields combine with AND, the values of one
/// field with OR.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct PaymentExceptionFilter {
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub kind: Vec<PaymentProblem>,
    /// The first day the bank booked the transfer or the order was placed on, in Czech/Slovak time.
    pub from: Option<NaiveDate>,
    /// The last such day (included).
    pub to: Option<NaiveDate>,
}

impl PaymentExceptionFilter {
    fn asked(&self) -> Result<(Option<TxFilter>, Option<OrderFilter>), Error> {
        check_values(&[self.kind.len()])?;
        let any = self.kind.is_empty();
        let mut status: Vec<_> = self.kind.iter().filter_map(|k| k.transfer()).collect();
        if any {
            status = TxStatus::OPEN.to_vec();
        }
        let exception_kind: Vec<_> = self.kind.iter().filter_map(|k| k.order()).collect();
        let transfers = !status.is_empty();
        let orders = any || !exception_kind.is_empty();
        Ok((
            transfers.then(|| TxFilter {
                status,
                booked_from: self.from,
                booked_to: self.to,
                ..TxFilter::default()
            }),
            orders.then(|| OrderFilter {
                exception: true,
                exception_kind,
                placed_from: self.from,
                placed_to: self.to,
                ..OrderFilter::default()
            }),
        ))
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaymentExceptions {
    /// Transfers waiting for a person (unmatched, partial, over), the newest 100.
    pub bank_transactions: Vec<BankTransaction>,
    /// Orders holding money they cannot keep, the newest 100.
    pub orders: Vec<AdminOrderSummary>,
    /// Matching transfers and orders in total.
    pub total: i64,
}

pub async fn list(
    tx: &mut TenantTx,
    filter: &PaymentExceptionFilter,
    named: Option<Uuid>,
) -> Result<PaymentExceptions, Error> {
    let (transfers, held) = filter.asked()?;
    let mut found = PaymentExceptions {
        bank_transactions: Vec::new(),
        orders: Vec::new(),
        total: total(tx, transfers.as_ref(), held.as_ref()).await?,
    };
    if let Some(transfers) = &transfers {
        found.bank_transactions = bank::rows(tx, transfers, None, SHOWN).await?;
    }
    if let Some(held) = &held {
        (found.orders, _) = orders::admin_list(tx, held, None, SHOWN).await?;
    }
    if let (Some(id), Some(transfers)) = (named, &transfers)
        && !found.bank_transactions.iter().any(|t| t.id == id)
    {
        match bank::transaction(tx, id).await {
            Ok(named)
                if transfers.status.contains(&named.status)
                    && filter.from.is_none_or(|from| named.booked_on >= from)
                    && filter.to.is_none_or(|to| named.booked_on <= to) =>
            {
                found.bank_transactions.push(named);
            }
            Ok(_) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

async fn total(
    tx: &mut TenantTx,
    transfers: Option<&TxFilter>,
    held: Option<&OrderFilter>,
) -> Result<i64, Error> {
    let mut total = 0;
    if let Some(transfers) = transfers {
        total += bank::count(tx, transfers).await?;
    }
    if let Some(held) = held {
        total += orders::count(tx, held).await?.0;
    }
    Ok(total)
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PaymentExceptionExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the queue with the same filter, however many there are.
    pub filter: PaymentExceptionFilter,
}

const FILE: Words = words("platebni-vyjimky", "platobne-vynimky", "payment-exceptions");

fn problem(value: PaymentProblem) -> Words {
    match value {
        PaymentProblem::Unmatched => words(
            "Převod bez objednávky",
            "Prevod bez objednávky",
            "Transfer without an order",
        ),
        PaymentProblem::Partial => words("Částečná platba", "Čiastočná platba", "Partial payment"),
        PaymentProblem::Overpaid => words("Přeplatek", "Preplatok", "Overpayment"),
        PaymentProblem::LatePayment => {
            words("Zaplaceno pozdě", "Zaplatené neskoro", "Paid too late")
        }
        PaymentProblem::DuplicatePayment => {
            words("Zaplaceno dvakrát", "Zaplatené dvakrát", "Paid twice")
        }
    }
}

struct Line {
    problem: PaymentProblem,
    date: String,
    order: Option<String>,
    who: Option<String>,
    account: Option<String>,
    variable_symbol: Option<String>,
    message: Option<String>,
    amount: String,
    currency: String,
    to_return: String,
}

impl Line {
    fn transfer(t: BankTransaction) -> Self {
        Self {
            problem: match t.status {
                TxStatus::Partial => PaymentProblem::Partial,
                TxStatus::Overpaid => PaymentProblem::Overpaid,
                _ => PaymentProblem::Unmatched,
            },
            date: bank::export::booked(t.booked_on),
            order: t.order_number,
            who: t.counterparty_name,
            account: t.counterparty,
            variable_symbol: t.variable_symbol,
            message: t.message,
            amount: FORMAT.amount(t.amount_minor),
            currency: t.currency,
            to_return: String::new(),
        }
    }

    fn order(o: AdminOrderSummary) -> Self {
        let duplicate = OrderException::DuplicatePayment.as_str();
        let money = o.exception_money.as_ref();
        Self {
            problem: if o.order.exception.as_deref() == Some(duplicate) {
                PaymentProblem::DuplicatePayment
            } else {
                PaymentProblem::LatePayment
            },
            date: day(o.order.placed_at),
            order: Some(o.order.number),
            who: o.customer_name.or(Some(o.order.email)),
            account: None,
            variable_symbol: None,
            message: None,
            amount: money.map_or_else(String::new, |m| FORMAT.amount(m.amount.amount_minor)),
            currency: o.order.total.currency.to_string(),
            to_return: money.map_or_else(String::new, |m| FORMAT.amount(m.to_return.amount_minor)),
        }
    }
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Problém", "Problém", "Problem"),
        Word(|l| Ok(problem(l.problem))),
    ),
    (
        words(
            "Datum převodu nebo objednávky",
            "Dátum prevodu alebo objednávky",
            "Date of the transfer or order",
        ),
        Value(|l| l.date.clone()),
    ),
    (
        words("Objednávka", "Objednávka", "Order"),
        Value(|l| l.order.clone().unwrap_or_default()),
    ),
    (
        words(
            "Plátce nebo zákazník",
            "Platiteľ alebo zákazník",
            "Payer or customer",
        ),
        Value(|l| optional(l.who.as_deref())),
    ),
    (
        words("Účet plátce", "Účet platiteľa", "Payer's account"),
        Value(|l| optional(l.account.as_deref())),
    ),
    (
        words("Variabilní symbol", "Variabilný symbol", "Variable symbol"),
        Value(|l| optional(l.variable_symbol.as_deref())),
    ),
    (
        words("Zpráva", "Správa", "Message"),
        Value(|l| optional(l.message.as_deref())),
    ),
    (
        words("Přišlo", "Prišlo", "Came in"),
        Value(|l| l.amount.clone()),
    ),
    (
        words("Zbývá vrátit", "Zostáva vrátiť", "Left to return"),
        Value(|l| l.to_return.clone()),
    ),
    (
        words("Měna", "Mena", "Currency"),
        Value(|l| guard(&l.currency)),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &PaymentExceptionExport,
) -> Result<Vec<u8>, Error> {
    let (transfers, held) = request.filter.asked()?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(total(&mut tx, transfers.as_ref(), held.as_ref()).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    if let Some(held) = &held {
        let mut cursor = None;
        loop {
            let (batch, next) = orders::admin_list(&mut tx, held, cursor, SHOWN).await?;
            for order in batch {
                sheet.push(&Line::order(order))?;
            }
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
    }
    if let Some(transfers) = &transfers {
        let mut cursor = None;
        loop {
            let batch = bank::rows(&mut tx, transfers, cursor, BATCH as i64).await?;
            cursor = batch.last().map(|t| t.id);
            let last = batch.len() < BATCH;
            for transfer in batch {
                sheet.push(&Line::transfer(transfer))?;
            }
            if last {
                break;
            }
        }
    }
    audit::record(
        &mut tx,
        actor,
        "payment_exception.exported",
        "payment_exception",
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
        let problems = [
            ("unmatched", PaymentProblem::Unmatched),
            ("partial", PaymentProblem::Partial),
            ("overpaid", PaymentProblem::Overpaid),
            ("late_payment", PaymentProblem::LatePayment),
            ("duplicate_payment", PaymentProblem::DuplicatePayment),
        ];
        admin_says(&problems.map(|(key, p)| ("paymentProblems", key.to_owned(), problem(p))));
    }
}
