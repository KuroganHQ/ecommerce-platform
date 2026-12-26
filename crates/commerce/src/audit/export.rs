use platform::Error;
use platform::db::tenant_snapshot;
use serde::Deserialize;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::words::{ARTICLES, DEEDS, PROVIDERS};
use super::{ACTIONS, AuditArea, AuditEntry, AuditFilter, count, entries, matching};
use crate::audit;
use crate::content::PageKind;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, EMPTY, Sheet, Words, check_size, dated, moment, optional, words,
};
use crate::money::Locale;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ActivityExport {
    /// The language of the headers, the values and the file name.
    pub locale: Locale,
    /// The rows are those of the log with the same filter.
    pub filter: AuditFilter,
}

const FILE: Words = words("historie-zmen", "historia-zmien", "activity-log");
const OTHER: Words = words("Provedena změna", "Vykonaná zmena", "Made a change");
const PROVIDER_IDS: [&str; 5] = ["payu", "tatrapay", "paypal", "besteron", "gopay"];

fn area(value: AuditArea) -> Words {
    match value {
        AuditArea::Orders => words("Objednávky", "Objednávky", "Orders"),
        AuditArea::Products => words("Produkty", "Produkty", "Products"),
        AuditArea::Customers => words("Zákazníci", "Zákazníci", "Customers"),
        AuditArea::Marketing => words("Marketing", "Marketing", "Marketing"),
        AuditArea::Discounts => words("Slevy", "Zľavy", "Discounts"),
        AuditArea::Store => words("Internetový obchod", "Internetový obchod", "Online store"),
        AuditArea::Analytics => words("Analytika", "Analytika", "Analytics"),
        AuditArea::Settings => words("Nastavení", "Nastavenia", "Settings"),
        AuditArea::Team => words("Tým", "Tím", "Staff"),
        AuditArea::Data => words(
            "Importy a exporty",
            "Importy a exporty",
            "Imports and exports",
        ),
        AuditArea::Assistant => words("Asistent", "Asistent", "Assistant"),
    }
}

fn deed(entry: &AuditEntry) -> Words {
    let record = entry.record.as_ref();
    let of_change = ["after", "before"]
        .iter()
        .find_map(|side| entry.diff.get(*side)?.get("kind")?.as_str());
    let article = of_change.map_or_else(
        || record.is_some_and(|r| r.page_kind == Some(PageKind::BlogPost)),
        |kind| kind == "blog_post",
    );
    let provider = entry
        .entity_id
        .as_deref()
        .is_some_and(|id| PROVIDER_IDS.contains(&id));
    let special = match entry.entity.as_str() {
        "page" if article => ARTICLES,
        "carrier_account" if provider => PROVIDERS,
        _ => &[],
    };
    let known = special
        .iter()
        .chain(DEEDS)
        .find(|(a, _)| *a == entry.action);
    known.map_or(OTHER, |(_, words)| *words)
}

fn subject(entry: &AuditEntry) -> Option<&str> {
    if let Some(record) = &entry.record {
        return Some(&record.label);
    }
    let diff = &entry.diff;
    let change = diff.get("after").filter(|v| v.is_object());
    let change = change.or_else(|| diff.get("before").filter(|v| v.is_object()));
    let named = change.unwrap_or(diff);
    ["name", "code", "from_path", "url", "filename", "email"]
        .iter()
        .find_map(|key| named.get(*key)?.as_str())
}

fn person(entry: &AuditEntry) -> Words {
    match entry.actor.as_str() {
        "platform" => words(
            "Provozovatel platformy",
            "Prevádzkovateľ platformy",
            "Platform operator",
        ),
        "stripe" => words("Stripe", "Stripe", "Stripe"),
        "payu" => words("PayU", "PayU", "PayU"),
        actor if actor == "seed" || actor.starts_with("system") => {
            words("Automaticky", "Automaticky", "Automatic")
        }
        _ => words(
            "Bývalý člen týmu",
            "Bývalý člen tímu",
            "A former team member",
        ),
    }
}

struct Line {
    entry: AuditEntry,
    person: String,
}

const COLUMNS: &[Column<Line>] = &[
    (
        words("Kdy", "Kedy", "When"),
        Value(|l| moment(Some(l.entry.at))),
    ),
    (
        words("Kdo", "Kto", "Who"),
        Value(|l| optional(Some(&l.person))),
    ),
    (
        words("Oblast", "Oblasť", "Area"),
        Word(|l| {
            let of =
                |(_, actions): &&(AuditArea, &[&str])| actions.contains(&l.entry.action.as_str());
            Ok(ACTIONS.iter().find(of).map_or(EMPTY, |(a, _)| area(*a)))
        }),
    ),
    (
        words("Co se stalo", "Čo sa stalo", "What happened"),
        Word(|l| Ok(deed(&l.entry))),
    ),
    (
        words("Čeho se to týká", "Čoho sa to týka", "What it is about"),
        Value(|l| optional(subject(&l.entry))),
    ),
];

pub fn file_name(locale: Locale) -> String {
    dated(FILE, locale)
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    request: &ActivityExport,
) -> Result<Vec<u8>, Error> {
    let matching = matching(&request.filter)?;
    let mut tx = tenant_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, &matching).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = entries(&mut tx, &matching, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|entry| entry.id);
        let last = batch.len() < BATCH;
        for entry in batch {
            let automatic = || person(&entry).text(request.locale).to_owned();
            sheet.push(&Line {
                person: entry.actor_email.clone().unwrap_or_else(automatic),
                entry,
            })?;
        }
        if last {
            break;
        }
    }
    audit::record(
        &mut tx,
        actor,
        "activity.exported",
        "activity",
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
    use crate::list_export::tests::admin_texts;

    fn block<'a>(texts: &'a str, name: &str, indent: &str) -> &'a str {
        let start = texts.find(&format!("\n{indent}{name}: {{")).expect(name);
        let end = texts[start..].find(&format!("\n{indent}}},")).expect(name);
        &texts[start..start + end]
    }

    #[test]
    fn every_action_has_the_sentence_the_admin_shows() {
        for (locale, texts) in admin_texts() {
            let log = block(texts, "audit", "  ");
            for (_, actions) in ACTIONS {
                for action in *actions {
                    let said = DEEDS.iter().find(|(name, _)| name == action);
                    let (_, words) = said.expect(action);
                    let quoted = format!("\"{}\"", words.text(locale));
                    let last = action.rsplit('.').next().unwrap();
                    let line = format!("{last}: {quoted}");
                    let wrapped = format!("{last}:\n");
                    assert!(
                        log.contains(&line) || (log.contains(&wrapped) && log.contains(&quoted)),
                        "{locale:?} {action}: {quoted}"
                    );
                }
            }
            for (action, words) in ARTICLES.iter().chain(PROVIDERS) {
                let quoted = format!("\"{}\"", words.text(locale));
                assert!(log.contains(&quoted), "{locale:?} {action}: {quoted}");
            }
        }
    }
}
