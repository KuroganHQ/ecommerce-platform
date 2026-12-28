use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::mail::Stream;
use sqlx::PgPool;
use tokio::time::Instant;
use uuid::Uuid;

use super::client::{COMPLAINT, Contact, Ecomail, HARD_BOUNCE, No, UNSUBSCRIBED};
use super::{Credentials, EcomailProblem};
use crate::marketing::subscribers::{self, Status, consented};
use crate::notifications::{self, SuppressionReason};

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
                    k.settled, k.look_at, k.tried_at, k.refused, k.refused_at,
                    CASE WHEN s.status = 'subscribed' AND ",
            consented!(),
            " THEN 'in'
                         WHEN s.status = 'pending' AND s.unsubscribed_at IS NULL AND k.email IS NULL
                         THEN NULL
                         ELSE 'out' END AS wish
             FROM subscribers s LEFT JOIN ecomail_contacts k ON k.email = s.email
             WHERE NOT EXISTS (SELECT 1 FROM ecomail_erasures e
                               WHERE e.email = s.email AND e.credentials IS NOT NULL)"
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
             WHERE look_at IS NOT NULL
                 OR (wish IS NOT NULL AND wish IS DISTINCT FROM settled
                     AND (refused IS DISTINCT FROM wish
                          OR refused_at < now() - interval '1 day'))"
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
    look_at: Option<DateTime<Utc>>,
    wish: Option<String>,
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
    let stop = run.exchange().await.err();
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
    tx.commit().await?;
    match stop {
        Some(Stop::Failed(e)) => Err(e),
        _ => Ok(()),
    }
}

