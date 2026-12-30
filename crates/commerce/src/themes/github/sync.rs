use chrono::{DateTime, TimeDelta, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue;
use platform::storage::Storage;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::client::{Commit, Github, Head, Refusal, Session};
use super::{ACTOR, Problem, Row, connection, sync_job};
use crate::themes::archive::{self, Source, TOKENS_FILE};
use crate::themes::revisions::{self, Change};

const README: &str = "README.md";
/// While other versions are being checked.
const WAIT: TimeDelta = TimeDelta::minutes(1);
/// How often the branch may move on while it is being read, before the job is tried again.
const TURNS: usize = 3;

enum Stop {
    /// Somebody else moved the connection on: what was read may be old, or not the newest.
    Outdated,
    Refused(Refusal),
    Failed(Error),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<Problem> for Stop {
    fn from(problem: Problem) -> Self {
        Self::Refused(problem.into())
    }
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl From<sqlx::Error> for Stop {
    fn from(error: sqlx::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// Reads the branch. An `Err` is worth another try.
pub async fn sync(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
) -> Result<(), Error> {
    for _ in 0..TURNS {
        let mut tx = tenant_tx(db, tenant).await?;
        let Some(c) = connection(&mut tx).await? else {
            return Ok(());
        };
        tx.commit().await?;
        let reader = Reader {
            db,
            github,
            storage,
            tenant,
            c: &c,
        };
        let ended = match reader.read().await {
            Err(Stop::Refused(refusal)) => put_off(db, tenant, &c, refusal).await,
            ended => ended,
        };
        match ended {
            Ok(()) => return Ok(()),
            Err(Stop::Failed(error)) => return Err(error),
            Err(Stop::Refused(refusal)) => return Err(refusal.into()),
            Err(Stop::Outdated) => {}
        }
    }
    Err(Error::Unavailable("the branch moves too fast".into()))
}

async fn put_off(db: &PgPool, tenant: Uuid, c: &Row, refusal: Refusal) -> Result<(), Stop> {
    let problem = refusal.problem;
    tracing::info!(%tenant, problem = problem.as_str(), "the theme's repository was not read");
    let mut tx = tenant_tx(db, tenant).await?;
    note(&mut tx, c, None, 0, Some(problem), &[]).await?;
    let wait = match problem {
        Problem::Waiting => Some(WAIT),
        Problem::Busy => Some(
            refusal
                .wait
                .map_or(WAIT, |w| TimeDelta::from_std(w).unwrap_or(WAIT)),
        ),
        _ => None,
    };
    if let Some(wait) = wait {
        let at = Utc::now() + wait;
        let mut again = sync_job(tenant);
        again.run_at = Some(at);
        again.idempotency_key = Some(format!(
            "theme-github-wait:{}:{}",
            c.id,
            at.timestamp() / 60
        ));
        queue::enqueue(&mut *tx, &again).await?;
    }
    tx.commit().await?;
    match problem {
        Problem::Unreachable => Err(refusal.into()),
        _ => Ok(()),
    }
}

/// How a reading ended. `head`: the commit that was dealt with.
async fn note(
    tx: &mut TenantTx,
    c: &Row,
    head: Option<&str>,
    left_out: usize,
    problem: Option<Problem>,
    details: &[String],
) -> Result<(), Stop> {
    let done = sqlx::query!(
        "UPDATE theme_github_connections
         SET checked_at = $3, synced_commit = coalesce($4, synced_commit), problem = $5,
             problem_details = $6,
             left_out = CASE WHEN $4::text IS NULL THEN left_out ELSE $7 END
         WHERE id = $1 AND synced_commit IS NOT DISTINCT FROM $2",
        c.id,
        c.synced_commit,
        c.now,
        head,
        problem.map(Problem::as_str),
        json!(details),
        i32::try_from(left_out).unwrap_or(i32::MAX)
    )
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Stop::Outdated);
    }
    Ok(())
}

struct Reader<'a> {
    db: &'a PgPool,
    github: &'a Github,
    storage: &'a Storage,
    tenant: Uuid,
    c: &'a Row,
}

impl Reader<'_> {
    async fn read(&self) -> Result<(), Stop> {
        let c = self.c;
        let session = self.github.open(c.installation, c.repository_id).await?;
        if session.repository != c.repository {
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            sqlx::query!(
                "UPDATE theme_github_connections SET repository = $2 WHERE id = $1",
                c.id,
                session.repository
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        for _ in 0..TURNS {
            let head = match session.head(&c.branch).await? {
                Head::Commit(head) => head,
                Head::NoBranch => return Err(Problem::NoBranch.into()),
                Head::EmptyRepository => {
                    let (_, theme) = self.live().await?;
                    let readme = theme.files.get(README).map_or(&b"# Theme\n"[..], |f| f);
                    session.begin(readme).await?;
                    continue;
                }
            };
            if self.known(&head.sha).await? {
                return Ok(());
            }
            let packed = session.archive(&head.sha).await?;
            let found = match packed.as_deref().map(archive::read_repository) {
                Some(Ok(found)) => found,
                refused => {
                    let problems = match refused {
                        Some(Err(e)) => e.problems,
                        _ => vec!["the packed repository is larger than 20 MB".to_owned()],
                    };
                    return self.refuse(&session, &head, 0, &problems).await;
                }
            };
            if !found.has_theme() {
                if c.synced_commit.is_none() {
                    let keep_theirs = found.source.files.contains_key(README);
                    if self.fill(&session, &head, keep_theirs).await? {
                        return Ok(());
                    }
                    continue;
                }
                let problems = [format!("{TOKENS_FILE} is missing")];
                return self
                    .refuse(&session, &head, found.left_out, &problems)
                    .await;
            }
            return self
                .make_version(&session, &head, &found.source, found.left_out)
                .await;
        }
        Err(Problem::Unreachable.into())
    }

    /// The version customers see, with its look.
    async fn live(&self) -> Result<(Uuid, Source), Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let live = revisions::active_id(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let source = revisions::revision_source(&mut tx, self.storage, live).await?;
        tx.commit().await?;
        Ok((live, source))
    }

    /// Dealt with before: read already, or a commit the platform made itself.
    async fn known(&self, sha: &str) -> Result<bool, Stop> {
        let c = self.c;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let known = if c.synced_commit.as_deref() == Some(sha) {
            let bad = c.problem().filter(|p| *p == Problem::BadFiles);
            let details: Vec<String> =
                serde_json::from_value(c.problem_details.clone()).unwrap_or_default();
            let details = if bad.is_some() { &details[..] } else { &[] };
            let left_out = usize::try_from(c.left_out).unwrap_or(0);
            note(&mut tx, c, Some(sha), left_out, bad, details).await?;
            true
        } else if self.has_version(&mut tx, sha).await? {
            note(&mut tx, c, Some(sha), 0, None, &[]).await?;
            true
        } else {
            false
        };
        tx.commit().await?;
        Ok(known)
    }

    async fn has_version(&self, tx: &mut TenantTx, sha: &str) -> Result<bool, Error> {
        Ok(sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT FROM theme_revisions
                              WHERE github_connection = $1 AND github_commit = $2) AS "known!""#,
            self.c.id,
            sha
        )
        .fetch_one(&mut **tx)
        .await?)
    }

    async fn refuse(
        &self,
        session: &Session<'_>,
        head: &Commit,
        left_out: usize,
        problems: &[String],
    ) -> Result<(), Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let bad = Some(Problem::BadFiles);
        note(&mut tx, self.c, Some(&head.sha), left_out, bad, problems).await?;
        tx.commit().await?;
        let reason = problems.first().map_or("not a theme", |p| p);
        let link = self.github.admin("/themes/github");
        say(session, &head.sha, "failure", reason, &link).await;
        Ok(())
    }

    /// The live theme as the first commit of a theme on the branch. `false`: the branch moved on.
    async fn fill(
        &self,
        session: &Session<'_>,
        head: &Commit,
        keep_their_readme: bool,
    ) -> Result<bool, Stop> {
        let (live, theme) = self.live().await?;
        let files = theme.files.iter();
        let changes = files
            .filter(|(path, _)| !(keep_their_readme && *path == README))
            .map(|(path, bytes)| (path.as_str(), Some(bytes.as_slice())))
            .collect();
        let message = "Add the shop's theme";
        let sha = session.commit(&head.sha, changes, message).await?;
        let sent = Sent {
            revision: live,
            sha: &sha,
            message,
        };
        if !self.remember(session, &sent).await? {
            return Ok(true);
        }
        if !session.advance(&self.c.branch, &sha).await? {
            return Ok(false);
        }
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        note(&mut tx, self.c, Some(&sha), 0, None, &[]).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn remember(&self, session: &Session<'_>, sent: &Sent<'_>) -> Result<bool, Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let known = sent.remember(&mut tx, self.c.id, session).await?;
        tx.commit().await?;
        Ok(known)
    }

    async fn make_version(
        &self,
        session: &Session<'_>,
        head: &Commit,
        source: &Source,
        left_out: usize,
    ) -> Result<(), Stop> {
        let c = self.c;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        note(&mut tx, c, Some(&head.sha), left_out, None, &[]).await?;
        let parent = revisions::active_id(&mut tx).await?;
        let made = revisions::create(
            &mut tx,
            self.storage,
            ACTOR,
            Change::Github,
            parent,
            source,
            None,
        )
        .await;
        let made = match made {
            Err(Error::Conflict {
                code: "builds_in_progress",
                ..
            }) => {
                tx.rollback().await?;
                let link = self.github.admin("/themes/github");
                let text = "Waits until other versions are checked";
                say(session, &head.sha, "pending", text, &link).await;
                return Err(Problem::Waiting.into());
            }
            made => made?,
        };
        sqlx::query!(
            "UPDATE theme_revisions
             SET github_connection = $2, github_commit = $3, github_url = $4, github_author = $5,
                 github_message = $6
             WHERE id = $1",
            made.id,
            c.id,
            head.sha,
            session.commit_url(&head.sha),
            head.author,
            head.message
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        tracing::info!(tenant = %self.tenant, revision = %made.id, "theme version from GitHub");
        let text = format!("Version {} is being checked", made.number);
        let link = version_link(self.github, made.id);
        say(session, &head.sha, "pending", &text, &link).await;
        Ok(())
    }
}

fn version_link(github: &Github, revision: Uuid) -> String {
    github.admin(&format!("/themes?version={revision}"))
}

/// A status on the way is a courtesy: the one that counts comes from [`report`], which is tried
/// again.
async fn say(session: &Session<'_>, sha: &str, state: &str, text: &str, link: &str) {
    if let Err(refusal) = session.status(sha, state, text, link).await {
        let problem = refusal.problem.as_str();
        tracing::warn!(problem, "a commit got no status");
    }
}

/// A version that goes to the repository as the commit `sha`.
struct Sent<'a> {
    revision: Uuid,
    sha: &'a str,
    message: &'a str,
}

