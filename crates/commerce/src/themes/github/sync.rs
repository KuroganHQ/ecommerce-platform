use chrono::{TimeDelta, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue;
use platform::storage::Storage;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::client::{Commit, Files, Github, Head, Refusal, Session};
use super::{ACTOR, Problem, Row, connection, sync_job};
use crate::themes::archive::{self, README, Source, TOKENS_FILE};
use crate::themes::revisions::{self, Change, RevisionSummary};

const WAIT: TimeDelta = TimeDelta::minutes(1);
const TURNS: usize = 3;

enum Stop {
    Gone,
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
    in_turn(db, tenant, read_and_settle(db, github, storage, tenant)).await
}

async fn read_and_settle(
    db: &PgPool,
    github: &Github,
    storage: &Storage,
    tenant: Uuid,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let Some(c) = connection(&mut tx).await? else {
        return Ok(());
    };
    tx.commit().await?;
    let work = Work {
        db,
        github,
        storage,
        tenant,
        c: &c,
    };
    let done = async {
        if let Err(stop) = work.read().await {
            let Stop::Refused(refusal) = stop else {
                return Err(stop);
            };
            work.put_off(&refusal).await?;
            match refusal.problem {
                Problem::Waiting => {}
                Problem::Unreachable => return Err(refusal.into()),
                _ => return Ok(()),
            }
        }
        match work.settle().await {
            Err(Stop::Refused(refusal)) if refusal.problem == Problem::Busy => {
                work.put_off(&refusal).await
            }
            done => done,
        }
    };
    match done.await {
        Ok(()) | Err(Stop::Gone) => Ok(()),
        Err(Stop::Failed(error)) => Err(error),
        Err(Stop::Refused(refusal)) => Err(refusal.into()),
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
         SET checked_at = $2, synced_commit = coalesce($3, synced_commit), problem = $4,
             problem_details = $5,
             proposed = CASE WHEN coalesce($3, synced_commit) IS NOT DISTINCT FROM synced_commit
                             THEN proposed END,
             left_out = CASE WHEN $3::text IS NULL THEN left_out ELSE $6 END
         WHERE id = $1",
        c.id,
        c.now,
        head,
        problem.map(Problem::as_str),
        json!(details),
        i32::try_from(left_out).unwrap_or(i32::MAX)
    )
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Stop::Gone);
    }
    Ok(())
}

struct Work<'a> {
    db: &'a PgPool,
    github: &'a Github,
    storage: &'a Storage,
    tenant: Uuid,
    c: &'a Row,
}

