use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use sqlx::PgPool;
use tokio::time::Instant;
use uuid::Uuid;

use super::client::{COMPLAINT, Contact, Ecomail, HARD_BOUNCE, No, UNSUBSCRIBED};
use super::{Credentials, EcomailProblem};
use crate::marketing::subscribers::{self, Status, consented};

pub const TICK_JOB: &str = "ecomail.tick";
pub const SYNC_JOB: &str = "ecomail.sync";

const RUN: Duration = Duration::from_secs(45);
const BATCH: i64 = 100;
const PAGES_PER_RUN: usize = 5;
const WAIT_AFTER_A_PROBLEM: Duration = Duration::from_secs(900);

macro_rules! wishes {
    () => {
        concat!(
            "SELECT s.id, s.email, s.status = 'subscribed' AS subscribed, s.confirmed_at, s.locale,
                    k.settled, k.remote_status, k.left_at, k.look_at, k.tried_at, k.refused,
                    k.refused_at, coalesce(k.erase, false) AS erase,
                    CASE WHEN s.status = 'subscribed' AND ",
            consented!(),
            " THEN 'in'
                         WHEN s.status = 'pending' AND s.unsubscribed_at IS NULL AND k.email IS NULL
                         THEN NULL
                         ELSE 'out' END AS wish
             FROM subscribers s LEFT JOIN ecomail_contacts k ON k.email = s.email"
        )
    };
}

macro_rules! due {
    () => {
        concat!(
            "SELECT email, tried_at, CASE WHEN wish = 'out' OR look_at IS NOT NULL
                                          THEN 1 ELSE 2 END AS turn
             FROM (",
            wishes!(),
            ") w
             WHERE NOT erase AND (look_at IS NOT NULL
                 OR (wish IS NOT NULL AND wish IS DISTINCT FROM settled
                     AND (refused IS DISTINCT FROM wish
                          OR refused_at < now() - interval '1 day')))"
        )
    };
}

pub(super) async fn waiting(tx: &mut TenantTx) -> Result<i64, Error> {
    let waiting = sqlx::query_scalar(concat!("SELECT count(*) FROM (", due!(), ") d"));
    Ok(waiting.fetch_one(&mut **tx).await?)
}

#[derive(sqlx::FromRow)]
struct Local {
    id: Uuid,
    email: String,
    subscribed: bool,
    confirmed_at: Option<DateTime<Utc>>,
    locale: String,
    settled: Option<String>,
    remote_status: Option<i16>,
    left_at: Option<DateTime<Utc>>,
    look_at: Option<DateTime<Utc>>,
    wish: Option<String>,
}

enum News {
    Left,
    Bounced,
    Complained,
}

impl Local {
    fn news(&self, there: &Contact) -> Option<News> {
        let new = self.remote_status != Some(there.status);
        match there.status {
            _ if !self.subscribed => None,
            HARD_BOUNCE => new.then_some(News::Bounced),
            COMPLAINT => new.then_some(News::Complained),
            UNSUBSCRIBED => {
                let second = |at: Option<DateTime<Utc>>| at.map(|at| at.timestamp());
                let (left, confirmed) = (second(there.unsubscribed_at), second(self.confirmed_at));
                let known = !new && left == second(self.left_at);
                let outdated = left.is_some() && left < confirmed;
                let sent = self.settled.as_deref() == Some("in");
                (!known && (sent || !outdated)).then_some(News::Left)
            }
            _ => None,
        }
    }
}

enum Stop {
    No(No),
    Changed,
    Failed(Error),
}

impl From<No> for Stop {
    fn from(no: No) -> Self {
        Self::No(no)
    }
}

impl<E: Into<Error>> From<E> for Stop {
    fn from(e: E) -> Self {
        Self::Failed(e.into())
    }
}

struct Run<'a> {
    db: &'a PgPool,
    ecomail: &'a Ecomail,
    tenant: Uuid,
    epoch: Uuid,
    key: String,
    list: i64,
    until: Instant,
    answered: bool,
}