impl Sent<'_> {
    /// `false`: the connection is gone.
    async fn remember(
        &self,
        tx: &mut TenantTx,
        connected: Uuid,
        session: &Session<'_>,
    ) -> Result<bool, Error> {
        let done = sqlx::query!(
            "UPDATE theme_revisions
             SET github_connection = $2, github_commit = $3, github_url = $4, github_author = NULL,
                 github_message = $5, github_pull_request = NULL
             WHERE id = $1 AND EXISTS (SELECT FROM theme_github_connections WHERE id = $2)",
            self.revision,
            connected,
            self.sha,
            session.commit_url(self.sha),
            self.message
        )
        .execute(&mut **tx)
        .await?;
        Ok(done.rows_affected() == 1)
    }
}

/// How the checks of a version from GitHub went, as the status of its commit.
pub async fn report(
    db: &PgPool,
    github: &Github,
    tenant: Uuid,
    revision: Uuid,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let Some(c) = connection(&mut tx).await? else {
        return Ok(());
    };
    let same = sqlx::query_scalar!(
        r#"SELECT github_connection IS NOT DISTINCT FROM $2 AS "same!"
           FROM theme_revisions WHERE id = $1"#,
        revision,
        c.id
    )
    .fetch_one(&mut *tx)
    .await?;
    let version = revisions::summary(&mut tx, revision).await?;
    tx.commit().await?;
    let Some(commit) = version.github.filter(|_| same) else {
        return Ok(());
    };
    let first = version.failures.first().and_then(|f| f.lines().next());
    let (state, text) = match version.status.as_str() {
        "draft" | "building" | "checking" => return Ok(()),
        "failed" => (
            "failure",
            format!(
                "Version {}: {}",
                version.number,
                first.unwrap_or("the checks failed")
            ),
        ),
        _ => (
            "success",
            format!("Version {} is ready to be published", version.number),
        ),
    };
    let session = github.open(c.installation, c.repository_id).await?;
    let link = version_link(github, revision);
    Ok(session.status(&commit.sha, state, &text, &link).await?)
}

