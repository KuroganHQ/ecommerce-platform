//! The theme's code in a repository of the merchant's own (SHOP-298), through one GitHub App of the
//! platform.
//!
//! A push is only a hint: the job reads what the branch holds now, so a repeated, late or replayed
//! message changes nothing, and of several pushes the newest wins. A commit makes at most one
//! version of a connection, and a version the platform sends is written down with its commit
//! before the branch gets it. That is how our own commit is known when it comes back.
//!
//! A version is committed on top of the commit of the version it was made from. If the branch has
//! moved on since, GitHub refuses to move it forward, and the commit becomes a pull request.

mod client;
mod sync;

use std::sync::LazyLock;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue::{self, NewJob};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

pub use client::Github;
use client::{Choice, Head, Refusal};
pub use sync::{report, send, sync};

use super::revisions::{self, RevisionSummary};
use crate::audit;
use crate::markets::invalid;

pub const SYNC_JOB: &str = "themes.github_sync";
pub const SEND_JOB: &str = "themes.github_send";
pub const REPORT_JOB: &str = "themes.github_report";

/// Who made the versions that came from a push (`created_by`, the audit log).
pub const ACTOR: &str = "github";

/// Long enough to choose repositories on GitHub, and then one of them here.
const ATTEMPT_MINUTES: i32 = 30;

static BRANCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9._+#@-]*(/[A-Za-z0-9_][A-Za-z0-9._+#@-]*)*$")
        .unwrap_or_else(|_| unreachable!())
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ThemeGithubProblem)]
pub enum Problem {
    /// The app was removed from the repository, or the repository is gone.
    NoAccess,
    /// The branch does not exist any more.
    NoBranch,
    /// The files of the last commit are not a theme; `problem_details` says why.
    BadFiles,
    /// Other versions are being checked; this one is tried again every minute.
    Waiting,
    /// GitHub asked us to slow down.
    Busy,
    /// GitHub did not answer, or not in a way we know.
    Unreachable,
    /// GitHub refuses the platform's own keys: nothing the merchant can do.
    PlatformKey,
}

impl Problem {
    const ALL: [Self; 7] = [
        Self::NoAccess,
        Self::NoBranch,
        Self::BadFiles,
        Self::Waiting,
        Self::Busy,
        Self::Unreachable,
        Self::PlatformKey,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::NoAccess => "no_access",
            Self::NoBranch => "no_branch",
            Self::BadFiles => "bad_files",
            Self::Waiting => "waiting",
            Self::Busy => "busy",
            Self::Unreachable => "unreachable",
            Self::PlatformKey => "platform_key",
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        let refused = |code, detail: &str| Self::Conflict {
            code,
            detail: detail.into(),
        };
        match refusal.problem {
            Problem::NoAccess => refused(
                "theme_github_no_access",
                "GitHub does not let the app into this repository",
            ),
            Problem::NoBranch => no_branch(),
            Problem::Busy => refused("theme_github_busy", "GitHub asked us to slow down"),
            Problem::PlatformKey => refused(
                "theme_github_platform_key",
                "GitHub refuses the keys of the platform",
            ),
            Problem::BadFiles | Problem::Waiting | Problem::Unreachable => {
                refused("theme_github_unreachable", "GitHub gave no usable answer")
            }
        }
    }
}

fn no_branch() -> Error {
    invalid(
        "theme_github_no_branch",
        "the repository has no such branch",
    )
}

fn start_again() -> Error {
    Error::Conflict {
        code: "theme_github_start_again",
        detail: "this way to GitHub was used already or took too long; connect again".into(),
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = ThemeGithubConnection)]
pub struct Connection {
    /// `owner/name`
    pub repository: String,
    pub repository_url: String,
    pub branch: String,
    pub connected_at: DateTime<Utc>,
    /// The branch is being read, or waits for it.
    pub syncing: bool,
    /// When the branch was last read.
    pub checked_at: Option<DateTime<Utc>>,
    /// The version of the newest commit of the branch that was read.
    pub version: Option<RevisionSummary>,
    /// The newest version that went to the repository as a pull request, until the branch brings a
    /// later one.
    pub proposed: Option<RevisionSummary>,
    /// Files of the repository that are no part of a theme.
    pub left_out: i32,
    pub problem: Option<Problem>,
    pub problem_details: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = ThemeGithubState)]
