//! Staff views of the mail pipeline (WP18, follow-ups of WP9): the sent-email log (bodies only
//! of non-sensitive mail: sign-in links and order links never leave the database), the
//! suppression list with audited add/remove, the tenant's email logo and the editable
//! subject/intro texts per template and language (§11.4).

pub mod export;

use chrono::{DateTime, NaiveDate, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::{LOCALES, SuppressionReason, Template, default_text, suppress};
use crate::list_filter::{check_text, check_values, days, names, page, page_size};
use crate::marketing::subscribers::like_pattern;
use crate::markets::invalid;
use crate::privacy::ERASED_EMAIL;

// ---------------------------------------------------------------------------------------
// Sent-email log

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Pending,
    Sending,
    Accepted,
    Uncertain,
    Failed,
}

impl MessageStatus {
    const ALL: [Self; 5] = [
        Self::Pending,
        Self::Sending,
        Self::Accepted,
        Self::Uncertain,
        Self::Failed,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Accepted => "accepted",
            Self::Uncertain => "uncertain",
            Self::Failed => "failed",
        }
    }
}

/// Which emails to list or export. Different fields combine with AND, the values of one field with
/// OR.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct MessageFilter {
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub status: Vec<MessageStatus>,
    /// `transactional` or `marketing`.
    pub stream: Option<String>,
    /// Any of these kinds of email, such as `order_confirmation`. In the query, repeat the key for
    /// each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub template: Vec<String>,
    /// Part of the recipient address, at most 100 characters.
    pub to: Option<String>,
    /// The first day the email was created on, in Czech/Slovak time.
    pub created_from: Option<NaiveDate>,
    /// The last day the email was created on (included), in Czech/Slovak time.
    pub created_to: Option<NaiveDate>,
}

