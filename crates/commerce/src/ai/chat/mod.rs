pub(crate) mod fake;
pub mod pages;
pub mod run;
pub mod tools;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::queue::{self, NewJob};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

pub use pages::AdminPage;

use super::alt_text::QUEUE;
use super::fields::{Doc, EntityType};
use crate::id::new_id;
use crate::reviews::plain_text;
use crate::themes::ai_edit::cap;

pub const JOB: &str = "ai.chat";
pub const FEATURE: &str = "assistant_chat";
pub const MESSAGE_MAX: usize = 4_000;
const TITLE_MAX: usize = 80;
const LABEL_MAX: usize = 200;
const LIST_LIMIT: i64 = 50;
const MESSAGES_LIMIT: i64 = 100;
const PENDING_REPLY_EXPIRES_MINUTES: i32 = 15;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiChatNewMessage)]
pub struct NewMessage {
    /// 1-4000 characters of plain text.
    pub message: String,
    /// The admin page the message was written on.
    pub context: Option<NewContext>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiChatNewContext)]
pub struct NewContext {
    pub page: AdminPage,
    /// The open record, only on `products`, `categories`, `content_pages`, `blog`, `orders`
    /// (its id) and `menus` (its handle).
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = AiChatContext)]
pub struct Context {
    pub page: AdminPage,
    pub record: Option<Record>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = AiChatRecord)]
pub struct Record {
    pub id: String,
    /// Its name when the message was sent; an order's number.
    pub label: String,
}

/// A change waiting for the staff member's decision on its own endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[schema(as = AiChatPrepared)]
pub enum Prepared {
    /// `/admin/v1/ai/proposals/{id}`
    Proposal { id: Uuid },
    /// `/admin/v1/ai/bulk-plans/{id}`
    BulkPlan { id: Uuid },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = AiChatLink)]
pub struct Link {
    pub page: AdminPage,
    /// The page's path in the admin.
    pub path: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = AiChatError)]