pub struct State {
    pub connection: Option<Connection>,
}

struct Row {
    id: Uuid,
    installation: i64,
    repository_id: i64,
    repository: String,
    branch: String,
    connected_at: DateTime<Utc>,
    asked_at: DateTime<Utc>,
    checked_at: Option<DateTime<Utc>>,
    synced_commit: Option<String>,
    left_out: i32,
    problem: Option<String>,
    problem_details: serde_json::Value,
    now: DateTime<Utc>,
}

impl Row {
    fn problem(&self) -> Option<Problem> {
        let kept = self.problem.as_deref()?;
        Problem::ALL.into_iter().find(|p| p.as_str() == kept)
    }
}

async fn connection(tx: &mut TenantTx) -> Result<Option<Row>, Error> {
    Ok(sqlx::query_as!(
        Row,
        r#"SELECT id, installation_id AS installation, repository_id, repository, branch,
                  connected_at, asked_at, checked_at, synced_commit, left_out, problem,
                  problem_details, clock_timestamp() AS "now!"
           FROM theme_github_connections"#
    )
    .fetch_optional(&mut **tx)
    .await?)
}

pub async fn view(tx: &mut TenantTx, github: &Github) -> Result<State, Error> {
    let Some(c) = connection(tx).await? else {
        return Ok(State { connection: None });
    };
    let known = sqlx::query!(
        r#"SELECT (SELECT id FROM theme_revisions
                   WHERE github_connection = $1 AND github_commit = $2) AS head,
                  (SELECT p.id FROM theme_revisions p
                   WHERE p.github_connection = $1 AND p.github_pull_request IS NOT NULL
                     AND NOT EXISTS (SELECT FROM theme_revisions h
                                     WHERE h.github_connection = $1 AND h.github_commit = $2
                                       AND h.number > p.number)
                   ORDER BY p.number DESC LIMIT 1) AS proposed"#,
        c.id,
        c.synced_commit
    )
    .fetch_one(&mut **tx)
    .await?;
    let version = match known.head {
        Some(id) => Some(revisions::summary(tx, id).await?),
        None => None,
    };
    let proposed = match known.proposed {
        Some(id) => Some(revisions::summary(tx, id).await?),
        None => None,
    };
    Ok(State {
        connection: Some(Connection {
            repository_url: github.web(&c.repository),
            connected_at: c.connected_at,
            syncing: c.checked_at.is_none_or(|at| at < c.asked_at),
            checked_at: c.checked_at,
            version,
            proposed,
            left_out: c.left_out,
            problem: c.problem(),
            problem_details: serde_json::from_value(c.problem_details).unwrap_or_default(),
            repository: c.repository,
            branch: c.branch,
        }),
    })
}

fn secret() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

fn hash(state: &str) -> Vec<u8> {
    Sha256::digest(state.as_bytes()).to_vec()
}

/// The address at GitHub where `staff` proves who they are. `installing`: where they choose which
/// repositories the app may see, which proves the same on the way back.
pub async fn start(
    tx: &mut TenantTx,
    github: &Github,
    staff: &str,
    installing: bool,
) -> Result<String, Error> {
    let state = secret();
    let verifier = (!installing).then(secret);
    sqlx::query!(
        "INSERT INTO theme_github_attempts
             (tenant_id, staff_id, state_hash, code_verifier, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))
         ON CONFLICT (tenant_id, staff_id) DO UPDATE
         SET state_hash = EXCLUDED.state_hash, code_verifier = EXCLUDED.code_verifier,
             repositories = NULL, expires_at = EXCLUDED.expires_at",
        tx.tenant_id(),
        staff,
        hash(&state),
        verifier,
        ATTEMPT_MINUTES
    )
    .execute(&mut **tx)
    .await?;
    match verifier {
        Some(verifier) => github.sign_in_url(&state, &verifier),
        None => github.install_url(&state),
    }
}

/// A repository the person can push to.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = ThemeGithubRepository)]
pub struct Repository {
    pub id: i64,
    /// `owner/name`
    pub name: String,
    pub default_branch: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = ThemeGithubReturned)]