pub async fn sync(db: &PgPool, ecomail: &Ecomail, tenant: Uuid) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let account = sqlx::query!(
        r#"UPDATE ecomail_accounts SET busy_until = now() + interval '2 minutes'
           WHERE enabled AND (busy_until IS NULL OR busy_until < now())
             AND (wait_until IS NULL OR wait_until <= now())
           RETURNING credentials, list_id AS "list_id!", epoch"#
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some(account) = account else {
        return Ok(());
    };
    let credentials = Credentials::open(ecomail, tenant, &account.credentials)?;
    let mut run = Run {
        db,
        ecomail,
        tenant,
        epoch: account.epoch,
        key: credentials.key,
        list: account.list_id,
        until: Instant::now() + RUN,
        answered: false,
    };
    let stop = match run.exchange().await {
        Ok(()) => None,
        Err(stop) => Some(stop),
    };
    let problem = match &stop {
        Some(Stop::No(No::KeyRefused)) => {
            Some((EcomailProblem::KeyRefused, Some(WAIT_AFTER_A_PROBLEM)))
        }
        Some(Stop::No(No::ListGone)) => {
            Some((EcomailProblem::ListGone, Some(WAIT_AFTER_A_PROBLEM)))
        }
        Some(Stop::No(No::Wait(wait))) => Some((EcomailProblem::AskedToWait, Some(*wait))),
        Some(Stop::No(No::Unreachable | No::ContactRefused)) => {
            Some((EcomailProblem::Unreachable, None))
        }
        Some(Stop::Changed | Stop::Failed(_)) | None => None,
    };
    let (problem, wait) = problem.unzip();
    let wait = wait.flatten().map(|w| w.as_secs_f64());
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE ecomail_accounts SET busy_until = NULL,
             worked_at = CASE WHEN $2 AND $3::text IS NULL THEN now() ELSE worked_at END,
             problem = CASE WHEN $2 OR $3 IS NOT NULL THEN $3 ELSE problem END,
             problem_at = CASE WHEN $3 IS NOT NULL THEN now()
                               WHEN $2 THEN NULL ELSE problem_at END,
             wait_until = now() + make_interval(secs => $4)
         WHERE epoch = $1",
        run.epoch,
        run.answered,
        problem.map(EcomailProblem::as_str),
        wait
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("UPDATE ecomail_accounts SET busy_until = NULL")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    match stop {
        Some(Stop::Failed(e)) => Err(e),
        _ => Ok(()),
    }
}