pub enum ReplyError {
    #[serde(rename = "ai_quota_exceeded")]
    QuotaExceeded,
    #[serde(rename = "ai_unavailable")]
    Unavailable,
    #[serde(rename = "ai_refused")]
    Refused,
    #[serde(rename = "ai_truncated")]
    Truncated,
    #[serde(rename = "ai_invalid_output")]
    InvalidOutput,
    /// The reply used its turns, tokens or time.
    #[serde(rename = "ai_limit_reached")]
    LimitReached,
    #[serde(rename = "not_a_member")]
    NotAMember,
    #[serde(rename = "internal_error")]
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
#[schema(as = AiChatReply)]
pub enum Reply {
    /// Being written (a job): poll the conversation.
    Pending,
    /// Plain text; line breaks separate paragraphs and list items.
    Done {
        text: String,
    },
    Failed {
        error: ReplyError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
#[schema(as = AiChatMessage)]
pub enum Message {
    User {
        id: Uuid,
        text: String,
        context: Option<Context>,
        created_at: DateTime<Utc>,
    },
    Assistant {
        id: Uuid,
        reply: Reply,
        /// Also set on a failed reply that had prepared something.
        prepared: Vec<Prepared>,
        links: Vec<Link>,
        created_at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiChatConversationSummary)]
pub struct ConversationSummary {
    pub id: Uuid,
    /// The start of the first message.
    pub title: String,
    pub created_at: DateTime<Utc>,
    /// When the last message was sent.
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiChatConversation)]
pub struct Conversation {
    #[serde(flatten)]
    pub summary: ConversationSummary,
    /// The newest 100, oldest first.
    pub messages: Vec<Message>,
}

fn invalid(code: &'static str, detail: impl Into<String>) -> Error {
    Error::Validation {
        code,
        detail: detail.into(),
    }
}

fn stored<T: DeserializeOwned>(v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(|e| Error::Internal(format!("stored chat message: {e}")))
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, Error> {
    serde_json::to_value(v).map_err(|e| Error::Internal(e.to_string()))
}

async fn resolve_context(tx: &mut TenantTx, input: &NewContext) -> Result<Context, Error> {
    let unknown = |e: Error| match e {
        Error::NotFound => invalid("invalid_context", "context.id is not a record of this page"),
        e => e,
    };
    let page = input.page;
    let Some(id) = &input.id else {
        return Ok(Context { page, record: None });
    };
    let entity = match page {
        AdminPage::Products => EntityType::Product,
        AdminPage::Categories => EntityType::Category,
        AdminPage::ContentPages | AdminPage::Blog => EntityType::Page,
        AdminPage::Menus => EntityType::Menu,
        AdminPage::Orders => {
            let number = match Uuid::parse_str(id) {
                Ok(id) => {
                    sqlx::query_scalar!("SELECT number FROM orders WHERE id = $1", id)
                        .fetch_optional(&mut **tx)
                        .await?
                }
                Err(_) => None,
            };
            let label = number.ok_or(Error::NotFound).map_err(unknown)?.to_string();
            return Ok(Context {
                page,
                record: Some(Record {
                    id: id.clone(),
                    label,
                }),
            });
        }
        _ => return Err(unknown(Error::NotFound)),
    };
    let doc = Doc::load(tx, entity, id).await.map_err(unknown)?;
    Ok(Context {
        page,
        record: Some(Record {
            id: doc.id(),
            label: cap(doc.title().unwrap_or(id), LABEL_MAX),
        }),
    })
}

pub async fn start(
    tx: &mut TenantTx,
    subject: &str,
    input: &NewMessage,
) -> Result<Conversation, Error> {
    let id = new_id();
    let title = cap(&plain_text(&input.message, false), TITLE_MAX);
    if title.is_empty() {
        return Err(empty_message());
    }
    sqlx::query!(
        "INSERT INTO ai_conversations (id, tenant_id, subject, title) VALUES ($1, $2, $3, $4)",
        id,
        tx.tenant_id(),
        subject,
        title
    )
    .execute(&mut **tx)
    .await?;
    send(tx, subject, id, input).await
}

fn empty_message() -> Error {
    invalid(
        "invalid_message",
        format!("the message must be 1-{MESSAGE_MAX} characters"),
    )
}

pub async fn send(
    tx: &mut TenantTx,
    subject: &str,
    conversation: Uuid,
    input: &NewMessage,
) -> Result<Conversation, Error> {
    let text = plain_text(&input.message, true);
    if !(1..=MESSAGE_MAX).contains(&text.chars().count()) {
        return Err(empty_message());
    }
    sqlx::query_scalar!(
        "UPDATE ai_conversations SET updated_at = now() WHERE id = $1 AND subject = $2
         RETURNING id",
        conversation,
        subject
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    fail_expired(tx, conversation).await?;
    let context = match &input.context {
        Some(c) => Some(to_json(&resolve_context(tx, c).await?)?),
        None => None,
    };
    let last = sqlx::query_scalar!(
        r#"SELECT coalesce(max(position), 0) AS "n!" FROM ai_messages WHERE conversation_id = $1"#,
        conversation
    )
    .fetch_one(&mut **tx)
    .await?;
    let reply = new_id();
    let inserted = sqlx::query!(
        "INSERT INTO ai_messages (id, tenant_id, conversation_id, position, role, status)
         VALUES ($1, $2, $3, $4, 'assistant', 'pending')
         ON CONFLICT (tenant_id, conversation_id) WHERE status = 'pending' DO NOTHING",
        reply,
        tx.tenant_id(),
        conversation,
        last + 2
    )
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(Error::Conflict {
            code: "reply_pending",
            detail: "the assistant is still answering the previous message".into(),
        });
    }
    sqlx::query!(
        "INSERT INTO ai_messages (id, tenant_id, conversation_id, position, role, content, context)
         VALUES ($1, $2, $3, $4, 'user', $5, $6)",
        new_id(),
        tx.tenant_id(),
        conversation,
        last + 1,
        text,
        context
    )
    .execute(&mut **tx)
    .await?;
    let mut job = NewJob::new(JOB, json!({ "message_id": reply }));
    job.queue = QUEUE;
    job.tenant_id = Some(tx.tenant_id());
    job.max_attempts = 3;
    job.idempotency_key = Some(format!("{JOB}:{reply}"));
    queue::enqueue(&mut **tx, &job).await?;
    get(tx, subject, conversation).await
}

async fn fail_expired(tx: &mut TenantTx, conversation: Uuid) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE ai_messages SET status = 'failed', error = 'ai_limit_reached'
         WHERE conversation_id = $1 AND status = 'pending'
           AND created_at < now() - make_interval(mins => $2)",
        conversation,
        PENDING_REPLY_EXPIRES_MINUTES
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn list(tx: &mut TenantTx, subject: &str) -> Result<Vec<ConversationSummary>, Error> {
    Ok(sqlx::query_as!(
        ConversationSummary,
        "SELECT id, title, created_at, updated_at FROM ai_conversations
         WHERE subject = $1 ORDER BY updated_at DESC, id DESC LIMIT $2",
        subject,
        LIST_LIMIT
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn get(tx: &mut TenantTx, subject: &str, id: Uuid) -> Result<Conversation, Error> {
    let summary = sqlx::query_as!(
        ConversationSummary,
        "SELECT id, title, created_at, updated_at FROM ai_conversations
         WHERE id = $1 AND subject = $2",
        id,
        subject
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    fail_expired(tx, id).await?;
    let mut messages = sqlx::query!(
        "SELECT id, content, context, status, error, prepared, links, created_at
         FROM ai_messages WHERE conversation_id = $1 ORDER BY position DESC LIMIT $2",
        id,
        MESSAGES_LIMIT
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        let text = r.content.unwrap_or_default();
        let reply = match r.status.as_deref() {
            None => {
                return Ok(Message::User {
                    id: r.id,
                    text,
                    context: r.context.map(stored).transpose()?,
                    created_at: r.created_at,
                });
            }
            Some("pending") => Reply::Pending,
            Some("done") => Reply::Done { text },
            Some(_) => Reply::Failed {
                error: stored(json!(r.error))?,
            },
        };
        Ok(Message::Assistant {
            id: r.id,
            reply,
            prepared: stored(r.prepared)?,
            links: stored::<Vec<AdminPage>>(r.links)?
                .into_iter()
                .map(|page| Link {
                    page,
                    path: page.path(),
                })
                .collect(),
            created_at: r.created_at,
        })
    })
    .collect::<Result<Vec<_>, Error>>()?;
    messages.reverse();
    Ok(Conversation { summary, messages })
}