impl MessageFilter {
    fn check(&self) -> Result<(), Error> {
        check_text(self.to.as_deref())?;
        check_values(&[self.status.len(), self.template.len()])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MessageSummary {
    pub id: Uuid,
    pub stream: String,
    pub template: String,
    pub to_email: String,
    pub locale: String,
    pub subject: String,
    pub status: String,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub accepted_at: Option<DateTime<Utc>>,
    /// When a `failed` message was given up; absent once its recipient is erased.
    pub failed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MessagePage {
    pub items: Vec<MessageSummary>,
    pub next_cursor: Option<Uuid>,
    /// All matching emails; only on the first page.
    pub total: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MessageDetail {
    #[serde(flatten)]
    pub summary: MessageSummary,
    /// `true` for sign-in/order links: the body is never shown.
    pub sensitive: bool,
    /// The HTML body (render it sandboxed); `None` for sensitive mail.
    pub html: Option<String>,
    pub text: Option<String>,
    pub list_unsubscribe: Option<String>,
}

macro_rules! matching_messages {
    ($row:ty, $select:literal, $filter:expr, $tail:literal $(, $arg:expr)*) => {{
        let filter: &MessageFilter = $filter;
        let (created_from, created_before) = days(filter.created_from, filter.created_to);
        sqlx::query_as!(
            $row,
            $select
                + " FROM email_messages
             WHERE (cardinality($1::text[]) = 0 OR status = ANY($1))
               AND ($2::text IS NULL OR stream = $2)
               AND (cardinality($3::text[]) = 0 OR template = ANY($3))
               AND ($4::text IS NULL OR to_email LIKE $4)
               AND ($5::timestamptz IS NULL OR created_at >= $5)
               AND ($6::timestamptz IS NULL OR created_at < $6) "
                + $tail,
            names(&filter.status, MessageStatus::as_str) as Vec<&str>,
            filter.stream,
            &filter.template,
            like_pattern(filter.to.as_deref()),
            created_from,
            created_before
            $(, $arg)*
        )
    }};
}

struct Matching {
    n: i64,
}

async fn count(tx: &mut TenantTx, filter: &MessageFilter) -> Result<i64, Error> {
    let counted = matching_messages!(Matching, "SELECT count(*) AS \"n!\"", filter, "");
    Ok(counted.fetch_one(&mut **tx).await?.n)
}

async fn rows(
    tx: &mut TenantTx,
    filter: &MessageFilter,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<Vec<MessageSummary>, Error> {
    let rows = matching_messages!(
        MessageSummary,
        "SELECT id, stream, template, to_email, locale, subject, status, attempts, last_error,
                created_at, accepted_at,
                CASE WHEN status = 'failed' AND to_email <> 'erased@erased.invalid'
                     THEN updated_at END AS failed_at",
        filter,
        "AND ($7::uuid IS NULL OR id < $7) ORDER BY id DESC LIMIT $8",
        cursor,
        limit
    );
    Ok(rows.fetch_all(&mut **tx).await?)
}

/// Newest first.
pub async fn list_messages(
    tx: &mut TenantTx,
    filter: &MessageFilter,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<MessagePage, Error> {
    let limit = page_size(limit)?;
    filter.check()?;
    let found = rows(tx, filter, cursor, limit + 1).await?;
    let (items, next_cursor) = page(found, limit, |m| m.id);
    Ok(MessagePage {
        items,
        next_cursor,
        total: match cursor {
            None => Some(count(tx, filter).await?),
            Some(_) => None,
        },
    })
}

pub async fn get_message(tx: &mut TenantTx, id: Uuid) -> Result<MessageDetail, Error> {
    let r = sqlx::query!(
        "SELECT id, stream, template, to_email, locale, subject, status, attempts, last_error,
                created_at, accepted_at,
                CASE WHEN status = 'failed' AND to_email <> $2 THEN updated_at END AS failed_at,
                sensitive, html, body_text, list_unsubscribe
         FROM email_messages WHERE id = $1",
        id,
        ERASED_EMAIL
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(MessageDetail {
        summary: MessageSummary {
            id: r.id,
            stream: r.stream,
            template: r.template,
            to_email: r.to_email,
            locale: r.locale,
            subject: r.subject,
            status: r.status,
            attempts: r.attempts,
            last_error: r.last_error,
            created_at: r.created_at,
            accepted_at: r.accepted_at,
            failed_at: r.failed_at,
        },
        sensitive: r.sensitive,
        html: if r.sensitive { None } else { r.html },
        text: if r.sensitive { None } else { r.body_text },
        list_unsubscribe: r.list_unsubscribe,
    })
}

// ---------------------------------------------------------------------------------------
// Suppressions

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Suppression {
    pub email: String,
    /// `bounce`, `complaint`, `ecomail_bounce` or `manual`.
    pub reason: String,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SuppressionFilter {
    /// Part of the address.
    pub q: Option<String>,
    /// `email` of the last row of the previous page.
    pub after: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SuppressionPage {
    pub items: Vec<Suppression>,
    pub next_after: Option<String>,
}

pub async fn list_suppressions(
    tx: &mut TenantTx,
    f: &SuppressionFilter,
) -> Result<SuppressionPage, Error> {
    let limit = f.limit.unwrap_or(50);
    if !(1..=100).contains(&limit) {
        return Err(invalid("invalid_limit", "limit must be between 1 and 100"));
    }
    let mut items = sqlx::query_as!(
        Suppression,
        "SELECT email, reason, note, created_at FROM email_suppressions
         WHERE ($1::text IS NULL OR email LIKE $1) AND ($2::text IS NULL OR email > $2)
         ORDER BY email LIMIT $3",
        like_pattern(f.q.as_deref()),
        f.after,
        limit + 1
    )
    .fetch_all(&mut **tx)
    .await?;
    let limit = usize::try_from(limit).unwrap_or(50);
    let more = items.len() > limit;
    items.truncate(limit);
    Ok(SuppressionPage {
        next_after: if more {
            items.last().map(|s| s.email.clone())
        } else {
            None
        },
        items,
    })
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SuppressionInput {
    pub email: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// Staff add a manual suppression (every stream), audited.
pub async fn add_suppression(
    tx: &mut TenantTx,
    actor: &str,
    input: &SuppressionInput,
) -> Result<Suppression, Error> {
    let email = crate::staff::normalize_email(&input.email)?;
    let note = input
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.chars().count() > 500) {
        return Err(invalid(
            "invalid_note",
            "note must be at most 500 characters",
        ));
    }
    suppress(tx, &email, SuppressionReason::Manual, note).await?;
    crate::audit::record(
        tx,
        actor,
        "email_suppression.add",
        "email_suppression",
        Some(&email),
        &json!({ "reason": "manual", "note": note }),
    )
    .await?;
    Ok(sqlx::query_as!(
        Suppression,
        "SELECT email, reason, note, created_at FROM email_suppressions WHERE email = $1",
        email
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// Staff remove a suppression (e.g. a mailbox that works again), audited with what it was.
pub async fn remove_suppression(tx: &mut TenantTx, actor: &str, email: &str) -> Result<(), Error> {
    let email = crate::staff::normalize_email(email)?;
    let removed = sqlx::query!(
        "DELETE FROM email_suppressions WHERE email = $1 RETURNING reason, note",
        email
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    crate::audit::record(
        tx,
        actor,
        "email_suppression.remove",
        "email_suppression",
        Some(&email),
        &json!({ "reason": removed.reason, "note": removed.note }),
    )
    .await?;
    Ok(())
}

/// One editable template text set in one language: the platform default and the tenant's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TemplateText {
    pub template: String,
    pub locale: String,
    pub default_subject: String,
    pub default_intro: String,
    /// The tenant's subject (`{shop}` and, for order mail, `{number}` are filled in).
    pub subject: Option<String>,
    /// The tenant's intro paragraph (`{shop}` is filled in).
    pub intro: Option<String>,
}

pub async fn texts(tx: &mut TenantTx) -> Result<Vec<TemplateText>, Error> {
    let rows = sqlx::query!("SELECT template, locale, subject, intro FROM email_template_texts")
        .fetch_all(&mut **tx)
        .await?;
    let mut out = Vec::new();
    for t in Template::EDITABLE {
        for locale in LOCALES {
            let custom = rows
                .iter()
                .find(|r| r.template == t.name() && r.locale == locale);
            out.push(TemplateText {
                template: t.name().to_owned(),
                locale: locale.to_owned(),
                default_subject: default_text(locale, &format!("{}.subject", t.name())),
                default_intro: default_text(locale, &format!("{}.intro", t.name())),
                subject: custom.and_then(|r| r.subject.clone()),
                intro: custom.and_then(|r| r.intro.clone()),
            });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TemplateTextInput {
    /// Empty or `null` = the platform default.
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub intro: Option<String>,
}

fn clean(v: Option<&String>, max: usize, what: &str) -> Result<Option<String>, Error> {
    let v = v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    if let Some(s) = &v
        && (s.chars().count() > max || s.chars().any(|c| c.is_control() && c != '\n'))
    {
        return Err(invalid(
            "invalid_text",
            format!("{what}: at most {max} characters, no control characters"),
        ));
    }
    Ok(v)
}

/// Sets (or, with both empty, resets) the tenant's texts of `template` in `locale`, audited.
pub async fn set_text(
    tx: &mut TenantTx,
    actor: &str,
    template: &str,
    locale: &str,
    input: &TemplateTextInput,
) -> Result<TemplateText, Error> {
    let t = Template::editable(template).ok_or(Error::NotFound)?;
    if !LOCALES.contains(&locale) {
        return Err(Error::NotFound);
    }
    let subject = clean(input.subject.as_ref(), 200, "subject")?;
    if subject.as_deref().is_some_and(|s| s.contains('\n')) {
        return Err(invalid("invalid_text", "subject: one line"));
    }
    let intro = clean(input.intro.as_ref(), 1000, "intro")?;
    if subject.is_none() && intro.is_none() {
        sqlx::query!(
            "DELETE FROM email_template_texts WHERE template = $1 AND locale = $2",
            t.name(),
            locale
        )
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query!(
            "INSERT INTO email_template_texts (tenant_id, template, locale, subject, intro)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (tenant_id, template, locale) DO UPDATE
                 SET subject = EXCLUDED.subject, intro = EXCLUDED.intro, updated_at = now()",
            tx.tenant_id(),
            t.name(),
            locale,
            subject,
            intro
        )
        .execute(&mut **tx)
        .await?;
    }
    crate::audit::record(
        tx,
        actor,
        "email_text.update",
        "email_template_text",
        Some(&format!("{}:{locale}", t.name())),
        &json!({ "subject": subject, "intro": intro }),
    )
    .await?;
    Ok(TemplateText {
        template: t.name().to_owned(),
        locale: locale.to_owned(),
        default_subject: default_text(locale, &format!("{}.subject", t.name())),
        default_intro: default_text(locale, &format!("{}.intro", t.name())),
        subject,
        intro,
    })
}