impl Work<'_> {
    async fn put_off(&self, refusal: &Refusal) -> Result<(), Stop> {
        let (tenant, problem) = (self.tenant, refusal.problem);
        tracing::info!(%tenant, problem = problem.as_str(), "the theme's repository has to wait");
        let mut tx = tenant_tx(self.db, tenant).await?;
        let words: Vec<String> = refusal.said.clone().into_iter().collect();
        note(&mut tx, self.c, None, 0, Some(problem), &words).await?;
        let wait = match problem {
            Problem::Waiting => WAIT,
            Problem::Busy => {
                let told = refusal.wait.and_then(|w| TimeDelta::from_std(w).ok());
                told.unwrap_or(WAIT)
            }
            _ => return Ok(tx.commit().await?),
        };
        let at = Utc::now() + wait;
        let mut again = sync_job(tenant);
        again.run_at = Some(at);
        let minute = at.timestamp() / 60;
        again.idempotency_key = Some(format!("theme-github-wait:{}:{minute}", self.c.id));
        queue::enqueue(&mut *tx, &again).await?;
        Ok(tx.commit().await?)
    }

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
        let tree = session.tree(&head.sha, &theme.files, &Files::new()).await?;
        let sha = session.commit(&head.sha, &tree, message).await?;
        if let Err(refusal) = session.advance(&self.c.branch, &sha).await? {
            return match session.head(&self.c.branch).await? {
                Head::Commit(now) if now.sha == head.sha => Err(refusal.into()),
                _ => Ok(false),
            };
        }
        let sent = Made::ours(live, &sha, message);
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        sent.remember(&mut tx, self.c.id, session).await?;
        note(&mut tx, self.c, Some(&sha), 0, None, &[]).await?;
        self.settled(&mut tx, live, None).await?;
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

    /// Brings the version that was published last to GitHub, unless it is there. What the real head
    /// of the branch belongs to decides how: a version customers had, or one this version was made
    /// from, is followed on the branch. Anything else nobody decided about, so it stays, and a pull
    /// request on top of it asks.
    async fn settle(&self) -> Result<(), Stop> {
        let c = self.c;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let owed = connection(&mut tx).await?.filter(|now| now.id == c.id);
        let Some(owed) = owed.ok_or(Stop::Gone)?.owed else {
            return Ok(());
        };
        let theme = revisions::revision_source(&mut tx, self.storage, owed).await?;
        let version = revisions::summary(&mut tx, owed).await?;
        tx.commit().await?;

        let session = self.github.open(c.installation, c.repository_id).await?;
        let title = format!("Shop theme: version {}", version.number);
        for _ in 0..TURNS {
            let Head::Commit(head) = session.head(&c.branch).await? else {
                return Ok(());
            };
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            let there = self.belongs(&mut tx, &head.sha, owed).await?;
            if there.as_ref().is_some_and(|t| t.revision == owed) {
                self.settled(&mut tx, owed, None).await?;
                return Ok(tx.commit().await?);
            }
            let known = match &there {
                Some(t) => revisions::revision_source(&mut tx, self.storage, t.revision).await?,
                None => Source::default(),
            };
            tx.commit().await?;
            let tree = session.tree(&head.sha, &theme.files, &known.files).await?;

            if there.is_some_and(|t| t.followed) {
                let sha = session.commit(&head.sha, &tree, &title).await?;
                if session.advance(&c.branch, &sha).await?.is_ok() {
                    let mut tx = tenant_tx(self.db, self.tenant).await?;
                    let sent = Made::ours(owed, &sha, &title);
                    sent.remember(&mut tx, c.id, &session).await?;
                    note(&mut tx, c, Some(&sha), 0, None, &[]).await?;
                    self.settled(&mut tx, owed, None).await?;
                    return Ok(tx.commit().await?);
                }
                let now = session.head(&c.branch).await?;
                if !matches!(now, Head::Commit(now) if now.sha == head.sha) {
                    continue;
                }
            }
            return match self.propose(&session, &head, owed, &version, &tree).await {
                Err(Stop::Refused(refusal)) if refusal.problem == Problem::Refused => {
                    let said = refusal.said.unwrap_or_default();
                    tracing::warn!(tenant = %self.tenant, said, "a version did not reach GitHub");
                    let mut tx = tenant_tx(self.db, self.tenant).await?;
                    sqlx::query!(
                        "UPDATE theme_github_connections SET owed_refusal = $3
                         WHERE id = $1 AND owed = $2",
                        c.id,
                        owed,
                        said
                    )
                    .execute(&mut *tx)
                    .await?;
                    Ok(tx.commit().await?)
                }
                done => done,
            };
        }
        Err(Problem::Unreachable.into())
    }

    async fn propose(
        &self,
        session: &Session<'_>,
        head: &Commit,
        owed: Uuid,
        version: &RevisionSummary,
        tree: &str,
    ) -> Result<(), Stop> {
        let (branch, number) = (&self.c.branch, version.number);
        let title = format!("Shop theme: version {number}");
        let text = format!(
            "Version {number} was published in the shop's admin and customers see it now. `{branch}` \
             holds a change that was not published, or is protected, so nothing was overwritten.\n\n\
             Merge this to have the version in `{branch}` too."
        );
        let own = hex::encode(Sha256::digest(format!("{} {tree}", head.sha)));
        let own = format!("shop-version-{number}-{}", &own[..7]);
        let sha = session.set_aside(&own, &head.sha, tree, &title).await?;
        let pull_request = session.propose(branch, &own, &title, &text).await?;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let sent = Made::ours(owed, &sha, &title);
        sent.remember(&mut tx, self.c.id, session).await?;
        sqlx::query!(
            "UPDATE theme_github_commits SET pull_request = $3
             WHERE connection_id = $1 AND sha = $2",
            self.c.id,
            sha,
            pull_request
        )
        .execute(&mut *tx)
        .await?;
        self.settled(&mut tx, owed, Some(&sha)).await?;
        Ok(tx.commit().await?)
    }

    async fn belongs(
        &self,
        tx: &mut TenantTx,
        sha: &str,
        owed: Uuid,
    ) -> Result<Option<There>, Error> {
        Ok(sqlx::query_as!(
            There,
            r#"WITH RECURSIVE made_from AS (
                   SELECT parent_id AS id FROM theme_revisions WHERE id = $3
                   UNION
                   SELECT r.parent_id FROM made_from m JOIN theme_revisions r ON r.id = m.id)
               SELECT r.id AS revision,
                      r.published_at IS NOT NULL OR r.id IN (SELECT id FROM made_from
                                                             WHERE id IS NOT NULL) AS "followed!"
               FROM theme_github_commits g JOIN theme_revisions r ON r.id = g.revision_id
               WHERE g.connection_id = $1 AND g.sha = $2"#,
            self.c.id,
            sha,
            owed
        )
        .fetch_optional(&mut **tx)
        .await?)
    }

    /// Another version that was published in the meantime stays owed.
    async fn settled(
        &self,
        tx: &mut TenantTx,
        owed: Uuid,
        proposed: Option<&str>,
    ) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE theme_github_connections SET owed = NULL, owed_refusal = NULL, proposed = $3
             WHERE id = $1 AND owed = $2",
            self.c.id,
            owed,
            proposed
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

/// The version a commit belongs to.
struct There {
    revision: Uuid,
    /// Customers had it, or the owed version was made from it.
    followed: bool,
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

impl<'a> Made<'a> {
    fn ours(revision: Uuid, sha: &'a str, message: &'a str) -> Self {
        Self {
            revision,
            sha,
            author: None,
            message,
        }
    }

    async fn remember(
        &self,
        tx: &mut TenantTx,
        connected: Uuid,
        session: &Session<'_>,
    ) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO theme_github_commits
                 (tenant_id, connection_id, sha, revision_id, url, author, message)
             SELECT tenant_id, id, $2, $3, $4, $5, $6 FROM theme_github_connections WHERE id = $1
             ON CONFLICT DO NOTHING",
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
