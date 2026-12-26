use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{MessageFilter, MessageStatus, MessageSummary, count, rows};
use crate::audit;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{BATCH, Column, EMPTY, Sheet, Words, check_size, dated, moment, words};
use crate::money::Locale;
use crate::portability::product_file::guard;
use crate::privacy::ERASED_EMAIL;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MessageExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the list with the same filter.
    pub filter: MessageFilter,
}

const FILE: Words = words("odeslane-emaily", "odoslane-emaily", "sent-emails");

fn status(value: MessageStatus) -> Words {
    match value {
        MessageStatus::Pending => words("Čeká", "Čaká", "Waiting"),
        MessageStatus::Sending => words("Odesílá se", "Odosiela sa", "Sending"),
        MessageStatus::Accepted => words("Odesláno", "Odoslané", "Sent"),
        MessageStatus::Uncertain => words(
            "Odeslání nepotvrzeno",
            "Odoslanie nepotvrdené",
            "Sending not confirmed",
        ),
        MessageStatus::Failed => words("Neodesláno", "Neodoslané", "Not sent"),
    }
}

const KINDS: &[(&str, Words)] = &[
    (
        "order_confirmation",
        words(
            "Potvrzení objednávky",
            "Potvrdenie objednávky",
            "Order confirmation",
        ),
    ),
    (
        "payment_reminder",
        words(
            "Připomínka platby",
            "Pripomienka platby",
            "Payment reminder",
        ),
    ),
    (
        "newsletter_confirm",
        words(
            "Potvrzení odběru newsletteru",
            "Potvrdenie odberu newslettra",
            "Newsletter confirmation",
        ),
    ),
    (
        "magic_link",
        words("Přihlašovací odkaz", "Prihlasovací odkaz", "Sign-in link"),
    ),
    (
        "password_changed",
        words("Změna hesla", "Zmena hesla", "Password changed"),
    ),
    (
        "staff_invite",
        words("Pozvánka pro tým", "Pozvánka pre tím", "Staff invitation"),
    ),
    (
        "staff_order",
        words(
            "Nová objednávka (týmu)",
            "Nová objednávka (tímu)",
            "New order (to staff)",
        ),
    ),
    (
        "staff_stock",
        words(
            "Dochází zboží (týmu)",
            "Dochádza tovar (tímu)",
            "Low stock (to staff)",
        ),
    ),
    (
        "abandoned_cart",
        words("Opuštěný košík", "Opustený košík", "Abandoned cart"),
    ),
    ("campaign", words("Kampaň", "Kampaň", "Campaign")),
    (
        "campaign_test",
        words("Test kampaně", "Test kampane", "Test of a campaign"),
    ),
    ("credit_note", words("Dobropis", "Dobropis", "Credit note")),
    ("invoice", words("Faktura", "Faktúra", "Invoice")),
    (
        "order",
        words(
            "Odkaz na objednávku",
            "Odkaz na objednávku",
            "Link to an order",
        ),
    ),
    (
        "order_cancelled",
        words(
            "Zrušení objednávky",
            "Zrušenie objednávky",
            "Order cancelled",
        ),
    ),
    (
        "order_change_due",
        words(
            "Doplatek k objednávce",
            "Doplatok k objednávke",
            "Difference to pay",
        ),
    ),
    (
        "order_changed",
        words("Změna objednávky", "Zmena objednávky", "Order changed"),
    ),
    (
        "order_delivered",
        words(
            "Doručení objednávky",
            "Doručenie objednávky",
            "Order delivered",
        ),
    ),
    (
        "order_refunded",
        words("Vrácení peněz", "Vrátenie peňazí", "Money returned"),
    ),
    (
        "order_shipped",
        words(
            "Odeslání objednávky",
            "Odoslanie objednávky",
            "Order shipped",
        ),
    ),
    (
        "review_invite",
        words(
            "Žádost o recenzi",
            "Žiadosť o recenziu",
            "Review invitation",
        ),
    ),
    (
        "watch_alert",
        words(
            "Hlídání skladu a ceny",
            "Stráženie skladu a ceny",
            "Stock or price alert",
        ),
    ),
    (
        "watch_confirm",
        words(
            "Potvrzení hlídání",
            "Potvrdenie stráženia",
            "Confirmation of an alert",
        ),
    ),
    (
        "withdrawal_link",
        words(
            "Odkaz pro vrácení zboží",
            "Odkaz na vrátenie tovaru",
            "Link to return goods",
        ),
    ),
    (
        "withdrawal_receipt",
        words(
            "Potvrzení odstoupení",
            "Potvrdenie odstúpenia",
            "Confirmation of a return",
        ),
    ),
];
const OTHER: Words = words("Jiný e-mail", "Iný e-mail", "Other email");

pub(crate) fn kind(template: &str) -> Words {
    let known = KINDS.iter().find(|(name, _)| *name == template);
    known.map_or(OTHER, |(_, words)| *words)
}

fn erased(message: &MessageSummary) -> bool {
    message.to_email == ERASED_EMAIL
}

const COLUMNS: &[Column<MessageSummary>] = &[
    (
        words("Vytvořeno", "Vytvorené", "Created"),
        Value(|m| moment(Some(m.created_at))),
    ),
    (
        words("Komu", "Komu", "To"),
        Value(|m| {
            if erased(m) {
                String::new()
            } else {
                guard(&m.to_email)
            }
        }),
    ),
    (
        words("Druh e-mailu", "Druh e-mailu", "Kind of email"),
        Word(|m| Ok(kind(&m.template))),
    ),
    (
        words("Předmět", "Predmet", "Subject"),
        Value(|m| {
            if erased(m) {
                String::new()
            } else {
                guard(&m.subject)
            }
        }),
    ),
    (
        words("Stav", "Stav", "Status"),
        Word(|m| {
            let known = MessageStatus::ALL
                .into_iter()
                .find(|s| s.as_str() == m.status);
            Ok(known.map_or(EMPTY, status))
        }),
    ),
    (
        words("Odesláno", "Odoslané", "Sent"),
        Value(|m| moment(m.accepted_at)),
    ),
    (
        words("Odesílání vzdáno", "Odosielanie vzdané", "Given up"),
        Value(|m| moment(m.failed_at)),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &MessageExport,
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
        "email.exported",
        "email",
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
        let statuses =
            MessageStatus::ALL.map(|s| ("emails", format!("status_{}", s.as_str()), status(s)));
        let mut expected = statuses.to_vec();
        expected.push(("emails", "template_other".to_owned(), OTHER));
        let kinds = KINDS.iter();
        expected.extend(kinds.map(|(name, words)| ("emails", format!("template_{name}"), *words)));
        admin_says(&expected);
    }

    #[test]
    fn every_email_the_server_sends_has_a_word() {
        let catalog: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(include_str!("../messages/cs.json")).unwrap();
        let sent = catalog
            .keys()
            .filter_map(|key| key.strip_suffix(".subject"));
        let unnamed: Vec<_> = sent
            .filter(|name| KINDS.iter().all(|(k, _)| k != name))
            .collect();
        assert_eq!(unnamed, [""; 0]);
    }
}