impl Run<'_> {
    async fn exchange(&mut self) -> Result<(), Stop> {
        self.read_who_left().await?;
        loop {
            let mut tx = self.tx_while_connected().await?;
            let due: Vec<(String, bool)> = sqlx::query_as(concat!(
                "SELECT email, turn = 0 FROM (
                     SELECT email, tried_at, 0 AS turn FROM ecomail_contacts
                     WHERE erase AND (refused IS NULL OR refused_at < now() - interval '1 day')
                     UNION ALL ",
                due!(),
                ") d ORDER BY tried_at NULLS FIRST, turn, email LIMIT $1"
            ))
            .bind(BATCH)
            .fetch_all(&mut *tx)
            .await?;
            tx.commit().await?;
            if due.is_empty() {
                return Ok(());
            }
            for (email, erase) in due {
                if Instant::now() >= self.until {
                    return Ok(());
                }
                let done = match erase {
                    true => self.erase(&email).await,
                    false => self.settle(&email).await,
                };
                match done {
                    Err(Stop::No(No::ContactRefused)) => {
                        self.answered = true;
                        self.refused(&email, erase).await?;
                    }
                    Err(Stop::No(No::Unreachable)) => {
                        self.behind_the_others(&email).await?;
                        return Err(No::Unreachable.into());
                    }
                    Err(stop) => return Err(stop),
                    Ok(()) => self.answered = true,
                }
            }
        }
    }

    async fn tx_while_connected(&self) -> Result<TenantTx, Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let same = sqlx::query_scalar!(
            "SELECT enabled FROM ecomail_accounts WHERE epoch = $1 FOR SHARE",
            self.epoch
        )
        .fetch_optional(&mut *tx)
        .await?;
        same.filter(|enabled| *enabled).ok_or(Stop::Changed)?;
        Ok(tx)
    }

    async fn read_who_left(&mut self) -> Result<(), Stop> {
        for _ in 0..PAGES_PER_RUN {
            let mut tx = self.tx_while_connected().await?;
            let at = sqlx::query!(
                r#"SELECT coalesce(read_status, 'unsubscribed') AS "status!", read_page
                   FROM ecomail_accounts
                   WHERE read_status IS NOT NULL OR read_at IS NULL
                      OR read_at <= now() - interval '1 hour'"#
            )
            .fetch_optional(&mut *tx)
            .await?;
            tx.commit().await?;
            let Some(at) = at else {
                return Ok(());
            };
            let page = self
                .ecomail
                .page(&self.key, self.list, &at.status, at.read_page)
                .await?;
            self.answered = true;
            let mut tx = self.tx_while_connected().await?;
            let lowercase = |c: &Contact| c.email.as_ref().map(|email| email.to_lowercase());
            let emails = page.contacts.iter().filter_map(lowercase);
            let locals: Vec<Local> = sqlx::query_as(concat!(
                "SELECT * FROM (",
                wishes!(),
                ") w WHERE email = ANY($1) AND subscribed AND NOT erase"
            ))
            .bind(emails.collect::<Vec<_>>())
            .fetch_all(&mut *tx)
            .await?;
            for local in locals {
                let mut rows = page.contacts.iter();
                let there = rows.find(|c| lowercase(c).as_ref() == Some(&local.email));
                if let Some(there) = there
                    && let Some(news) = local.news(there)
                {
                    hear(&mut tx, &local, there, news).await?;
                }
            }
            let (status, next) = match (page.last, at.status.as_str()) {
                (false, status) => (Some(status), at.read_page + 1),
                (true, "unsubscribed") => (Some("bounced"), 1),
                (true, "bounced") => (Some("complained"), 1),
                (true, _) => (None, 1),
            };
            sqlx::query!(
                "UPDATE ecomail_accounts SET read_status = $1, read_page = $2,
                     read_at = CASE WHEN $1::text IS NULL THEN now() ELSE read_at END",
                status,
                next
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        Ok(())
    }

    async fn settle(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        let local: Option<Local> = sqlx::query_as(concat!(
            "SELECT * FROM (",
            wishes!(),
            ") w WHERE email = $1 AND NOT erase"
        ))
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some(local) = local else {
            return Ok(());
        };
        let there = self.ecomail.contact(&self.key, self.list, email).await?;
        if let Some(there) = &there
            && let Some(news) = local.news(there)
        {
            let mut tx = self.tx_while_connected().await?;
            hear(&mut tx, &local, there, news).await?;
            tx.commit().await?;
            return Ok(());
        }
        let status = there.as_ref().map(|c| c.status);
        let gone = matches!(status, Some(UNSUBSCRIBED | HARD_BOUNCE | COMPLAINT));
        let mut left_at = there.as_ref().and_then(|c| c.unsubscribed_at);
        let mut now = status;
        if local.wish != local.settled {
            match local.wish.as_deref() {
                Some("in") if !matches!(status, Some(HARD_BOUNCE | COMPLAINT)) => {
                    let language = local.locale.split('-').next().unwrap_or_default();
                    let again = status == Some(UNSUBSCRIBED);
                    self.ecomail
                        .subscribe(&self.key, self.list, email, language, again)
                        .await?;
                    now = Some(1);
                }
                Some("out") if status.is_some() && !gone => {
                    self.may_have_left(email).await?;
                    left_at = self
                        .ecomail
                        .unsubscribe(&self.key, self.list, email)
                        .await?;
                    now = Some(UNSUBSCRIBED);
                }
                _ => {}
            }
        }
        let mut tx = self.tx_while_connected().await?;
        settled(&mut tx, &local, local.wish.as_deref(), now, left_at).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn may_have_left(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        sqlx::query!(
            "UPDATE ecomail_contacts SET settled = NULL WHERE email = $1 AND settled = 'in'",
            email
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn erase(&self, email: &str) -> Result<(), Stop> {
        self.ecomail.delete(&self.key, email).await?;
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        sqlx::query!(
            "DELETE FROM ecomail_contacts WHERE email = $1 AND erase",
            email
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refused(&self, email: &str, erase: bool) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        sqlx::query(concat!(
            "INSERT INTO ecomail_contacts AS k (tenant_id, email, refused, refused_at)
             SELECT $1, $2, CASE WHEN $3 THEN 'out'
                                 ELSE (SELECT wish FROM (",
            wishes!(),
            ") w WHERE email = $2) END, now()
             ON CONFLICT (tenant_id, email) DO UPDATE SET refused = EXCLUDED.refused,
                 refused_at = now(), look_at = NULL, tried_at = NULL"
        ))
        .bind(self.tenant)
        .bind(email)
        .bind(erase)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn behind_the_others(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        sqlx::query!(
            "INSERT INTO ecomail_contacts (tenant_id, email, tried_at) VALUES ($1, $2, now())
             ON CONFLICT (tenant_id, email) DO UPDATE SET tried_at = now()",
            self.tenant,
            email
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn hear(tx: &mut TenantTx, local: &Local, there: &Contact, news: News) -> Result<(), Error> {
    match news {
        News::Left => {
            subscribers::unsubscribe(tx, local.id, "ecomail", None).await?;
        }
        News::Bounced => {
            subscribers::mark_undeliverable(tx, &local.email, Status::Bounced).await?;
        }
        News::Complained => {
            subscribers::mark_undeliverable(tx, &local.email, Status::Complained).await?;
        }
    }
    let left_at = there.unsubscribed_at;
    settled(tx, local, Some("out"), Some(there.status), left_at).await
}

async fn settled(
    tx: &mut TenantTx,
    local: &Local,
    state: Option<&str>,
    remote_status: Option<i16>,
    left_at: Option<DateTime<Utc>>,
) -> Result<(), Error> {
    sqlx::query!(
        "INSERT INTO ecomail_contacts AS k (tenant_id, email, settled, remote_status, left_at)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, email) DO UPDATE SET settled = EXCLUDED.settled,
             remote_status = EXCLUDED.remote_status, left_at = EXCLUDED.left_at,
             tried_at = NULL, refused = NULL, refused_at = NULL,
             look_at = CASE WHEN k.look_at IS DISTINCT FROM $6 THEN k.look_at END
         WHERE NOT k.erase",
        tx.tenant_id(),
        local.email,
        state,
        remote_status,
        left_at,
        local.look_at
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
