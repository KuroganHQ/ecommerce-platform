use chrono::{DateTime, TimeDelta, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue;
use platform::storage::Storage;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::client::{Commit, Files, Github, Head, Refusal, Session};
use super::{ACTOR, Problem, Row, asked, connection, published, sync_job};
use crate::themes::archive::{self, README, Source, TOKENS_FILE};
use crate::themes::revisions::{self, Change};

const WAIT: TimeDelta = TimeDelta::minutes(1);
const TURNS: usize = 3;

enum Stop {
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

async fn in_turn(
    db: &PgPool,
    tenant: Uuid,
    work: impl Future<Output = Result<(), Error>>,
) -> Result<(), Error> {
    let mut held = db.acquire().await?.detach();
    let free = sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_lock(hashtextextended('theme_github:' || $1::text, 0)) AS "ok!""#,
        tenant.to_string()
    )
    .fetch_one(&mut held)
    .await?;
    if !free {
        return Err(Error::Unavailable(
            "another job works with this repository".into(),
        ));
    }
    let done = work.await;
    sqlx::query!(
        "SELECT pg_advisory_unlock(hashtextextended('theme_github:' || $1::text, 0))",
        tenant.to_string()
    )
    .fetch_one(&mut held)
    .await?;
    done
}

pub async fn sync(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
) -> Result<(), Error> {
    in_turn(db, tenant, read_branch(db, github, storage, tenant)).await
}

async fn read_branch(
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
    let words: Vec<String> = refusal.said.clone().into_iter().collect();
    note(&mut tx, c, None, 0, Some(problem), &words).await?;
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
             proposed = CASE WHEN coalesce($4, synced_commit) IS NOT DISTINCT FROM synced_commit
                             THEN proposed END,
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
                    let readme = theme.files.get(README);
                    let readme = readme.map_or(&b"# Theme\n"[..], |file| file);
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
                    if self.fill(&session, &head).await? {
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

    async fn live(&self) -> Result<(Uuid, Source), Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let live = revisions::active_id(&mut tx)
            .await?
            .ok_or(Error::NotFound)?;
        let source = revisions::revision_source(&mut tx, self.storage, live).await?;
        tx.commit().await?;
        Ok((live, source))
    }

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
            if c.problem() == Some(Problem::Refused)
                && let Some(live) = revisions::active_id(&mut tx).await?
            {
                published(&mut tx, live, None).await?;
            }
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
            r#"SELECT EXISTS (SELECT FROM theme_github_commits
                              WHERE connection_id = $1 AND sha = $2) AS "known!""#,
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

    async fn fill(&self, session: &Session<'_>, head: &Commit) -> Result<bool, Stop> {
        let (live, theme) = self.live().await?;
        let message = "Add the shop's theme";
        let sha = session
            .commit(&head.sha, &theme.files, &Files::new(), message)
            .await?;
        if let Err(refusal) = session.advance(&self.c.branch, &sha).await? {
            return match session.head(&self.c.branch).await? {
                Head::Commit(now) if now.sha == head.sha => Err(refusal.into()),
                _ => Ok(false),
            };
        }
        let sent = Made {
            revision: live,
            sha: &sha,
            author: None,
            message,
        };
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        sent.remember(&mut tx, self.c.id, session).await?;
        note(&mut tx, self.c, Some(&sha), 0, None, &[]).await?;
        tx.commit().await?;
        Ok(true)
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
        let from = Made {
            revision: made.id,
            sha: &head.sha,
            author: Some(&head.author),
            message: &head.message,
        };
        from.remember(&mut tx, c.id, session).await?;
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

async fn say(session: &Session<'_>, sha: &str, state: &str, text: &str, link: &str) {
    if let Err(refusal) = session.status(sha, state, text, link).await {
        let problem = refusal.problem.as_str();
        tracing::warn!(problem, "a commit got no status");
    }
}

struct Made<'a> {
    revision: Uuid,
    sha: &'a str,
    author: Option<&'a str>,
    message: &'a str,
}

impl Made<'_> {
    async fn remember(
        &self,
        tx: &mut TenantTx,
        connected: Uuid,
        session: &Session<'_>,
    ) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO theme_github_commits
                 (tenant_id, connection_id, sha, revision_id, url, author, message)
             SELECT tenant_id, id, $2, $3, $4, $5, $6 FROM theme_github_connections WHERE id = $1",
            connected,
            self.sha,
            self.revision,
            session.commit_url(self.sha),
            self.author,
            self.message
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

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
    let commit = sqlx::query_scalar!(
        "SELECT sha FROM theme_github_commits
         WHERE connection_id = $1 AND revision_id = $2 AND author IS NOT NULL",
        c.id,
        revision
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(commit) = commit else {
        return Ok(());
    };
    let version = revisions::summary(&mut tx, revision).await?;
    tx.commit().await?;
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
    Ok(session.status(&commit, state, &text, &link).await?)
}

struct Outgoing {
    c: Row,
    number: i32,
    theme: Source,
    made: Option<String>,
    base: Option<String>,
    parent: String,
    before: Source,
}

struct Place {
    revision: Uuid,
    sha: String,
}

async fn nearest(tx: &mut TenantTx, c: &Row, start: Option<Uuid>) -> Result<Option<Place>, Error> {
    Ok(sqlx::query_as!(
        Place,
        "WITH RECURSIVE line AS (
             SELECT id, parent_id, 0 AS step FROM theme_revisions WHERE id = $1
             UNION ALL
             SELECT p.id, p.parent_id, l.step + 1
             FROM line l JOIN theme_revisions p ON p.id = l.parent_id)
         SELECT g.revision_id AS revision, g.sha
         FROM line l JOIN theme_github_commits g ON g.revision_id = l.id AND g.connection_id = $2
         ORDER BY l.step, g.sha IS NOT DISTINCT FROM $3 DESC, g.made_at DESC LIMIT 1",
        start,
        c.id,
        c.synced_commit
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn outgoing(
    tx: &mut TenantTx,
    storage: &Storage,
    revision: Uuid,
    replaced: Option<Uuid>,
) -> Result<Option<Outgoing>, Error> {
    let Some(c) = connection(tx).await? else {
        return Ok(None);
    };
    let r = sqlx::query!(
        r#"SELECT r.number, r.parent_id,
                  EXISTS (SELECT FROM theme_active a WHERE a.revision_id = r.id) AS "live!",
                  coalesce(bool_or(g.sha = $3), false) AS "there!",
                  count(g.sha) > 0 AS "sent_before!",
                  (array_agg(g.sha ORDER BY g.made_at DESC)
                      FILTER (WHERE g.made_at > r.published_at))[1] AS made
           FROM theme_revisions r
           LEFT JOIN theme_github_commits g ON g.revision_id = r.id AND g.connection_id = $2
           WHERE r.id = $1 GROUP BY r.tenant_id, r.id"#,
        revision,
        c.id,
        c.synced_commit
    )
    .fetch_one(&mut **tx)
    .await?;
    if !r.live || r.there {
        return Ok(None);
    }
    let mut places = vec![nearest(tx, &c, r.parent_id).await?];
    places.push(nearest(tx, &c, replaced).await?);
    if r.sent_before {
        places.reverse();
    }
    let mut places: Vec<Place> = places.into_iter().flatten().collect();
    places.sort_by_key(|p| Some(&p.sha) != c.synced_commit.as_ref());
    let base = places.into_iter().next();
    let Some(parent) = base.as_ref().map(|b| &b.sha).or(c.synced_commit.as_ref()) else {
        return Err(Error::Unavailable("the branch was not read yet".into()));
    };
    let parent = parent.clone();
    let known = match &base {
        Some(base) => Some(base.revision),
        None => sqlx::query_scalar!(
            "SELECT revision_id FROM theme_github_commits WHERE connection_id = $1 AND sha = $2",
            c.id,
            parent
        )
        .fetch_optional(&mut **tx)
        .await?,
    };
    let before = match known {
        Some(id) => revisions::revision_source(tx, storage, id).await?,
        None => Source::default(),
    };
    Ok(Some(Outgoing {
        theme: revisions::revision_source(tx, storage, revision).await?,
        c,
        number: r.number,
        made: r.made,
        base: base.map(|b| b.sha),
        parent,
        before,
    }))
}

pub async fn send(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
    revision: Uuid,
    replaced: Option<Uuid>,
) -> Result<(), Error> {
    let work = send_version(db, github, storage, tenant, revision, replaced);
    in_turn(db, tenant, work).await
}

async fn send_version(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
    revision: Uuid,
    replaced: Option<Uuid>,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let Some(out) = outgoing(&mut tx, storage, revision, replaced).await? else {
        return Ok(());
    };
    tx.commit().await?;
    let refusal = match deliver(db, github, tenant, revision, &out).await {
        Ok(()) | Err(Stop::Outdated) => return Ok(()),
        Err(Stop::Failed(error)) => return Err(error),
        Err(Stop::Refused(refusal)) => refusal,
    };
    let problem = refusal.problem;
    if matches!(problem, Problem::Busy | Problem::Unreachable) {
        return Err(refusal.into());
    }
    tracing::warn!(%tenant, %revision, problem = problem.as_str(), "a version did not reach GitHub");
    let mut tx = tenant_tx(db, tenant).await?;
    if problem == Problem::Refused {
        sqlx::query!(
            "UPDATE theme_github_connections SET problem = $2, problem_details = $3 WHERE id = $1",
            out.c.id,
            problem.as_str(),
            json!(refusal.said.as_slice())
        )
        .execute(&mut *tx)
        .await?;
    } else {
        asked(&mut tx).await?;
    }
    Ok(tx.commit().await?)
}

async fn deliver(
    db: &PgPool,
    github: &Github,
    tenant: Uuid,
    revision: Uuid,
    out: &Outgoing,
) -> Result<(), Stop> {
    let c = &out.c;
    let session = github.open(c.installation, c.repository_id).await?;
    let sha = match &out.made {
        Some(sha) => sha.clone(),
        None => {
            let message = format!("Shop theme: version {}", out.number);
            let (theme, before) = (&out.theme.files, &out.before.files);
            let sha = session.commit(&out.parent, theme, before, &message).await?;
            let arrived = out.base.is_some() && session.advance(&c.branch, &sha).await?.is_ok();
            if !arrived {
                session.set_aside(&sha, out.number).await?;
            }
            let sent = Made {
                revision,
                sha: &sha,
                author: None,
                message: &message,
            };
            let mut tx = tenant_tx(db, tenant).await?;
            sent.remember(&mut tx, c.id, &session).await?;
            if arrived {
                note_sent(&mut tx, c, &sha).await?;
            }
            tx.commit().await?;
            if arrived {
                return Ok(());
            }
            sha
        }
    };
    let why = if out.base.is_some() {
        "The branch has other commits than the version it follows, or is protected."
    } else {
        "It does not follow a version of this repository, so it replaces the theme as a whole."
    };
    let text = format!(
        "Version {} was published in the shop's admin and customers see it now. {why}\n\n\
         Merge this to have it in `{}` too. Nothing was overwritten.",
        out.number, c.branch
    );
    let pull_request = session.propose(&c.branch, &sha, out.number, &text).await?;
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "WITH proposed AS (
             UPDATE theme_github_commits SET pull_request = $3
             WHERE connection_id = $1 AND sha = $2 RETURNING connection_id, sha)
         UPDATE theme_github_connections c SET proposed = p.sha
         FROM proposed p WHERE c.id = p.connection_id",
        c.id,
        sha,
        pull_request
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn note_sent(tx: &mut TenantTx, c: &Row, sha: &str) -> Result<(), Error> {
    let at: DateTime<Utc> = c.now;
    sqlx::query!(
        "UPDATE theme_github_connections
         SET synced_commit = $2, checked_at = greatest(checked_at, $3), problem = NULL,
             problem_details = '[]', proposed = NULL
         WHERE id = $1",
        c.id,
        sha,
        at
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
