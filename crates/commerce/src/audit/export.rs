use platform::Error;
use platform::db::staff_snapshot;
use serde::Deserialize;
use serde_json::Value as Json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::words::{
    AD_PLATFORMS, ARTICLES, CONNECTIONS, DEEDS, DELETED, FLOWS, IMPORT_SOURCES, IMPORTS, PROVIDERS,
    VERSION,
};
use super::{ACTIONS, AuditArea, AuditEntry, AuditFilter, count, entries, matching};
use crate::audit;
use crate::content::PageKind;
use crate::list_export::Cell::{Value, Word};
use crate::list_export::{
    BATCH, Column, EMPTY, Sheet, Words, check_size, dated, language, moment, optional, words,
};
use crate::money::Locale;
use crate::notifications::admin::export::kind as email_kind;
use crate::orders::export::payment_method;
use crate::payments::MethodKind;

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
const RECORDS: [&str; 13] = [
    "api_key",
    "order",
    "product",
    "price_list",
    "campaign",
    "experiment",
    "page",
    "category",
    "review",
    "segment",
    "staff_member",
    "variant",
    "webhook_subscription",
];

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

fn filled<'a>(of: &'a Json, key: &str) -> Option<&'a str> {
    of.get(key)?.as_str().filter(|text| !text.is_empty())
}

fn translated(named: &Json, locale: Locale) -> Option<&str> {
    let object = |key| named.get(key).filter(|v| v.is_object());
    let names = object("name_i18n").or_else(|| object("title_i18n"));
    let translations = named.get("translations").and_then(Json::as_array);
    [locale.language(), "cs", "sk", "en"].iter().find_map(|l| {
        names.and_then(|names| filled(names, l)).or_else(|| {
            let own = translations?
                .iter()
                .find(|t| filled(t, "locale") == Some(*l))?;
            filled(own, "name").or_else(|| filled(own, "title"))
        })
    })
}

fn name_in_change(entry: &AuditEntry, locale: Locale) -> Option<String> {
    let diff = &entry.diff;
    let id = entry.entity_id.as_deref();
    let word = |names: &[(&str, Words)], key: Option<&str>| {
        let known = names.iter().find(|(name, _)| Some(*name) == key);
        known.map(|(_, words)| words.text(locale).to_owned())
    };
    match entry.entity.as_str() {
        "payment_method" => {
            let kind = MethodKind::parse(filled(diff, "kind")?).ok()?;
            return Some(payment_method(kind).text(locale).to_owned());
        }
        "ad_platform" => return word(AD_PLATFORMS, id),
        "heureka_account" => return Some(format!("Heureka.{}", id?)),
        "flow" => return word(FLOWS, id),
        "carrier_account" => return word(CONNECTIONS, id),
        "data_import" => return word(IMPORTS, filled(diff, "kind")),
        "import_run" => {
            let source = word(IMPORT_SOURCES, filled(diff, "source"));
            return source.or_else(|| filled(diff, "url").map(str::to_owned));
        }
        "email_template_text" => {
            let (name, tag) = id?.split_once(':')?;
            let spoken = language(tag, locale);
            let spoken = match locale {
                Locale::En => spoken,
                Locale::Cs | Locale::Sk => spoken.to_lowercase(),
            };
            return Some(format!("{} ({spoken})", email_kind(name).text(locale)));
        }
        "theme_revision" => {
            let number = diff.get("number")?.as_i64()?;
            return Some(
                VERSION
                    .text(locale)
                    .replace("{{number}}", &number.to_string()),
            );
        }
        "domain" | "checkout_origin" | "email_suppression" | "search_console" | "theme_github" => {
            return id.map(str::to_owned);
        }
        _ => {}
    }
    let change = |side| diff.get(side).filter(|v: &&Json| v.is_object());
    let named = change("after").or_else(|| change("before")).unwrap_or(diff);
    let plain = || {
        ["name", "code", "from_path", "url", "filename", "email"]
            .iter()
            .find_map(|key| filled(named, key))
    };
    translated(named, locale).or_else(plain).map(str::to_owned)
}

fn subject(entry: &AuditEntry, locale: Locale) -> Option<String> {
    let record = entry.record.as_ref().map(|r| r.label.clone());
    record
        .or_else(|| name_in_change(entry, locale))
        .or_else(|| {
            let gone = [".delete", ".deleted", ".remove", ".removed"]
                .iter()
                .any(|end| entry.action.ends_with(end));
            let missing = entry.entity_id.is_some() && !gone && RECORDS.contains(&&*entry.entity);
            missing.then(|| DELETED.text(locale).to_owned())
        })
}

const API_KEY: Words = words("API klíč", "API kľúč", "API key");

