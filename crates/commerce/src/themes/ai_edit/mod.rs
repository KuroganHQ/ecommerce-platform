//! AI theme editing (WP24, spec §12.3, A6): a merchant's prompt becomes a run; the worker's
//! agent loop edits an in-memory copy of the base revision's source through contract-bound
//! file tools ([`tools`]) and checks it through the WP23 builder (each `run_checks` is a
//! `change = 'ai'` revision built and gated in the sandbox). The loop runs outside the
//! sandbox and only exchanges files with it.
//!
//! Hard limits per run ([`Limits`]): model turns, check runs (1 + 3 repairs), tokens, cost,
//! wall clock, the tenant's monthly quota; cancellation is honoured between turns and while a
//! build is checked. The run keeps the transcript, the tool steps, the diff and the last check
//! report. The staff accepts a succeeded run (its final revision may then be published through
//! the normal WP23 path) or discards it; an unaccepted AI revision can never be published.
//!
//! See `docs/decisions/ai-theme-editing.md`.

mod chain;
pub mod fake;
mod page_data;
pub mod pictures;
pub mod tools;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::Error;
use platform::ai::{AiError, Client, Conversation, Failure, Picture, Pictures};
use platform::db::{TenantTx, tenant_tx};
use platform::queue::{self, NewJob};
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

pub use fake::agent as fake_agent;
pub use pictures::{RequestPicture, Uploaded};

use super::ThemeBuilder;
use super::archive::{self, Source};
use super::revisions::{
    Change, check_pages, create, fail_unfinished, revision_source, screenshot_names, shot_key,
    start_full_check,
};
use crate::ai::{self, Ai};
use crate::audit;
use crate::markets::invalid;
use crate::media::encode;

/// Worker job: run the agent loop of `{run_id}` (tenant job).
const QUICK_CHECK_TIMEOUT: Duration = Duration::from_secs(500);
pub const JOB: &str = "themes.ai_edit";
/// The queue AI runs are claimed from (the worker runs [`WORKER_LOOPS`] loops for it).
pub const QUEUE: &str = "themes-ai";
/// Concurrent AI runs per worker process. ponytail: a constant; make it configurable when
/// many shops edit at once.
pub const WORKER_LOOPS: usize = 2;
/// Metering key (`ai_usage.feature`) and fake-agent name.
pub const FEATURE: &str = "theme_edit";
const SYSTEM: &str = include_str!("system.md");
const TASK: &str = "Implement the merchant's request (`request` below) in this shop's theme. \
`locale` is the shop's main language; `pages` are real paths of this shop you can use in the \
functional check; `files` are the theme files you can edit (path and size in bytes).";
const FOLLOW_UP: &str = " This request continues an earlier edit. The files are the version that \
edit ended with, not the theme the shop serves. `earlier` are the requests that led to it, oldest \
first, with how each ended; `last_check` is the last check report among them. Keep what they \
asked for unless the new request changes it.";
const REFERENCES: &str = " The merchant attached the reference pictures named in `pictures`, shown \
below in that order.";
const FOR_TEST: &str = " The result is the new version in an A/B test against the theme the shop \
serves. `test_goal` is what it should improve; the test counts the visitors who buy. Make one clear \
change that serves the goal and does what the request describes, and leave everything else as it \
is, so that a difference in the result can come only from that change.";
const FULL_CHECK_FAILED: &str = "The full check of your final version did not pass. The reasons \
are in `failures`. Fix the cause, call `run_checks`, and stop again when it passes.";
const CHECK_FAILED: &str = "The check failed.";
const SPEED_NOTE: &str = "Your version passed every check. `notes` names pages that are over the \
speed target. If a small edit to your own change makes them faster, make it and call `run_checks`; \
otherwise change nothing. Then reply with the closing message for the merchant and mention the \
page. You are told this only once, and if the new version does not pass, this one stands.";
const LAST_SPEED_NOTE: &str = "Your version passed every check and stands. `notes` names pages \
that are over the speed target. No check run is left, so change nothing. Reply with the closing \
message for the merchant and mention the page.";
const MAX_PROMPT_CHARS: usize = 4_000;
const MAX_DIFF_BYTES: usize = 1_000_000;
/// Check failures handed back to the model (count, characters each).
const MAX_FAILURES: usize = 20;
const MAX_FAILURE_CHARS: usize = 1_500;
const EDITS: [&str; 3] = ["write_file", "replace_in_file", "delete_file"];

/// Hard limits of one run (spec §12.3: 25 tool turns, 3 check-repair cycles).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Model calls.
    pub max_turns: i32,
    /// `run_checks` builds: the first check plus 3 repairs.
    pub max_checks: i32,
    /// Tokens of all calls (input incl. cache reads/writes + output).
    pub max_tokens: i64,
    /// USD micros at the configured list prices.
    pub max_cost_micros: i64,
    /// Wall clock of the whole run, builds included.
    pub timeout: Duration,
    /// How often a running build and cancellation are polled.
    pub poll: Duration,
    /// `max_tokens` of one model turn (a turn may write whole files).
    pub max_output_tokens: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_turns: 25,
            max_checks: 4,
            max_tokens: 3_000_000,
            max_cost_micros: 8_000_000,
            timeout: Duration::from_secs(45 * 60),
            poll: Duration::from_secs(3),
            max_output_tokens: 32_000,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Runs (API side)

/// What the A/B test that a run builds the new version for should improve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[schema(as = AiThemeTestGoal)]
pub enum TestGoal {
    AddToCart,
    ReachCheckout,
    FindProducts,
    Other,
}

impl TestGoal {
    fn for_model(self) -> &'static str {
        match self {
            Self::AddToCart => "more visitors put a product in the cart",
            Self::ReachCheckout => "more visitors go on from the cart to the checkout",
            Self::FindProducts => "visitors find the right product faster",
            Self::Other => "what the request says",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiThemeNewRun)]
pub struct NewRun {
    /// What the merchant wants changed (1–4000 characters).
    pub prompt: String,
    /// The revision to start from; default: the active one. Must have passed the checks.
    pub base_revision_id: Option<Uuid>,
    /// The insight whose draft the run starts from; unknown or another shop's: 404.
    pub insight_id: Option<Uuid>,
    /// The run builds the new version of an A/B test with this goal.
    pub test_goal: Option<TestGoal>,
    /// A follow-up: the run to continue, from its last built or checked version, also when it
    /// failed. Not together with `base_revision_id`, `insight_id` or `test_goal`.
    pub continues_run_id: Option<Uuid>,
    /// Reference pictures, at most 3; one that expired, is unknown or another shop's:
    /// `ai_picture_missing`.
    #[serde(default)]
    pub pictures: Vec<RequestPicture>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiThemeRunSummary)]