impl Run<'_> {
    async fn exchange(&mut self) -> Result<(), Stop> {
        let erased = match self.erase_waiting().await {
            Err(Stop::No(No::Unreachable)) => Err(No::Unreachable.into()),
            done => Ok(done?),
        };
        if self.read_old_lists().await? {
            self.read_who_left().await?;
            self.settle_waiting().await?;
        }
        erased
    }

    /// Holds the connection as it is until the transaction ends.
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

    async fn erase_waiting(&mut self) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        let waiting = sqlx::query!(
            r#"SELECT id, email, credentials AS "credentials!" FROM ecomail_erasures
               WHERE credentials IS NOT NULL
               ORDER BY tried_at NULLS FIRST, id LIMIT $1"#,
            BATCH
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for person in waiting {
            if Instant::now() >= self.until {
                break;
            }
            self.tx_while_connected().await?.commit().await?;
            let key = Credentials::open(self.ecomail, self.tenant, &person.credentials)?.key;
            let done = self.ecomail.delete(&key, &person.email).await;
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            match done {
                Ok(()) => {
                    sqlx::query!("DELETE FROM ecomail_erasures WHERE id = $1", person.id)
                        .execute(&mut *tx)
                        .await?;
                }
                Err(No::KeyRefused) if key == self.key => return Err(No::KeyRefused.into()),
                Err(No::KeyRefused | No::ContactRefused) => {
                    sqlx::query!(
                        "UPDATE ecomail_erasures SET credentials = NULL WHERE id = $1",
                        person.id
                    )
                    .execute(&mut *tx)
                    .await?;
                }
                Err(no) => {
                    sqlx::query!(
                        "UPDATE ecomail_erasures SET tried_at = now() WHERE id = $1",
                        person.id
                    )
                    .execute(&mut *tx)
                    .await?;
                    tx.commit().await?;
                    return Err(no.into());
                }
            }
            tx.commit().await?;
            self.answered = true;
        }
        Ok(())
    }

    /// Whether everybody who left the lists used before is known.
    async fn read_old_lists(&mut self) -> Result<bool, Stop> {
        for _ in 0..PAGES_PER_RUN {
            let mut tx = self.tx_while_connected().await?;
            let old = sqlx::query!(
                "SELECT id, credentials, list_id, read_status, read_page
                 FROM ecomail_old_lists ORDER BY id LIMIT 1"
            )
            .fetch_optional(&mut *tx)
            .await?;
            tx.commit().await?;
            let Some(old) = old else {
                return Ok(true);
            };
            let key = Credentials::open(self.ecomail, self.tenant, &old.credentials)?.key;
            let (status, page) = (old.read_status.as_str(), old.read_page);
            let heard = self.hear_page(&key, old.list_id, status, page).await;
            let (mut tx, next) = match heard {
                Ok(heard) => (heard.tx, heard.next),
                Err(Stop::No(No::KeyRefused | No::ListGone)) => {
                    (self.tx_while_connected().await?, None)
                }
                Err(stop) => return Err(stop),
            };
            match next {
                Some((status, page)) => sqlx::query!(
                    "UPDATE ecomail_old_lists SET read_status = $2, read_page = $3 WHERE id = $1",
                    old.id,
                    status,
                    page
                ),
                None => sqlx::query!("DELETE FROM ecomail_old_lists WHERE id = $1", old.id),
            }
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        Ok(false)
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
            let key = self.key.clone();
            let heard = self.hear_page(&key, self.list, &at.status, at.read_page);
            let Heard { mut tx, gone, next } = heard.await?;
            sqlx::query!(
                "UPDATE ecomail_contacts SET settled = 'out' WHERE email = ANY($1)",
                &gone
            )
            .execute(&mut *tx)
            .await?;
            let (status, page) = next.unzip();
            sqlx::query!(
                "UPDATE ecomail_accounts SET read_status = $1, read_page = coalesce($2, 1),
                     read_at = CASE WHEN $1::text IS NULL THEN now() ELSE read_at END",
                status,
                page
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        Ok(())
    }

    async fn hear_page(
        &mut self,
        key: &str,
        list: i64,
        status: &str,
        page: i32,
    ) -> Result<Heard, Stop> {
        let read = self.ecomail.page(key, list, status, page).await?;
        self.answered = true;
        let mut tx = self.tx_while_connected().await?;
        let lowercase = |c: &Contact| c.email.as_ref().map(|email| email.to_lowercase());
        let emails = read.contacts.iter().filter_map(lowercase);
        let locals: Vec<Local> = sqlx::query_as(concat!(
            "SELECT * FROM (",
            wishes!(),
            ") w WHERE email = ANY($1) AND subscribed"
        ))
        .bind(emails.collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await?;
        let mut gone = Vec::new();
        for local in locals {
            let mut rows = read.contacts.iter();
            let there = rows.find(|c| lowercase(c).as_ref() == Some(&local.email));
            if let Some(there) = there
                && (hear(&mut tx, &local, there).await? || there.status == UNSUBSCRIBED)
            {
                gone.push(local.email);
            }
        }
        let next = match (read.last, status) {
            (false, status) => Some((status.to_owned(), page + 1)),
            (true, "unsubscribed") => Some(("bounced".to_owned(), 1)),
            (true, "bounced") => Some(("complained".to_owned(), 1)),
            (true, _) => None,
        };
        Ok(Heard { tx, gone, next })
    }

    async fn settle_waiting(&mut self) -> Result<(), Stop> {
        loop {
            let mut tx = self.tx_while_connected().await?;
            let due: Vec<String> = sqlx::query_scalar(concat!(
                "SELECT email FROM (",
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
            for email in due {
                if Instant::now() >= self.until {
                    return Ok(());
                }
                match self.settle(&email).await {
                    Ok(()) => {}
                    Err(Stop::No(No::ContactRefused)) => self.refused(&email).await?,
                    Err(Stop::No(No::Unreachable)) => {
                        self.behind_the_others(&email).await?;
                        return Err(No::Unreachable.into());
                    }
                    Err(stop) => return Err(stop),
                }
                self.answered = true;
            }
        }
    }

    async fn settle(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        let Some(before) = local(&mut tx, email).await? else {
            return Ok(());
        };
        sqlx::query!(
            "INSERT INTO ecomail_contacts (tenant_id, email) VALUES ($1, $2)
             ON CONFLICT (tenant_id, email) DO UPDATE SET settled = NULL",
            self.tenant,
            email
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let there = self.ecomail.contact(&self.key, self.list, email).await?;
        let mut tx = self.tx_while_connected().await?;
        sqlx::query!(
            "SELECT id FROM subscribers WHERE email = $1 FOR SHARE",
            email
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(local) = local(&mut tx, email).await? else {
            return Ok(());
        };
        let status = there.as_ref().map(|there| there.status);
        let mut state = local.wish.as_deref();
        let behind = state != before.settled.as_deref();
        if let Some(there) = &there
            && hear(&mut tx, &local, there).await?
        {
            state = Some("out");
        } else if state == Some("in") && (behind || status == Some(UNSUBSCRIBED)) {
            let language = local.locale.split('-').next().unwrap_or_default();
            let again = status == Some(UNSUBSCRIBED);
            self.ecomail
                .subscribe(&self.key, self.list, email, language, again)
                .await?;
        } else if state == Some("out")
            && behind
            && !matches!(status, None | Some(UNSUBSCRIBED | HARD_BOUNCE | COMPLAINT))
        {
            self.ecomail
                .unsubscribe(&self.key, self.list, email)
                .await?;
        }
        sqlx::query!(
            "UPDATE ecomail_contacts SET settled = $2, tried_at = NULL, refused = NULL,
                 refused_at = NULL,
                 look_at = CASE WHEN look_at IS DISTINCT FROM $3 THEN look_at END
             WHERE email = $1",
            email,
            state,
            before.look_at
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refused(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        sqlx::query(concat!(
            "UPDATE ecomail_contacts SET refused = (SELECT wish FROM (",
            wishes!(),
            ") w WHERE email = $1), refused_at = now(), look_at = NULL, tried_at = NULL
             WHERE email = $1"
        ))
        .bind(email)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn behind_the_others(&self, email: &str) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        sqlx::query!(
            "UPDATE ecomail_contacts SET tried_at = now() WHERE email = $1",
            email
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

struct Heard {
    tx: TenantTx,
    gone: Vec<String>,
    next: Option<(String, i32)>,
}

async fn local(tx: &mut TenantTx, email: &str) -> Result<Option<Local>, Error> {
    let found = sqlx::query_as(concat!(
        "SELECT * FROM (",
        wishes!(),
        ") w WHERE email = $1"
    ));
    Ok(found.bind(email).fetch_optional(&mut **tx).await?)
}

/// Whether what Ecomail says ended the subscription here.
async fn hear(tx: &mut TenantTx, local: &Local, there: &Contact) -> Result<bool, Error> {
    let second = |at: DateTime<Utc>| at.timestamp();
    let left = there.unsubscribed_at.map(second);
    let (reason, status) = match there.status {
        _ if !local.subscribed => return Ok(false),
        UNSUBSCRIBED if left.is_none() || left >= local.confirmed_at.map(second) => {
            subscribers::unsubscribe(tx, local.id, "ecomail", None).await?;
            return Ok(true);
        }
        HARD_BOUNCE => (SuppressionReason::EcomailBounce, Status::Bounced),
        COMPLAINT => (SuppressionReason::Complaint, Status::Complained),
        _ => return Ok(false),
    };
    if !notifications::is_suppressed(tx, &local.email, Stream::Transactional).await? {
        notifications::suppress(tx, &local.email, reason, Some("Ecomail")).await?;
    }
    subscribers::mark_undeliverable(tx, &local.email, status).await?;
    Ok(true)
}