fn person(entry: &AuditEntry) -> Words {
    match entry.actor.as_str() {
        "platform" => words(
            "Provozovatel platformy",
            "Prevádzkovateľ platformy",
            "Platform operator",
        ),
        "stripe" => words("Stripe", "Stripe", "Stripe"),
        "payu" => words("PayU", "PayU", "PayU"),
        "github" => words("GitHub", "GitHub", "GitHub"),
        actor
            if actor == "seed"
                || ["system", "import:", "move:"]
                    .iter()
                    .any(|a| actor.starts_with(a)) =>
        {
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
    subject: Option<String>,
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
        Value(|l| optional(l.subject.as_deref())),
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
    let mut tx = staff_snapshot(db, tenant_id).await?;
    check_size(count(&mut tx, &matching).await?)?;
    let mut sheet = Sheet::new(COLUMNS, request.locale)?;
    let mut cursor = None;
    loop {
        let batch = entries(&mut tx, &matching, cursor, BATCH as i64).await?;
        cursor = batch.last().map(|entry| entry.id);
        let last = batch.len() < BATCH;
        for entry in batch {
            let automatic = || person(&entry).text(request.locale).to_owned();
            let key = entry.actor_key.as_ref();
            let key = key.map(|name| format!("{name} ({})", API_KEY.text(request.locale)));
            sheet.push(&Line {
                person: entry.actor_email.clone().or(key).unwrap_or_else(automatic),
                subject: subject(&entry, request.locale),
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
    use crate::list_export::tests::{admin_says, admin_texts};
    use serde_json::json;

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

    fn about(action: &str, entity: &str, id: Option<&str>, diff: Json) -> String {
        let entry = AuditEntry {
            id: Uuid::nil(),
            actor: "boss".to_owned(),
            actor_email: None,
            actor_key: None,
            action: action.to_owned(),
            entity: entity.to_owned(),
            entity_id: id.map(str::to_owned),
            record: None,
            diff,
            at: chrono::DateTime::UNIX_EPOCH,
        };
        subject(&entry, Locale::Sk).unwrap_or_default()
    }

    #[test]
    fn the_file_names_what_the_page_names() {
        let names = json!({ "cs": "Kurýr", "sk": "Kuriér" });
        let titles = json!([{ "locale": "cs", "title": "O nás" }, { "locale": "sk", "title": "" }]);
        for (action, entity, id, diff, expected) in [
            (
                "shipping_method.created",
                "shipping_method",
                None,
                json!({ "name_i18n": names }),
                "Kuriér",
            ),
            (
                "shipping_method.updated",
                "shipping_method",
                None,
                json!({ "after": { "name_i18n": { "en": "Courier" } } }),
                "Courier",
            ),
            (
                "page.deleted",
                "page",
                None,
                json!({ "before": { "translations": titles } }),
                "O nás",
            ),
            (
                "domain.added",
                "domain",
                Some("obchod.example"),
                json!({}),
                "obchod.example",
            ),
            (
                "checkout_origin.mode_switched",
                "checkout_origin",
                Some("pokladna.example"),
                json!({ "to": "isolated" }),
                "pokladna.example",
            ),
            (
                "email_suppression.add",
                "email_suppression",
                Some("jana@example.test"),
                json!({}),
                "jana@example.test",
            ),
            (
                "payment_method.configured",
                "payment_method",
                Some("m:cod"),
                json!({ "kind": "cod" }),
                "Dobierka",
            ),
            (
                "ad_platform.updated",
                "ad_platform",
                Some("sklik"),
                json!({}),
                "Sklik (Seznam)",
            ),
            (
                "heureka_account.updated",
                "heureka_account",
                Some("sk"),
                json!({}),
                "Heureka.sk",
            ),
            (
                "flows.configured",
                "flow",
                Some("abandoned_cart"),
                json!({}),
                "Opustený košík",
            ),
            (
                "carrier_account.updated",
                "carrier_account",
                Some("dpd_cz"),
                json!({}),
                "DPD",
            ),
            (
                "data_import.created",
                "data_import",
                None,
                json!({ "kind": "orders", "filename": "a.csv" }),
                "Staré objednávky",
            ),
            (
                "import.created",
                "import_run",
                None,
                json!({ "source": "google", "url": "https://a.example" }),
                "Google Merchant",
            ),
            (
                "import.created",
                "import_run",
                None,
                json!({ "source": "store", "url": "https://a.example" }),
                "https://a.example",
            ),
            (
                "email_text.update",
                "email_template_text",
                Some("order_confirmation:cs"),
                json!({}),
                "Potvrdenie objednávky (čeština)",
            ),
            (
                "theme.published",
                "theme_revision",
                Some("x"),
                json!({ "number": 7 }),
                "verzia 7",
            ),
            (
                "campaign.cancel",
                "campaign",
                Some("x"),
                json!({}),
                "(medzitým zmazané)",
            ),
            ("campaign.delete", "campaign", Some("x"), json!({}), ""),
            (
                "coupon.created",
                "coupon",
                None,
                json!({ "after": { "code": "JARO" } }),
                "JARO",
            ),
        ] {
            assert_eq!(about(action, entity, id, diff), expected, "{action}");
        }
    }

    #[test]
    fn the_names_are_the_words_of_the_admin() {
        let named = |section, indent: &str, suffix: &str, names: &[(&str, Words)]| {
            let keys = names.iter();
            keys.map(|(key, words)| (section, format!("{indent}{key}{suffix}"), *words))
                .collect::<Vec<_>>()
        };
        admin_says(
            &[
                named("adTracking", "  ", "", AD_PLATFORMS),
                named("flows", "kind_", "", FLOWS),
                named("modules", "", "_name", CONNECTIONS),
                named("data", "kind_", "", IMPORTS),
                vec![
                    ("audit", "deleted".to_owned(), DELETED),
                    ("audit", "version".to_owned(), VERSION),
                ],
            ]
            .concat(),
        );
        let admin = include_str!("../../../../apps/admin/src/lib/audit.ts");
        for (key, words) in IMPORT_SOURCES {
            assert!(admin.contains(&format!("{key}: \"{}\"", words.text(Locale::En))));
        }
    }
}