pub struct RunSummary {
    pub id: Uuid,
    pub prompt: String,
    /// `queued`, `running`, `succeeded`, `unchanged`, `failed`, `cancelled`, `accepted` or `discarded`.
    pub status: String,
    pub cancel_requested: bool,
    /// The version the chain began with, which the diff is measured from.
    pub base_revision_id: Uuid,
    /// The run this one continues.
    pub continues_run_id: Option<Uuid>,
    /// The first run of the chain (its own id for a run that continues none).
    pub chain_id: Uuid,
    /// The reference pictures. A wish can be sent again with them until they expire.
    pub pictures: Vec<RequestPicture>,
    /// The latest checked revision (the one accept makes publishable).
    pub revision_id: Option<Uuid>,
    pub revision_number: Option<i32>,
    pub model: Option<String>,
    pub turns: i32,
    pub checks_run: i32,
    pub tokens: i64,
    pub cost_micros: i64,
    /// Why the run failed (`turn_limit: …`, `checks_failed: …`), empty otherwise.
    pub error: Option<String>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// The insight whose draft the run, or the first run of its chain, started from.
    pub insight_id: Option<Uuid>,
    /// The goal of the A/B test the run, or the first run of its chain, builds a version for.
    pub test_goal: Option<TestGoal>,
}

/// One tool call of the agent, as shown in the admin.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[schema(as = AiThemeStep)]
pub struct Step {
    pub at: DateTime<Utc>,
    /// `list_files`, `read_file`, `write_file`, `replace_in_file`, `delete_file`, `quick_check`,
    /// `run_checks`, `see_pages`, `page_data`, or `full_check` (started by the platform).
    pub tool: String,
    pub path: Option<String>,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiThemeRunLimits)]
pub struct RunLimits {
    pub max_turns: i32,
    pub max_checks: i32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiThemeRunDetail)]
pub struct RunDetail {
    pub run: RunSummary,
    /// The agent's closing message for the merchant.
    pub summary: Option<String>,
    pub steps: Vec<Step>,
    /// Unified diff from the base revision's source to the run's result.
    pub diff: Option<String>,
    /// The builder's report of the last check (`steps`, `failures`, …).
    #[schema(value_type = Option<Object>)]
    pub report: Option<Value>,
    pub limits: RunLimits,
}

struct Row {
    summary: RunSummary,
    summary_text: Option<String>,
    steps: Value,
    diff: Option<String>,
    report: Option<Value>,
    start_revision: Option<Uuid>,
}

macro_rules! select_run {
    ($tail:literal) => {
        concat!(
            "SELECT r.id, r.prompt, r.status, r.cancel_requested, r.base_revision_id,
                    r.revision_id, v.number AS revision_number, r.model, r.turns, r.checks_run,
                    r.tokens, r.cost_micros, r.error, r.created_by, r.created_at, r.updated_at,
                    r.finished_at, r.insight_id, r.summary, r.steps, r.diff, r.report,
                    r.continues_run_id, coalesce(r.chain_id, r.id) AS chain_id,
                    r.start_revision_id, r.pictures, r.test_goal
             FROM ai_theme_runs r LEFT JOIN theme_revisions v ON v.id = r.revision_id ",
            $tail
        )
    };
}

fn row(r: &sqlx::postgres::PgRow) -> Result<Row, sqlx::Error> {
    use sqlx::Row as _;
    Ok(Row {
        summary: RunSummary {
            id: r.try_get("id")?,
            prompt: r.try_get("prompt")?,
            status: r.try_get("status")?,
            cancel_requested: r.try_get("cancel_requested")?,
            base_revision_id: r.try_get("base_revision_id")?,
            continues_run_id: r.try_get("continues_run_id")?,
            chain_id: r.try_get("chain_id")?,
            pictures: serde_json::from_value(r.try_get("pictures")?).unwrap_or_default(),
            revision_id: r.try_get("revision_id")?,
            revision_number: r.try_get("revision_number")?,
            model: r.try_get("model")?,
            turns: r.try_get("turns")?,
            checks_run: r.try_get("checks_run")?,
            tokens: r.try_get("tokens")?,
            cost_micros: r.try_get("cost_micros")?,
            error: r.try_get("error")?,
            created_by: r.try_get("created_by")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
            finished_at: r.try_get("finished_at")?,
            insight_id: r.try_get("insight_id")?,
            test_goal: r.try_get("test_goal")?,
        },
        summary_text: r.try_get("summary")?,
        steps: r.try_get("steps")?,
        diff: r.try_get("diff")?,
        report: r.try_get("report")?,
        start_revision: r.try_get("start_revision_id")?,
    })
}

async fn fetch(tx: &mut TenantTx, id: Uuid, lock: bool) -> Result<Row, Error> {
    let sql = if lock {
        select_run!("WHERE r.id = $1 FOR UPDATE OF r")
    } else {
        select_run!("WHERE r.id = $1")
    };
    let r = sqlx::query(sql)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    Ok(row(&r)?)
}

pub(super) fn valid_prompt(prompt: &str) -> Result<&str, Error> {
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(invalid(
            "invalid_prompt",
            format!("describe the change in 1 to {MAX_PROMPT_CHARS} characters"),
        ));
    }
    Ok(prompt)
}

