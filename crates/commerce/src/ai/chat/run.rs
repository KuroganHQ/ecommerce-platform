use std::ops::ControlFlow;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::ai::{AiError, Conversation, Failure, Pictures, Turn, Usage, user_content};
use platform::db::{TenantTx, tenant_tx};
use regex::Regex;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::tools::{self, Ctx};
use super::{AdminPage, Context, FEATURE, Prepared, ReplyError, stored, to_json};
use crate::ai::{Ai, Outcome, quota_state, record_usage_in, safe_text};
use crate::invoicing::prague;
use crate::reviews::plain_text;
use crate::staff;
use crate::tenancy::Role;

const SYSTEM: &str = include_str!("system.md");
const TASK: &str = "Answer the staff member's message.";
const REPLY_MAX: usize = 8_000;
const CHARS_PER_TOKEN: usize = 3;
const HISTORY_MESSAGES: i64 = 20;
const HISTORY_CHARS: usize = 24_000;
static LESS_THAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([\s\d=]|$)").unwrap_or_else(|_| unreachable!()));

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_turns: i32,
    pub max_tokens: i64,
    pub timeout: Duration,
    pub max_output_tokens: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_turns: 8,
            max_tokens: 200_000,
            timeout: Duration::from_secs(180),
            max_output_tokens: 8_000,
        }
    }
}

struct Pending {
    id: Uuid,
    conversation: Uuid,
    subject: String,
    position: i32,
    transcript: Vec<Value>,
    turns: i32,
    tokens: i64,
    started_at: DateTime<Utc>,
    prepared: Vec<Prepared>,
    links: Vec<AdminPage>,
}

enum Step {
    CallModel,
    RunTools(Vec<Value>),
    Answer(String),
}

fn next(transcript: &[Value]) -> Step {
    let Some(content) = transcript
        .last()
        .filter(|m| m["role"] == "assistant")
        .and_then(|m| m["content"].as_array())
    else {
        return Step::CallModel;
    };
    let turn = Turn {
        content: content.clone(),
        stop_reason: String::new(),
        usage: Usage::default(),
        model: String::new(),
    };
    let calls: Vec<Value> = turn.tool_uses().cloned().collect();
    if calls.is_empty() {
        Step::Answer(turn.text())
    } else {
        Step::RunTools(calls)
    }
}

pub async fn run(
    db: &PgPool,
    ai: &Ai,
    tenant: Uuid,
    id: Uuid,
    limits: Limits,
    last: bool,
) -> Result<Outcome, Error> {
    let result = drive(db, ai, tenant, id, limits, last).await;
    if result.is_err() && last {
        let mut tx = tenant_tx(db, tenant).await?;
        fail(&mut tx, id, ReplyError::Internal).await?;
        tx.commit().await?;
    }
    result
}

async fn drive(
    db: &PgPool,
    ai: &Ai,
    tenant: Uuid,
    id: Uuid,
    limits: Limits,
    last: bool,
) -> Result<Outcome, Error> {
    loop {
        let mut tx = tenant_tx(db, tenant).await?;
        let Some(reply) = load(&mut tx, id).await? else {
            return Ok(Outcome::Done);
        };
        let role = match staff::actor_role(&mut tx, &reply.subject).await {
            Ok(role) => role,
            Err(Error::Forbidden { .. }) => {
                fail(&mut tx, id, ReplyError::NotAMember).await?;
                tx.commit().await?;
                return Ok(Outcome::Done);
            }
            Err(e) => return Err(e),
        };
        match next(&reply.transcript) {
            Step::Answer(text) => {
                match answer_text(&text) {
                    Some(text) => finish(&mut tx, id, &text).await?,
                    None => fail(&mut tx, id, ReplyError::InvalidOutput).await?,
                }
                tx.commit().await?;
                return Ok(Outcome::Done);
            }
            Step::RunTools(calls) => {
                run_tools(&mut tx, ai, &reply, role, &calls).await?;
                tx.commit().await?;
            }
            Step::CallModel => {
                if let ControlFlow::Break(outcome) =
                    call_model(db, tx, ai, &reply, limits, last).await?
                {
                    return Ok(outcome);
                }
            }
        }
    }
}