struct Outgoing {
    c: Row,
    number: i32,
    source: Source,
    base: Option<Base>,
    /// The commit made in an earlier try.
    made: Option<String>,
}

/// The nearest version it was made from that the repository knows.
struct Base {
    commit: String,
    source: Source,
}

/// `None`: nothing to send (any more).
async fn outgoing(
    tx: &mut TenantTx,
    storage: &Storage,
    revision: Uuid,
) -> Result<Option<Outgoing>, Error> {
    let Some(c) = connection(tx).await? else {
        return Ok(None);
    };
    let r = sqlx::query!(
        r#"SELECT number, change, CASE WHEN github_connection = $2 THEN github_commit END AS made,
                  EXISTS (SELECT FROM theme_active a WHERE a.revision_id = r.id) AS "live!"
           FROM theme_revisions r WHERE id = $1"#,
        revision,
        c.id
    )
    .fetch_one(&mut **tx)
    .await?;
    if (r.made.is_none() && !r.live) || (r.made.is_some() && r.change == Change::Github.as_str()) {
        return Ok(None);
    }
    let base = sqlx::query!(
        r#"WITH RECURSIVE line AS (
               SELECT parent_id, NULL::uuid AS id, NULL::text AS commit, 0 AS step
               FROM theme_revisions WHERE id = $1
               UNION ALL
               SELECT p.parent_id, p.id,
                      CASE WHEN p.github_connection = $2 THEN p.github_commit END, l.step + 1
               FROM line l JOIN theme_revisions p ON p.id = l.parent_id WHERE l.commit IS NULL)
           SELECT id AS "id!", commit AS "commit!" FROM line WHERE commit IS NOT NULL"#,
        revision,
        c.id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let base = match base {
        Some(b) => Some(Base {
            commit: b.commit,
            source: revisions::revision_source(tx, storage, b.id).await?,
        }),
        None => None,
    };
    Ok(Some(Outgoing {
        source: revisions::revision_source(tx, storage, revision).await?,
        c,
        number: r.number,
        base,
        made: r.made,
    }))
}