/// Starts a run: validates the prompt, the pictures and where it starts, checks the AI quota,
/// queues the agent loop.
pub async fn start(
    tx: &mut TenantTx,
    storage: &Storage,
    ai: &Ai,
    actor: &str,
    input: &NewRun,
) -> Result<RunSummary, Error> {
    let prompt = valid_prompt(&input.prompt)?;
    ai::ensure_quota(tx, ai).await?;
    let origin = chain::origin(tx, input).await?;
    pictures::validate(storage, tx.tenant_id(), &input.pictures).await?;
    let follows = origin.follows.as_ref();
    let id = Uuid::now_v7();
    // One active run per tenant: the partial unique index decides, also for concurrent starts.
    let inserted = sqlx::query!(
        "INSERT INTO ai_theme_runs (id, tenant_id, base_revision_id, prompt, created_by,
                                    insight_id, continues_run_id, chain_id, start_revision_id,
                                    pictures, test_goal)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (tenant_id) WHERE status IN ('queued', 'running') DO NOTHING",
        id,
        tx.tenant_id(),
        origin.base,
        prompt,
        actor,
        origin.insight,
        follows.map(|f| f.run),
        follows.map(|f| f.chain),
        follows.map(|f| f.start),
        serde_json::to_value(&input.pictures).unwrap_or_default(),
        origin.test_goal as Option<TestGoal>
    )
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Err(Error::Conflict {
            code: "ai_run_in_progress",
            detail: "an AI edit is already running for this shop; wait for it or cancel it".into(),
        });
    }
    let mut job = NewJob::new(JOB, json!({ "run_id": id }));
    // Own queue with its own worker loops: a run waits minutes for builds, which run on the
    // default queue, so runs must never hold the slots those builds need.
    job.queue = QUEUE;
    job.tenant_id = Some(tx.tenant_id());
    // A second attempt only marks a run whose worker died as interrupted (never re-spends).
    job.max_attempts = 2;
    job.idempotency_key = Some(format!("theme-ai:{id}"));
    queue::enqueue(&mut **tx, &job).await?;
    audit::record(
        tx,
        actor,
        "theme.ai_run_started",
        "ai_theme_run",
        Some(&id.to_string()),
        &json!({ "base_revision_id": origin.base, "continues_run_id": input.continues_run_id }),
    )
    .await?;
    Ok(fetch(tx, id, false).await?.summary)
}