async fn load(tx: &mut TenantTx, id: Uuid) -> Result<Option<Pending>, Error> {
    let row = sqlx::query!(
        r#"UPDATE ai_messages m SET started_at = coalesce(m.started_at, now())
           FROM ai_conversations c
           WHERE m.id = $1 AND m.status = 'pending' AND c.id = m.conversation_id
           RETURNING m.conversation_id, c.subject, m.position, m.transcript, m.turns, m.tokens,
                     m.started_at AS "started_at!", m.prepared, m.links"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|r| {
        Ok(Pending {
            id,
            conversation: r.conversation_id,
            subject: r.subject,
            position: r.position,
            transcript: stored(r.transcript)?,
            turns: r.turns,
            tokens: r.tokens,
            started_at: r.started_at,
            prepared: stored(r.prepared)?,
            links: stored(r.links)?,
        })
    })
    .transpose()
}

async fn finish(tx: &mut TenantTx, id: Uuid, text: &str) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE ai_messages SET status = 'done', content = $2 WHERE id = $1 AND status = 'pending'",
        id,
        text
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn fail(tx: &mut TenantTx, id: Uuid, error: ReplyError) -> Result<(), Error> {
    let code = to_json(&error)?;
    sqlx::query!(
        "UPDATE ai_messages SET status = 'failed', error = $2 WHERE id = $1 AND status = 'pending'",
        id,
        code.as_str()
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn answer_text(raw: &str) -> Option<String> {
    let text = plain_text(raw, true);
    if text.is_empty() || text.chars().count() > REPLY_MAX {
        return None;
    }
    text.lines()
        .all(|line| {
            let without_comparisons = LESS_THAN.replace_all(line, "-$1");
            line.is_empty() || safe_text(&without_comparisons, 1..=REPLY_MAX, "the reply").is_ok()
        })
        .then_some(text)
}

async fn run_tools(
    tx: &mut TenantTx,
    ai: &Ai,
    reply: &Pending,
    role: Role,
    calls: &[Value],
) -> Result<(), Error> {
    let mut ctx = Ctx {
        tx,
        ai,
        actor: &reply.subject,
        role,
        prepared: reply.prepared.clone(),
        links: reply.links.clone(),
    };
    let mut results = Vec::with_capacity(calls.len());
    for block in calls {
        results.push(tools::call(&mut ctx, block).await?);
    }
    let (prepared, links) = (to_json(&ctx.prepared)?, to_json(&ctx.links)?);
    sqlx::query!(
        "UPDATE ai_messages SET transcript = transcript || $2, prepared = $3, links = $4
         WHERE id = $1",
        reply.id,
        json!([{ "role": "user", "content": results }]),
        prepared,
        links
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn call_model(
    db: &PgPool,
    mut tx: TenantTx,
    ai: &Ai,
    reply: &Pending,
    limits: Limits,
    last: bool,
) -> Result<ControlFlow<Outcome>, Error> {
    let (id, tenant) = (reply.id, tx.tenant_id());
    let tool_defs = tools::definitions();
    let mut messages = history(&mut tx, reply).await?;
    messages.extend(reply.transcript.iter().cloned());
    let chars: usize = SYSTEM.len()
        + tool_defs.to_string().len()
        + messages.iter().map(|m| m.to_string().len()).sum::<usize>();
    let needs = i64::try_from(chars / CHARS_PER_TOKEN).unwrap_or(i64::MAX)
        + i64::from(limits.max_output_tokens);
    let left = (Utc::now() - reply.started_at)
        .to_std()
        .map_or(limits.timeout, |spent| limits.timeout.saturating_sub(spent));
    let (used, quota, _) = quota_state(&mut tx, ai).await?;
    let out_of_limits = reply.turns >= limits.max_turns
        || reply.tokens.saturating_add(needs) > limits.max_tokens
        || left.is_zero();
    let allowed = match &ai.client {
        _ if out_of_limits => Err(ReplyError::LimitReached),
        None => Err(ReplyError::Unavailable),
        Some(_) if used >= quota => Err(ReplyError::QuotaExceeded),
        Some(client) => Ok(client),
    };
    let client = match allowed {
        Ok(client) => client,
        Err(error) => {
            fail(&mut tx, id, error).await?;
            tx.commit().await?;
            return Ok(ControlFlow::Break(Outcome::Done));
        }
    };
    tx.commit().await?;

    let asked = ai.models.get(FEATURE);
    let conversation = Conversation {
        feature: FEATURE,
        model: asked,
        system: SYSTEM,
        tools: &tool_defs,
        messages: &messages,
        pictures: &Pictures::new(),
        max_tokens: limits.max_output_tokens,
        effort: "low",
    };
    let result = tokio::time::timeout(left, client.converse(&conversation)).await;

    let mut tx = tenant_tx(db, tenant).await?;
    let Ok(result) = result else {
        fail(&mut tx, id, ReplyError::LimitReached).await?;
        tx.commit().await?;
        return Ok(ControlFlow::Break(Outcome::Done));
    };
    let (usage, model) = match &result {
        Ok(t) => (t.usage, t.model.as_str()),
        Err(Failure { usage, model, .. }) => (*usage, model.as_str()),
    };
    let model = if model.is_empty() { asked } else { model };
    record_usage_in(&mut tx, ai, &reply.subject, FEATURE, model, &usage).await?;
    let error = match result {
        Ok(t)
            if matches!(
                t.stop_reason.as_str(),
                "end_turn" | "tool_use" | "stop_sequence"
            ) =>
        {
            let updated = sqlx::query!(
                "UPDATE ai_messages SET transcript = transcript || $2, turns = turns + 1,
                        tokens = tokens + $3
                 WHERE id = $1 AND status = 'pending' AND jsonb_array_length(transcript) = $4",
                id,
                json!([{ "role": "assistant", "content": t.content }]),
                i64::try_from(usage.total()).unwrap_or(i64::MAX),
                i32::try_from(reply.transcript.len()).unwrap_or(i32::MAX)
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            tx.commit().await?;
            let lost_to_another_run = updated == 0;
            return Ok(if lost_to_another_run {
                ControlFlow::Break(Outcome::Done)
            } else {
                ControlFlow::Continue(())
            });
        }
        Ok(_) => ReplyError::InvalidOutput,
        Err(f) => match f.error {
            AiError::Unavailable(reason) if !last => {
                tx.commit().await?;
                return Ok(ControlFlow::Break(Outcome::Retry(reason)));
            }
            AiError::Unavailable(_) | AiError::Rejected(_) => ReplyError::Unavailable,
            AiError::Refused => ReplyError::Refused,
            AiError::Truncated => ReplyError::Truncated,
            AiError::InvalidOutput(_) => ReplyError::InvalidOutput,
        },
    };
    fail(&mut tx, id, error).await?;
    tx.commit().await?;
    Ok(ControlFlow::Break(Outcome::Done))
}

async fn history(tx: &mut TenantTx, reply: &Pending) -> Result<Vec<Value>, Error> {
    let rows = sqlx::query!(
        r#"SELECT role, content AS "content!", context, created_at FROM ai_messages
           WHERE conversation_id = $1 AND position < $2 AND content IS NOT NULL
           ORDER BY position DESC LIMIT $3"#,
        reply.conversation,
        reply.position,
        HISTORY_MESSAGES
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut messages = Vec::with_capacity(rows.len());
    let mut chars = 0;
    for r in rows {
        chars += r.content.len();
        if !messages.is_empty() && chars > HISTORY_CHARS {
            break;
        }
        let content = if r.role == "user" {
            let context: Option<Context> = r.context.map(stored).transpose()?;
            user_content(
                TASK,
                &json!({
                    "message": r.content,
                    "open_page": context.as_ref().map(open_page),
                    "sent_on": prague::date(r.created_at).format("%Y-%m-%d, %A").to_string(),
                }),
            )
        } else {
            r.content
        };
        messages.push(json!({ "role": r.role, "content": content }));
    }
    while messages.last().is_some_and(|m| m["role"] == "assistant") {
        messages.pop();
    }
    messages.reverse();
    Ok(messages)
}

fn open_page(c: &Context) -> Value {
    match &c.record {
        None => json!({ "page": c.page }),
        Some(r) if c.page == AdminPage::Orders => {
            json!({ "page": c.page, "order_number": r.label })
        }
        Some(r) => json!({ "page": c.page, "id": r.id, "name": r.label }),
    }
}