/// Sends a version that was published in the admin. An `Err` is worth another try.
pub async fn send(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
    revision: Uuid,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let Some(out) = outgoing(&mut tx, storage, revision).await? else {
        return Ok(());
    };
    tx.commit().await?;
    let c = &out.c;
    let Some(parent) = out
        .base
        .as_ref()
        .map(|b| &b.commit)
        .or(c.synced_commit.as_ref())
    else {
        return Err(Error::Unavailable("the branch was not read yet".into()));
    };
    let session = github.open(c.installation, c.repository_id).await?;
    let sha = match &out.made {
        Some(sha) => sha.clone(),
        None => {
            let message = format!("Shop theme: version {}", out.number);
            let sha = session.commit(parent, out.changes(), &message).await?;
            let mut tx = tenant_tx(db, tenant).await?;
            let sent = Sent {
                revision,
                sha: &sha,
                message: &message,
            };
            let connected = sent.remember(&mut tx, c.id, &session).await?;
            tx.commit().await?;
            if !connected {
                return Ok(());
            }
            sha
        }
    };
    if out.base.is_some() && session.advance(&c.branch, &sha).await? {
        let mut tx = tenant_tx(db, tenant).await?;
        note_sent(&mut tx, c, parent, &sha).await?;
        tx.commit().await?;
        return Ok(());
    }
    let why = if out.base.is_some() {
        "The branch has other commits than the version it was made from, or is protected."
    } else {
        "It was not made from a version of this repository, so it replaces the theme as a whole."
    };
    let text = format!(
        "Version {} was published in the shop's admin and customers see it now. {why}\n\n\
         Merge this to have it in `{}` too. Nothing was overwritten.",
        out.number, c.branch
    );
    let proposed = session.propose(&c.branch, &sha, out.number, &text).await?;
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE theme_revisions SET github_pull_request = $3
         WHERE id = $1 AND github_connection = $2",
        revision,
        c.id,
        proposed
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The branch is where we moved it, unless somebody read a newer commit in the meantime.
async fn note_sent(tx: &mut TenantTx, c: &Row, parent: &str, sha: &str) -> Result<(), Error> {
    let at: DateTime<Utc> = c.now;
    sqlx::query!(
        "UPDATE theme_github_connections
         SET synced_commit = $3, checked_at = greatest(checked_at, $4), problem = NULL,
             problem_details = '[]'
         WHERE id = $1 AND synced_commit = $2",
        c.id,
        parent,
        sha,
        at
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl Outgoing {
    fn changes(&self) -> super::client::Changes<'_> {
        let before = self.base.as_ref().map(|b| &b.source.files);
        let old = |path: &str| before.and_then(|files| files.get(path));
        let new = &self.source.files;
        // The look a version is sent with is not in its stored files, so what the repository has
        // of it cannot be told from them.
        let changed = new
            .iter()
            .filter(|(path, bytes)| *path == TOKENS_FILE || old(path) != Some(bytes))
            .map(|(path, bytes)| (path.as_str(), Some(bytes.as_slice())));
        let gone = before
            .into_iter()
            .flat_map(|files| files.keys())
            .filter(|path| !new.contains_key(*path))
            .map(|path| (path.as_str(), None));
        changed.chain(gone).collect()
    }
}