/// The newest 50 runs.
pub async fn list(tx: &mut TenantTx) -> Result<Vec<RunSummary>, Error> {
    let rows = sqlx::query(select_run!("ORDER BY r.id DESC LIMIT 50"))
        .fetch_all(&mut **tx)
        .await?;
    rows.iter()
        .map(|r| Ok(row(r)?.summary))
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

pub async fn detail(tx: &mut TenantTx, id: Uuid) -> Result<RunDetail, Error> {
    let r = fetch(tx, id, false).await?;
    let limits = Limits::default();
    Ok(RunDetail {
        run: r.summary,
        summary: r.summary_text,
        steps: serde_json::from_value(r.steps).unwrap_or_default(),
        diff: r.diff,
        report: r.report,
        limits: RunLimits {
            max_turns: limits.max_turns,
            max_checks: limits.max_checks,
        },
    })
}

/// A queued run is cancelled at once; a running one stops at its next turn or build poll.
pub async fn cancel(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<RunSummary, Error> {
    let r = fetch(tx, id, true).await?;
    match r.summary.status.as_str() {
        "queued" => {
            sqlx::query!(
                "UPDATE ai_theme_runs SET status = 'cancelled', cancel_requested = true,
                        finished_at = now(), updated_at = now() WHERE id = $1",
                id
            )
            .execute(&mut **tx)
            .await?;
        }
        "running" => {
            sqlx::query!(
                "UPDATE ai_theme_runs SET cancel_requested = true, updated_at = now() WHERE id = $1",
                id
            )
            .execute(&mut **tx)
            .await?;
        }
        other => return Err(transition(other, "cancelled")),
    }
    audit::record(
        tx,
        actor,
        "theme.ai_run_cancelled",
        "ai_theme_run",
        Some(&id.to_string()),
        &json!({}),
    )
    .await?;
    Ok(fetch(tx, id, false).await?.summary)
}

fn transition(from: &str, to: &str) -> Error {
    Error::Conflict {
        code: "invalid_transition",
        detail: format!("the AI edit is {from}; it cannot be {to}"),
    }
}

/// The staff reviewed the diff and report: the run's final (ready) revision may be published.
pub async fn accept(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<RunSummary, Error> {
    let r = fetch(tx, id, true).await?;
    if r.summary.status != "succeeded" {
        return Err(transition(&r.summary.status, "accepted"));
    }
    let revision = r.summary.revision_id.ok_or(Error::Internal(
        "succeeded AI run without a revision".into(),
    ))?;
    let status = sqlx::query_scalar!("SELECT status FROM theme_revisions WHERE id = $1", revision)
        .fetch_one(&mut **tx)
        .await?;
    if status != "ready" {
        return Err(Error::Conflict {
            code: "revision_not_ready",
            detail: format!("the checked revision is {status}"),
        });
    }
    sqlx::query!(
        "UPDATE ai_theme_runs SET status = 'accepted', updated_at = now() WHERE id = $1",
        id
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "theme.ai_run_accepted",
        "ai_theme_run",
        Some(&id.to_string()),
        &json!({ "revision_id": revision }),
    )
    .await?;
    Ok(fetch(tx, id, false).await?.summary)
}

pub(crate) async fn accepted_revision(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
) -> Result<Uuid, Error> {
    let run = fetch(tx, id, true).await?.summary;
    let run = if run.status == "accepted" {
        run
    } else {
        accept(tx, actor, id).await?
    };
    run.revision_id
        .ok_or_else(|| Error::Internal("accepted AI run without a revision".into()))
}

/// The staff does not want the change: its revisions stay unpublishable.
pub async fn discard(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<RunSummary, Error> {
    let r = fetch(tx, id, true).await?;
    if r.summary.status != "succeeded" {
        return Err(transition(&r.summary.status, "discarded"));
    }
    sqlx::query!(
        "UPDATE ai_theme_runs SET status = 'discarded', updated_at = now() WHERE id = $1",
        id
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "theme.ai_run_discarded",
        "ai_theme_run",
        Some(&id.to_string()),
        &json!({}),
    )
    .await?;
    Ok(fetch(tx, id, false).await?.summary)
}

// ---------------------------------------------------------------------------------------
// Diffs

/// Unified diff of two theme sources (text files line by line, binaries by size).
pub fn diff(old: &BTreeMap<String, Vec<u8>>, new: &BTreeMap<String, Vec<u8>>) -> String {
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort();
    paths.dedup();
    let mut out = String::new();
    for path in paths {
        let (a, b) = (old.get(path), new.get(path));
        if a == b {
            continue;
        }
        fn text(f: Option<&Vec<u8>>) -> Option<&str> {
            match f {
                None => Some(""),
                Some(bytes) => std::str::from_utf8(bytes)
                    .ok()
                    .filter(|t| !t.contains('\0')),
            }
        }
        let (from, to) = (
            if a.is_some() {
                format!("a/{path}")
            } else {
                "/dev/null".into()
            },
            if b.is_some() {
                format!("b/{path}")
            } else {
                "/dev/null".into()
            },
        );
        match (text(a), text(b)) {
            (Some(x), Some(y)) => {
                let d = similar::TextDiff::configure()
                    .timeout(Duration::from_secs(1))
                    .diff_lines(x, y);
                out.push_str(
                    &d.unified_diff()
                        .context_radius(3)
                        .header(&from, &to)
                        .to_string(),
                );
            }
            _ => out.push_str(&format!(
                "Binary file {path}: {} → {} bytes\n",
                a.map_or(0, Vec::len),
                b.map_or(0, Vec::len)
            )),
        }
        if out.len() > MAX_DIFF_BYTES {
            let mut cut = MAX_DIFF_BYTES;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
            out.push_str("\n… diff truncated\n");
            break;
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RevisionDiff {
    /// The revision compared against (the parent), if any.
    pub base_revision_id: Option<Uuid>,
    pub diff: String,
}

/// What a revision changed compared to its parent (empty diff for the first revision).
pub async fn revision_diff(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
) -> Result<RevisionDiff, Error> {
    let parent = sqlx::query_scalar!("SELECT parent_id FROM theme_revisions WHERE id = $1", id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    let new = revision_source(tx, storage, id).await?;
    let old = match parent {
        Some(p) => revision_source(tx, storage, p).await?,
        None => new.clone(),
    };
    Ok(RevisionDiff {
        base_revision_id: parent,
        diff: diff(&old.files, &new.files),
    })
}

// ---------------------------------------------------------------------------------------
// The agent loop (worker)

/// How the loop ended.
#[derive(Debug)]
enum End {
    /// The model stopped with a message for the merchant.
    Stopped(String),
    Failed(&'static str, String),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Failed,
    Fast,
    Full,
}

#[derive(Clone)]
struct Checked {
    files: BTreeMap<String, Vec<u8>>,
    revision: Uuid,
    number: i32,
    verdict: Verdict,
    report: Value,
    outcome: tools::Outcome,
}

struct Passed {
    checked: Checked,
    summary: String,
}

struct Agent<'a> {
    db: &'a PgPool,
    storage: &'a Storage,
    ai: &'a Ai,
    builder: Option<&'a ThemeBuilder>,
    tenant: Uuid,
    id: Uuid,
    actor: String,
    prompt: String,
    base_revision: Uuid,
    limits: Limits,
    started: Instant,
    base: BTreeMap<String, Vec<u8>>,
    started_from: BTreeMap<String, Vec<u8>>,
    files: BTreeMap<String, Vec<u8>>,
    messages: Vec<Value>,
    shown: BTreeSet<String>,
    told: BTreeMap<String, Vec<u8>>,
    /// Each is read once: the API refuses a history that changed since the last turn.
    pictures: Pictures,
    steps: Vec<Step>,
    turns: i32,
    checks_run: i32,
    tokens: i64,
    cost: i64,
    model: Option<String>,
    last_check: Option<Checked>,
    passed: Option<Passed>,
}

/// Runs the agent loop of a run (the `themes.ai_edit` job). Errors are infrastructure trouble
/// (database, storage); everything the model or the gates do ends the run with a status.
pub async fn run(
    db: &PgPool,
    storage: &Storage,
    ai: &Ai,
    builder: Option<&ThemeBuilder>,
    tenant: Uuid,
    id: Uuid,
    limits: Limits,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let r = fetch(&mut tx, id, true).await?;
    match r.summary.status.as_str() {
        "queued" => {}
        "running" => {
            // The worker that ran it died (the job was retried): never resume and re-spend.
            finish_failed(
                &mut tx,
                id,
                "interrupted: the worker stopped during the run; start it again",
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
        _ => return Ok(()),
    }
    sqlx::query!(
        "UPDATE ai_theme_runs SET status = 'running', updated_at = now() WHERE id = $1",
        id
    )
    .execute(&mut *tx)
    .await?;
    let base = revision_source(&mut tx, storage, r.summary.base_revision_id).await?;
    let source = match r.start_revision {
        Some(start) => revision_source(&mut tx, storage, start).await?,
        None => base.clone(),
    };
    let history = match r.summary.continues_run_id {
        Some(run) => Some(chain::history(&mut tx, run).await?),
        None => None,
    };
    let pages = check_pages(&mut tx).await?;
    let locale =
        sqlx::query_scalar!("SELECT default_locale FROM markets ORDER BY created_at LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;

    let mut task = TASK.to_owned();
    let mut data = json!({
        "request": r.summary.prompt,
        "locale": locale,
        "pages": pages,
        "files": tools::list(&source.files, "").content,
    });
    if let Some((earlier, last_check)) = history {
        task.push_str(FOLLOW_UP);
        data["earlier"] = earlier;
        data["last_check"] = last_check;
    }
    if let Some(goal) = r.summary.test_goal {
        task.push_str(FOR_TEST);
        data["test_goal"] = json!(goal.for_model());
    }
    let chosen = &r.summary.pictures;
    let references: Vec<String> = chosen
        .iter()
        .map(|p| pictures::key(tenant, p.id).to_string())
        .collect();
    let content = if references.is_empty() {
        json!(platform::ai::user_content(&task, &data))
    } else {
        task.push_str(REFERENCES);
        data["pictures"] = chosen.iter().map(|p| p.name.as_str()).collect();
        let text = platform::ai::user_content(&task, &data);
        std::iter::once(json!({ "type": "text", "text": text }))
            .chain(references.iter().map(|key| platform::ai::picture_ref(key)))
            .collect()
    };
    let first = json!({ "role": "user", "content": content });
    let mut agent = Agent {
        db,
        storage,
        ai,
        builder,
        tenant,
        id,
        actor: r.summary.created_by,
        prompt: r.summary.prompt,
        base_revision: r.summary.base_revision_id,
        limits,
        started: Instant::now(),
        base: base.files,
        started_from: source.files.clone(),
        files: source.files,
        messages: vec![first],
        shown: references.into_iter().collect(),
        told: BTreeMap::new(),
        pictures: Pictures::new(),
        steps: Vec::new(),
        turns: 0,
        checks_run: 0,
        tokens: 0,
        cost: 0,
        model: None,
        last_check: None,
        passed: None,
    };
    let end = match ai.client.clone() {
        Some(client) => agent.run_loop(&client).await?,
        None => End::Failed("ai_unavailable", "AI is not configured".into()),
    };
    agent.finish(end).await
}

async fn finish_failed(tx: &mut TenantTx, id: Uuid, error: &str) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE ai_theme_runs SET status = 'failed', error = $2, finished_at = now(),
                updated_at = now() WHERE id = $1",
        id,
        error
    )
    .execute(&mut **tx)
    .await?;
    fail_unfinished(tx, id).await
}

fn failures(report: &Value) -> Vec<String> {
    report["failures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(MAX_FAILURES)
        .map(|f| cap(f, MAX_FAILURE_CHARS))
        .collect()
}

fn check_outcome(passed: bool, revision: i32, report: &Value) -> tools::Outcome {
    let content = json!({
        "status": if passed { "passed" } else { "failed" },
        "revision": revision,
        "failures": failures(report),
        "notes": speed_notes(report),
    })
    .to_string();
    if passed {
        tools::Outcome::ok(content)
    } else {
        tools::Outcome::err(content)
    }
}

fn only_pages(mut out: tools::Outcome, pages: &[String]) -> tools::Outcome {
    out.picture_keys.retain(|key| {
        let name = key.rsplit('/').next().unwrap_or_default();
        pages.iter().any(|page| name.starts_with(page.as_str()))
    });
    out
}

async fn read_picture(storage: &Storage, key: &str) -> Result<Picture, String> {
    let stored = storage.private.get(&Path::from(key)).await;
    let data = match stored {
        Ok(found) => found.bytes().await.map_err(|e| e.to_string())?,
        Err(e) => return Err(e.to_string()),
    };
    let image = encode::verify(&data).map_err(|e| e.detail())?;
    Ok(Picture {
        media_type: image.mime,
        width: image.width,
        height: image.height,
        data: data.to_vec(),
    })
}

fn failure_code(e: &AiError) -> &'static str {
    match e {
        AiError::Unavailable(_) | AiError::Rejected(_) => "ai_unavailable",
        AiError::Refused => "ai_refused",
        AiError::Truncated => "ai_truncated",
        AiError::InvalidOutput(_) => "ai_invalid_output",
    }
}

fn speed_notes(checks: &Value) -> Vec<String> {
    checks["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| step["pages"].as_array())
        .flatten()
        .filter_map(|page| {
            Some(format!(
                "{}: LCP {} ms is over the target of {} ms, within the LCP limit",
                page["path"].as_str()?,
                page["lcp_ms"].as_i64()?,
                page["missed_lcp_target_ms"].as_i64()?
            ))
        })
        .collect()
}

pub(crate) fn cap(s: &str, chars: usize) -> String {
    if s.chars().count() <= chars {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

impl Agent<'_> {
    async fn run_loop(&mut self, client: &Client) -> Result<End, Error> {
        let tool_defs = tools::definitions();
        loop {
            if let Some(end) = self.interrupted().await? {
                return Ok(end);
            }
            if self.turns >= self.limits.max_turns {
                return Ok(End::Failed(
                    "turn_limit",
                    format!(
                        "the agent used all {} turns without finishing",
                        self.limits.max_turns
                    ),
                ));
            }
            if self.tokens >= self.limits.max_tokens || self.cost >= self.limits.max_cost_micros {
                return Ok(End::Failed(
                    "budget",
                    "the run used its token/cost budget".into(),
                ));
            }
            {
                let mut tx = tenant_tx(self.db, self.tenant).await?;
                let (used, quota, _) = ai::quota_state(&mut tx, self.ai).await?;
                tx.commit().await?;
                if used >= quota {
                    return Ok(End::Failed(
                        "ai_quota_exceeded",
                        "the monthly AI allowance of this shop is used up".into(),
                    ));
                }
            }
            self.read_pictures().await;
            // Reserve the worst case of this call (estimated input + the output allowance) within
            // the remaining token and cost budget; shrink the allowance to fit.
            let Some(max_tokens) = self.output_allowance(&tool_defs) else {
                return Ok(End::Failed(
                    "budget",
                    "the run used its token/cost budget".into(),
                ));
            };
            let conversation = Conversation {
                feature: FEATURE,
                model: &self.ai.theme_model,
                system: SYSTEM,
                tools: &tool_defs,
                messages: &self.messages,
                pictures: &self.pictures,
                max_tokens,
                effort: "high",
            };
            // The call is bounded by the run's deadline and stops on cancellation.
            let result = tokio::select! {
                r = client.converse(&conversation) => r,
                end = self.watch() => {
                    let end = end?;
                    self.save().await?;
                    return Ok(end);
                }
            };
            let (usage, model) = match &result {
                Ok(t) => (t.usage, t.model.clone()),
                Err(Failure { usage, model, .. }) => (*usage, model.clone()),
            };
            let model = if model.is_empty() {
                self.ai.theme_model.clone()
            } else {
                model
            };
            self.cost += ai::record_usage(
                self.db,
                self.ai,
                self.tenant,
                &self.actor,
                FEATURE,
                &model,
                &usage,
            )
            .await?;
            self.tokens += i64::try_from(usage.total()).unwrap_or(i64::MAX);
            self.turns += 1;
            self.model = Some(model);
            let turn = match result {
                Ok(t) => t,
                Err(f) => {
                    self.save().await?;
                    return Ok(End::Failed(failure_code(&f.error), f.error.to_string()));
                }
            };
            self.messages
                .push(json!({ "role": "assistant", "content": turn.content }));
            // Checkpoint before any side effect: a crash keeps the evidence.
            self.save().await?;
            if self.tokens > self.limits.max_tokens || self.cost > self.limits.max_cost_micros {
                return Ok(End::Failed(
                    "budget",
                    "the run used its token/cost budget".into(),
                ));
            }
            let calls: Vec<Value> = turn.tool_uses().cloned().collect();
            if turn.stop_reason != "tool_use" || calls.is_empty() {
                match self.stopped(turn.text()).await? {
                    ControlFlow::Break(end) => return Ok(end),
                    ControlFlow::Continue(message) => {
                        self.messages
                            .push(json!({ "role": "user", "content": message }));
                        self.save().await?;
                        continue;
                    }
                }
            }
            // Every tool_use gets its result, all in one user message.
            let mut results = Vec::with_capacity(calls.len());
            let mut ended = None;
            let mut edit_failed = false;
            for call in &calls {
                let name = call["name"].as_str().unwrap_or_default();
                let input = &call["input"];
                let out = if ended.is_some() {
                    tools::Outcome::err("not run: the run is stopping")
                } else if edit_failed && ["run_checks", "quick_check"].contains(&name) {
                    tools::Outcome::err("not run: an edit before it in this turn failed")
                } else {
                    match self.use_tool(name, input).await? {
                        Ok(out) => out,
                        Err(end) => {
                            ended = Some(end);
                            tools::Outcome::err("not run: the run is stopping")
                        }
                    }
                };
                edit_failed |= out.is_error && EDITS.contains(&name);
                self.step(name, input["path"].as_str(), &out);
                results.push(self.tool_result(&call["id"], out));
            }
            self.messages
                .push(json!({ "role": "user", "content": results }));
            self.save().await?;
            if let Some(end) = ended {
                return Ok(end);
            }
            if self.checks_run >= self.limits.max_checks
                && self
                    .last_check
                    .as_ref()
                    .is_some_and(|c| c.verdict == Verdict::Failed)
            {
                return Ok(self.repair_limit());
            }
        }
    }

    async fn use_tool(
        &mut self,
        name: &str,
        input: &Value,
    ) -> Result<Result<tools::Outcome, End>, Error> {
        let answered = match name {
            "run_checks" => match tools::page_to_check(input) {
                Ok(page) => {
                    let checked = self.check_changes().await?;
                    return Ok(checked.map(|out| only_pages(out, &page)));
                }
                Err(refused) => Err(refused),
            },
            "quick_check" => return self.quick_check().await,
            "see_pages" => tools::pages_to_see(input).and_then(|pages| self.see_pages(&pages)),
            "page_data" => tools::page_data(input),
            "read_file" | "write_file" => Ok(self.read_or_write(name, input)),
            _ => Ok(tools::run(&mut self.files, name, input)),
        };
        Ok(Ok(answered.unwrap_or_else(|refused| refused)))
    }

    fn read_or_write(&mut self, name: &str, input: &Value) -> tools::Outcome {
        let path = input["path"].as_str().unwrap_or_default();
        let now = self.files.get(path);
        if name == "read_file" && now.is_some() && self.told.get(path) == now {
            return tools::Outcome::ok(format!(
                "You have this file already: {path} is as you read or wrote it last."
            ));
        }
        let out = tools::run(&mut self.files, name, input);
        if let Some(text) = self.files.get(path).filter(|_| !out.is_error) {
            self.told.insert(path.to_owned(), text.clone());
        }
        out
    }

    fn see_pages(&self, pages: &[String]) -> Result<tools::Outcome, tools::Outcome> {
        let no_pictures = || tools::Outcome::err("no checked version has pictures of these pages");
        let last = self.last_check.as_ref().ok_or_else(no_pictures)?;
        let seen = tools::Outcome {
            picture_keys: last.outcome.picture_keys.clone(),
            ..tools::Outcome::ok(format!("Version {}", last.number))
        };
        let seen = only_pages(seen, pages);
        if seen.picture_keys.is_empty() {
            return Err(no_pictures());
        }
        Ok(seen)
    }

    fn tool_result(&mut self, id: &Value, out: tools::Outcome) -> Value {
        let (new, known): (Vec<&String>, Vec<&String>) = out
            .picture_keys
            .iter()
            .partition(|key| self.shown.insert((*key).clone()));
        let is_error = out.is_error && new.is_empty();
        let content = if out.picture_keys.is_empty() {
            json!(out.content)
        } else {
            let names = |keys: &[&String]| {
                let names = keys
                    .iter()
                    .filter_map(|key| key.rsplit('/').next()?.strip_suffix(".png"));
                names.collect::<Vec<_>>().join(", ")
            };
            let mut told = Vec::new();
            if !known.is_empty() {
                told.push(format!("You already have {}.", names(&known)));
            }
            if !new.is_empty() {
                told.push(format!(
                    "Pictures of this version, in this order: {}.",
                    names(&new)
                ));
            }
            let result = if out.is_error {
                format!("{CHECK_FAILED}\n{}", out.content)
            } else {
                out.content
            };
            let mut blocks = vec![
                json!({ "type": "text", "text": result }),
                json!({ "type": "text", "text": told.join(" ") }),
            ];
            blocks.extend(new.into_iter().map(|key| platform::ai::picture_ref(key)));
            json!(blocks)
        };
        json!({
            "type": "tool_result",
            "tool_use_id": id,
            "content": content,
            "is_error": is_error,
        })
    }

    async fn read_pictures(&mut self) {
        for key in &self.shown {
            if self.pictures.contains_key(key) {
                continue;
            }
            let picture = match read_picture(self.storage, key).await {
                Ok(picture) => Some(picture),
                Err(error) => {
                    tracing::warn!(run = %self.id, key, error, "theme picture not available");
                    None
                }
            };
            self.pictures.insert(key.clone(), picture);
        }
    }

    fn repair_limit(&self) -> End {
        End::Failed(
            "repair_limit",
            format!(
                "the checks still failed after {} runs",
                self.limits.max_checks
            ),
        )
    }

    fn step(&mut self, tool: &str, path: Option<&str>, out: &tools::Outcome) {
        let detail = if ["read_file", "page_data"].contains(&tool) && !out.is_error {
            "read"
        } else {
            &out.content
        };
        self.steps.push(Step {
            at: Utc::now(),
            tool: cap(tool, 40),
            path: path.map(|p| cap(p, 240)),
            ok: !out.is_error,
            detail: cap(detail, 300),
        });
    }

    async fn stopped(&mut self, text: String) -> Result<ControlFlow<End, String>, Error> {
        use ControlFlow::{Break, Continue};
        if self.files == self.started_from {
            return Ok(Break(End::Stopped(text)));
        }
        if !self.checked() {
            match self.run_checks().await? {
                Ok(out) if !self.checked() => {
                    return Ok(Break(End::Failed("unverified", out.content)));
                }
                Ok(_) => {}
                Err(end) => return Ok(Break(end)),
            }
        }
        let Some(fast) = self
            .last_check
            .clone()
            .filter(|c| c.verdict == Verdict::Fast)
        else {
            return Ok(Break(End::Stopped(text)));
        };
        let full = match self.full_check(fast).await? {
            Ok(full) => full,
            Err(end) => return Ok(Break(end)),
        };
        self.step("full_check", None, &full.outcome);
        self.last_check = Some(full.clone());
        let runs_left = self.checks_run < self.limits.max_checks;
        let first = self.passed.is_none();
        if full.verdict == Verdict::Full {
            let notes = speed_notes(&full.report);
            self.passed = Some(Passed {
                checked: full,
                summary: text.clone(),
            });
            if first && !notes.is_empty() {
                let told = if runs_left {
                    SPEED_NOTE
                } else {
                    LAST_SPEED_NOTE
                };
                let data = json!({ "notes": notes });
                return Ok(Continue(platform::ai::user_content(told, &data)));
            }
        } else if first {
            if !runs_left {
                return Ok(Break(self.repair_limit()));
            }
            let data = serde_json::from_str(&full.outcome.content).unwrap_or_default();
            return Ok(Continue(platform::ai::user_content(
                FULL_CHECK_FAILED,
                &data,
            )));
        }
        Ok(Break(End::Stopped(text)))
    }

    /// Resolves once the run is cancelled or out of time (polled every `limits.poll`).
    async fn watch(&self) -> Result<End, Error> {
        loop {
            tokio::time::sleep(self.limits.poll).await;
            if let Some(end) = self.interrupted().await? {
                return Ok(end);
            }
        }
    }

    /// The output allowance of the next call: the remaining token and cost budget minus a
    /// conservative estimate of the input (about 3 characters per token, all of it uncached),
    /// at most `limits.max_output_tokens`. `None`: too little left for a useful turn.
    fn output_allowance(&self, tool_defs: &Value) -> Option<u32> {
        const MIN_OUTPUT: i64 = 2_000;
        let chars = SYSTEM.len()
            + tool_defs.to_string().len()
            + self
                .messages
                .iter()
                .map(|m| m.to_string().len())
                .sum::<usize>();
        let pictures = platform::ai::picture_tokens(&self.pictures);
        let input = i64::try_from(chars as u64 / 3 + pictures).unwrap_or(i64::MAX);
        let mut allowance = i64::from(self.limits.max_output_tokens)
            .min(self.limits.max_tokens - self.tokens - input);
        if let Some(price) = self.ai.price(&self.ai.theme_model) {
            let per_million =
                |tokens: i64, micros: u64| i128::from(tokens) * i128::from(micros) / 1_000_000;
            let left = i128::from(self.limits.max_cost_micros - self.cost)
                - per_million(input, price.input);
            if price.output > 0 {
                let by_cost = left * 1_000_000 / i128::from(price.output);
                allowance = allowance.min(i64::try_from(by_cost).unwrap_or(i64::MAX));
            }
        }
        (allowance >= MIN_OUTPUT).then(|| u32::try_from(allowance).unwrap_or(u32::MAX))
    }

    /// Cancellation or the wall clock.
    async fn interrupted(&self) -> Result<Option<End>, Error> {
        if self.started.elapsed() >= self.limits.timeout {
            return Ok(Some(End::Failed(
                "timeout",
                format!(
                    "the run took longer than {} minutes",
                    self.limits.timeout.as_secs() / 60
                ),
            )));
        }
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let cancel = sqlx::query_scalar!(
            "SELECT cancel_requested FROM ai_theme_runs WHERE id = $1",
            self.id
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(cancel.then_some(End::Cancelled))
    }

    async fn quick_problems(&self) -> Result<Result<Option<Vec<String>>, End>, Error> {
        let Some(builder) = self.builder else {
            return Ok(Ok(None));
        };
        let source = archive::write(&Source {
            files: self.files.clone(),
        });
        let answer = tokio::select! {
            r = builder.quick_check(source, QUICK_CHECK_TIMEOUT) => r,
            end = self.watch() => return Ok(Err(end?)),
        };
        Ok(Ok(match answer {
            Ok(answer) => Some(
                answer
                    .failures
                    .iter()
                    .take(MAX_FAILURES)
                    .map(|f| cap(f, MAX_FAILURE_CHARS))
                    .collect(),
            ),
            Err(e) => {
                tracing::warn!(run = %self.id, error = %e, "quick theme check did not run");
                None
            }
        }))
    }

    async fn quick_check(&self) -> Result<Result<tools::Outcome, End>, Error> {
        Ok(self.quick_problems().await?.map(|found| match found {
            None => tools::Outcome::err("the quick check did not run; go on with run_checks"),
            Some(problems) if problems.is_empty() => tools::Outcome::ok("passed"),
            Some(problems) => tools::Outcome::err(problems.join("\n")),
        }))
    }

    async fn check_changes(&mut self) -> Result<Result<tools::Outcome, End>, Error> {
        if let Some(answer) = self.answer_without_a_build() {
            return Ok(Ok(answer));
        }
        match self.quick_problems().await? {
            Err(end) => Ok(Err(end)),
            Ok(Some(problems)) if !problems.is_empty() => Ok(Ok(tools::Outcome::err(format!(
                "No check run was used, the quick check found problems:\n{}",
                problems.join("\n")
            )))),
            Ok(_) => self.run_checks().await,
        }
    }

    fn answer_without_a_build(&self) -> Option<tools::Outcome> {
        if self.files == self.started_from {
            return Some(tools::Outcome::err(
                "nothing changed yet: edit the theme before running the checks",
            ));
        }
        let has_check = self.files.iter().any(|(p, b)| {
            p.starts_with("checks/")
                && p.ends_with(".spec.ts")
                && self.started_from.get(p) != Some(b)
        });
        let changed = |(p, b): &(&String, &Vec<u8>)| self.started_from.get(*p) != Some(*b);
        let gone = self
            .started_from
            .keys()
            .filter(|p| !self.files.contains_key(*p));
        let mut touched = self
            .files
            .iter()
            .filter(changed)
            .map(|(p, _)| p)
            .chain(gone);
        let only_components = touched.all(|p| p.starts_with(tools::COMPONENTS_DIR));
        if !has_check && !only_components {
            return Some(tools::Outcome::err(
                "write a functional check for this change at checks/<name>.spec.ts first",
            ));
        }
        if let Some(c) = &self.last_check
            && c.files == self.files
        {
            return Some(c.outcome.clone());
        }
        (self.checks_run >= self.limits.max_checks)
            .then(|| tools::Outcome::err("no check runs left"))
    }

    /// `run_checks`: the workspace becomes an AI revision, built and gated by the WP23 builder.
    /// `Err(end)`: the run was cancelled or timed out while waiting.
    async fn run_checks(&mut self) -> Result<Result<tools::Outcome, End>, Error> {
        if let Some(answer) = self.answer_without_a_build() {
            return Ok(Ok(answer));
        }
        let source = Source {
            files: self.files.clone(),
        };
        let revision = loop {
            if let Some(end) = self.interrupted().await? {
                return Ok(Err(end));
            }
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            match create(
                &mut tx,
                self.storage,
                &self.actor,
                Change::Ai,
                Some(self.base_revision),
                &source,
                Some((self.id, &self.prompt)),
            )
            .await
            {
                Ok(r) => {
                    sqlx::query!(
                        "UPDATE ai_theme_runs SET checks_run = checks_run + 1, revision_id = $2,
                                updated_at = now() WHERE id = $1",
                        self.id,
                        r.id
                    )
                    .execute(&mut *tx)
                    .await?;
                    tx.commit().await?;
                    break r;
                }
                // The tenant's build slots are taken (e.g. a manual edit): wait for one.
                Err(Error::Conflict {
                    code: "builds_in_progress",
                    ..
                }) => {
                    tx.rollback().await?;
                    tokio::time::sleep(self.limits.poll).await;
                }
                Err(e) => return Err(e),
            }
        };
        self.checks_run += 1;
        let (verdict, report) = match self.record_verdict(revision.id).await? {
            Ok(v) => v,
            Err(end) => return Ok(Err(end)),
        };
        let outcome = tools::Outcome {
            picture_keys: screenshot_names(&report)
                .map(|name| shot_key(self.tenant, revision.id, name).to_string())
                .collect(),
            ..check_outcome(verdict != Verdict::Failed, revision.number, &report)
        };
        self.last_check = Some(Checked {
            files: self.files.clone(),
            revision: revision.id,
            number: revision.number,
            verdict,
            report,
            outcome: outcome.clone(),
        });
        Ok(Ok(outcome))
    }

    async fn full_check(&self, fast: Checked) -> Result<Result<Checked, End>, Error> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        start_full_check(&mut tx, fast.revision).await?;
        tx.commit().await?;
        let (verdict, report) = match self.record_verdict(fast.revision).await? {
            Ok(v) => v,
            Err(end) => return Ok(Err(end)),
        };
        Ok(Ok(Checked {
            verdict,
            outcome: tools::Outcome {
                picture_keys: fast.outcome.picture_keys,
                ..check_outcome(verdict == Verdict::Full, fast.number, &report)
            },
            report,
            ..fast
        }))
    }

    async fn record_verdict(&self, revision: Uuid) -> Result<Result<(Verdict, Value), End>, Error> {
        loop {
            tokio::time::sleep(self.limits.poll).await;
            if let Some(end) = self.interrupted().await? {
                return Ok(Err(end));
            }
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            let r = sqlx::query!(
                "SELECT status, check_stage, checks FROM theme_revisions WHERE id = $1",
                revision
            )
            .fetch_one(&mut *tx)
            .await?;
            let verdict = match (r.status.as_str(), r.check_stage.as_deref()) {
                ("failed", _) => Verdict::Failed,
                ("ready", _) => Verdict::Full,
                ("checking", Some("fast_passed")) => Verdict::Fast,
                _ => {
                    tx.commit().await?;
                    continue;
                }
            };
            sqlx::query!(
                "UPDATE ai_theme_runs SET report = $2, diff = $3, updated_at = now() WHERE id = $1",
                self.id,
                r.checks,
                diff(&self.base, &self.files)
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(Ok((verdict, r.checks)));
        }
    }

    async fn save(&self) -> Result<(), Error> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        sqlx::query!(
            "UPDATE ai_theme_runs SET transcript = $2, steps = $3, turns = $4, tokens = $5,
                    cost_micros = $6, model = $7, updated_at = now() WHERE id = $1",
            self.id,
            Value::Array(self.messages.clone()),
            serde_json::to_value(&self.steps).unwrap_or_default(),
            self.turns,
            self.tokens,
            self.cost,
            self.model
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    fn failed_to_change(&self) -> bool {
        self.checks_run > 0
            || self
                .steps
                .iter()
                .any(|s| !s.ok && EDITS.contains(&s.tool.as_str()))
    }

    fn checked(&self) -> bool {
        self.last_check
            .as_ref()
            .is_some_and(|c| c.files == self.files)
    }

    fn go_back_to(&mut self, passed: Passed) -> End {
        self.files = passed.checked.files.clone();
        self.last_check = Some(passed.checked);
        End::Stopped(passed.summary)
    }

    fn ready(&self) -> bool {
        self.checked()
            && self
                .last_check
                .as_ref()
                .is_some_and(|c| c.verdict == Verdict::Full)
    }

    /// Final status, diff, report and summary.
    async fn finish(mut self, mut end: End) -> Result<(), Error> {
        let stands = match &end {
            End::Cancelled => false,
            End::Failed(..) => true,
            End::Stopped(text) => !self.ready() || text.trim().is_empty(),
        };
        if stands && let Some(passed) = self.passed.take() {
            end = self.go_back_to(passed);
        }
        let summary = match &end {
            End::Stopped(text) => Some(text.clone()),
            _ => None,
        };
        let ready = self.ready();
        let (status, error) = match end {
            End::Cancelled => ("cancelled", None),
            End::Failed(code, detail) => ("failed", Some(format!("{code}: {detail}"))),
            End::Stopped(reason)
                if self.files == self.started_from
                    && !reason.trim().is_empty()
                    && !self.failed_to_change() =>
            {
                ("unchanged", None)
            }
            End::Stopped(_) if self.files == self.started_from => (
                "failed",
                Some("no_changes: the agent changed nothing".to_owned()),
            ),
            End::Stopped(_) if ready => ("succeeded", None),
            End::Stopped(_) => (
                "failed",
                Some("checks_failed: the last check did not pass".to_owned()),
            ),
        };
        let diff = (self.files != self.started_from).then(|| diff(&self.base, &self.files));
        let report = self.last_check.as_ref().map(|c| c.report.clone());
        let revision = self.last_check.as_ref().map(|c| c.revision);
        self.save().await?;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        sqlx::query!(
            "UPDATE ai_theme_runs
             SET status = CASE WHEN cancel_requested AND $2 IN ('succeeded', 'unchanged') THEN 'cancelled' ELSE $2 END,
                 summary = $3, error = $4, diff = $5, report = $6,
                 revision_id = CASE WHEN $2 = 'succeeded' THEN $7 ELSE revision_id END,
                 finished_at = now(), updated_at = now()
             WHERE id = $1",
            self.id,
            status,
            summary.map(|s| cap(&s, 4_000)),
            error.map(|e| cap(&e, 1_000)),
            diff.filter(|d| !d.is_empty()),
            report,
            revision
        )
        .execute(&mut *tx)
        .await?;
        fail_unfinished(&mut tx, self.id).await?;
        tx.commit().await?;
        tracing::info!(
            tenant = %self.tenant, run = %self.id, status, turns = self.turns,
            checks = self.checks_run, tokens = self.tokens, cost_micros = self.cost,
            "ai theme run finished"
        );
        Ok(())
    }
}