pub struct Returned {
    /// Where to go next: the person has not let the app into any account yet.
    pub url: Option<String>,
    /// Good for 30 minutes; at most 500.
    pub repositories: Vec<Repository>,
}

/// The way back from GitHub. `state` is good once, and only for the person it was made for.
/// GitHub's `installation_id` is not looked at: anybody can write one into the address. What the
/// person can reach, GitHub says to the person's own login.
pub async fn returned(
    db: &PgPool,
    github: &Github,
    tenant: Uuid,
    staff: &str,
    state: &str,
    code: &str,
) -> Result<Returned, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let attempt = sqlx::query!(
        "UPDATE theme_github_attempts SET state_hash = NULL
         WHERE staff_id = $1 AND state_hash = $2 AND expires_at > now()
         RETURNING code_verifier",
        staff,
        hash(state)
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(start_again)?;
    tx.commit().await?;

    let verifier = attempt.code_verifier.as_deref();
    let person = github.person(code, verifier).await?;
    let person = person.ok_or_else(start_again)?;
    let found = github.reachable(&person).await?;

    let mut tx = tenant_tx(db, tenant).await?;
    let url = if found.installations == 0 && verifier.is_some() {
        Some(start(&mut tx, github, staff, true).await?)
    } else {
        sqlx::query!(
            "UPDATE theme_github_attempts
             SET repositories = $2, expires_at = now() + make_interval(mins => $3)
             WHERE staff_id = $1 AND state_hash IS NULL",
            staff,
            json!(found.repositories),
            ATTEMPT_MINUTES
        )
        .execute(&mut *tx)
        .await?;
        None
    };
    tx.commit().await?;
    let repositories = found.repositories.into_iter().map(|r| Repository {
        id: r.id,
        name: r.name,
        default_branch: r.default_branch,
    });
    Ok(Returned {
        url,
        repositories: repositories.collect(),
    })
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ThemeGithubChoice)]
pub struct NewConnection {
    /// `id` of one of the repositories GitHub showed to this person.
    pub repository_id: i64,
    pub branch: String,
}

pub async fn connect(
    db: &PgPool,
    github: &Github,
    tenant: Uuid,
    staff: &str,
    new: &NewConnection,
) -> Result<State, Error> {
    let branch = new.branch.trim();
    let sound = BRANCH.is_match(branch) && !branch.contains("..") && branch.len() <= 200;
    if !sound || branch.ends_with(['.', '/']) || branch.ends_with(".lock") {
        return Err(no_branch());
    }
    let mut tx = tenant_tx(db, tenant).await?;
    let offered = sqlx::query_scalar!(
        r#"SELECT repositories AS "repositories!" FROM theme_github_attempts
           WHERE staff_id = $1 AND repositories IS NOT NULL AND expires_at > now()"#,
        staff
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let offered: Vec<Choice> = offered
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(start_again)?;
    let chosen = offered
        .into_iter()
        .find(|r| r.id == new.repository_id)
        .ok_or(Error::NotFound)?;
    let session = github.open(chosen.installation, chosen.id).await?;
    match session.head(branch).await? {
        Head::Commit(_) => {}
        Head::EmptyRepository if branch == chosen.default_branch => {}
        Head::EmptyRepository | Head::NoBranch => return Err(no_branch()),
    }

    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "INSERT INTO theme_github_connections
             (tenant_id, id, installation_id, repository_id, repository, branch)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id) DO UPDATE
         SET id = EXCLUDED.id, installation_id = EXCLUDED.installation_id,
             repository_id = EXCLUDED.repository_id, repository = EXCLUDED.repository,
             branch = EXCLUDED.branch, connected_at = now(), asked_at = now(), checked_at = NULL,
             synced_commit = NULL, left_out = 0, problem = NULL, problem_details = '[]'",
        tenant,
        Uuid::now_v7(),
        chosen.installation,
        chosen.id,
        session.repository,
        branch
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM theme_github_attempts WHERE staff_id = $1",
        staff
    )
    .execute(&mut *tx)
    .await?;
    queue::enqueue(&mut *tx, &sync_job(tenant)).await?;
    audit::record(
        &mut tx,
        staff,
        "theme.github_connected",
        "theme_github",
        Some(&session.repository),
        &json!({ "branch": branch }),
    )
    .await?;
    let state = view(&mut tx, github).await?;
    tx.commit().await?;
    Ok(state)
}

fn sync_job(tenant: Uuid) -> NewJob<'static> {
    let mut job = NewJob::new(SYNC_JOB, json!({}));
    job.tenant_id = Some(tenant);
    job
}

/// Reads the branch now. `404` without a connection.
pub async fn sync_now(tx: &mut TenantTx, github: &Github) -> Result<State, Error> {
    if !asked(tx).await? {
        return Err(Error::NotFound);
    }
    view(tx, github).await
}

async fn asked(tx: &mut TenantTx) -> Result<bool, Error> {
    let connected = sqlx::query!("UPDATE theme_github_connections SET asked_at = now()")
        .execute(&mut **tx)
        .await?;
    if connected.rows_affected() == 0 {
        return Ok(false);
    }
    let job = sync_job(tx.tenant_id());
    queue::enqueue(&mut **tx, &job).await?;
    Ok(true)
}

/// The versions, their files and the repository stay.
pub async fn disconnect(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    let gone = sqlx::query!("DELETE FROM theme_github_connections RETURNING repository, branch")
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(c) = gone {
        audit::record(
            tx,
            actor,
            "theme.github_disconnected",
            "theme_github",
            Some(&c.repository),
            &json!({ "branch": c.branch }),
        )
        .await?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Push {
    #[serde(rename = "ref")]
    name: String,
    repository: Id,
    installation: Id,
}

#[derive(Deserialize)]
struct Id {
    id: i64,
}

/// A push whose signature was checked.
pub async fn pushed(db: &PgPool, body: &[u8]) -> Result<(), Error> {
    let push: Push = serde_json::from_slice(body)
        .map_err(|e| invalid("invalid_event", format!("not a push: {e}")))?;
    let Some(branch) = push.name.strip_prefix("refs/heads/") else {
        return Ok(());
    };
    let shops = sqlx::query_scalar!(
        r#"SELECT shop AS "shop!" FROM platform.theme_github_shops($1, $2, $3) AS shop"#,
        push.installation.id,
        push.repository.id,
        branch
    )
    .fetch_all(db)
    .await?;
    for shop in shops {
        let mut tx = tenant_tx(db, shop).await?;
        asked(&mut tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// A version went live: it goes to the repository too, unless it is there already.
pub(super) async fn published(tx: &mut TenantTx, revision: Uuid) -> Result<(), Error> {
    let missing = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT FROM theme_github_connections c JOIN theme_revisions r ON r.id = $1
               WHERE r.github_connection IS DISTINCT FROM c.id) AS "missing!""#,
        revision
    )
    .fetch_one(&mut **tx)
    .await?;
    if missing {
        let job = about(tx.tenant_id(), SEND_JOB, revision);
        queue::enqueue(&mut **tx, &job).await?;
    }
    Ok(())
}

/// The checks of a version are over: its commit says how they went.
pub(super) async fn checked(tx: &mut TenantTx, revision: Uuid) -> Result<(), Error> {
    let job = about(tx.tenant_id(), REPORT_JOB, revision);
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

fn about(tenant: Uuid, kind: &'static str, revision: Uuid) -> NewJob<'static> {
    let mut job = NewJob::new(kind, json!({ "revision_id": revision }));
    job.tenant_id = Some(tenant);
    job
}

/// Attempts nobody finished.
pub(super) async fn expire(tx: &mut TenantTx) -> Result<(), Error> {
    sqlx::query!("DELETE FROM theme_github_attempts WHERE expires_at < now()")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::BRANCH;

    #[test]
    fn branches() {
        for ok in ["main", "feat/new-look", "v1.2", "release/2026_12"] {
            assert!(BRANCH.is_match(ok), "{ok}");
        }
        for bad in [
            "", "/main", "a//b", "a b", "-x", ".a", "a/.b", "a?b", "a:b", "a\\b",
        ] {
            assert!(!BRANCH.is_match(bad), "{bad}");
        }
    }
}
