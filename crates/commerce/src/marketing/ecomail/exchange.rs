use std::collections::HashMap;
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
use crate::notifications::{self, SuppressionReason};

pub const TICK_JOB: &str = "ecomail.tick";
pub const SYNC_JOB: &str = "ecomail.sync";

const RUN: Duration = Duration::from_secs(45);
const BATCH: i64 = 100;
const PAGES_PER_RUN: usize = 5;
const WAIT_AFTER_A_PROBLEM: Duration = Duration::from_secs(900);
/// How long the last exchange of an ended connection goes on without a good answer.
pub(super) const PATIENCE_SECONDS: f64 = 900.0;

macro_rules! wishes {
    () => {
        concat!(
            "SELECT s.id, s.email, s.status = 'subscribed' AS subscribed, s.confirmed_at, s.locale,
                    k.settled, k.look_at, k.tried_at, k.refused, k.refused_at,
                    CASE WHEN s.status = 'subscribed' AND ",
            consented!(),
            " THEN 'in'
                         WHEN s.status = 'pending' AND s.unsubscribed_at IS NULL
                              AND k.subscriber_id IS NULL THEN NULL
                         ELSE 'out' END AS wish
             FROM subscribers s LEFT JOIN ecomail_contacts k ON k.subscriber_id = s.id
             WHERE NOT EXISTS (SELECT 1 FROM ecomail_removals r
                               WHERE r.email = s.email AND NOT r.by_hand)"
        )
    };
}

/// Each mention of `wish` asks for the consent again, so a settled contact is dropped by the first.
/// The last exchange of an ended connection only takes people off, and only if it ever ran.
macro_rules! due {
    () => {
        concat!(
            "SELECT id, tried_at, email, CASE WHEN wish = 'out' OR look_at IS NOT NULL
                                              THEN 1 ELSE 2 END AS turn
             FROM (",
            wishes!(),
            ") w
             WHERE (look_at IS NOT NULL
                    OR (wish <> coalesce(settled, '')
                        AND (refused IS DISTINCT FROM wish
                             OR refused_at < now() - interval '1 day')))
               AND (NOT EXISTS (SELECT 1 FROM ecomail_connections
                                WHERE ended_at IS NULL AND end_by IS NOT NULL)
                    OR (wish = 'out' AND EXISTS (SELECT 1 FROM ecomail_connections
                                                 WHERE ended_at IS NULL
                                                   AND started_at IS NOT NULL)))"
        )
    };
}

pub(super) async fn waiting(tx: &mut TenantTx) -> Result<i64, Error> {
    let waiting = sqlx::query_scalar(concat!("SELECT count(*) FROM (", due!(), ") d"));
    Ok(waiting.fetch_one(&mut **tx).await?)
}

/// The next run reads everybody who left again and forgets earlier trouble.
pub(super) async fn from_the_start(tx: &mut TenantTx) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE ecomail_connections SET read_status = NULL, read_page = 1, read_at = NULL,
             wait_until = NULL, problem = NULL, problem_at = NULL
         WHERE ended_at IS NULL"
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Ends `connection`, whose row the caller has locked: the key and the contacts go, and what is not
/// done at Ecomail is left to the merchant.
pub(super) async fn finish(tx: &mut TenantTx, connection: Uuid) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE ecomail_removals SET by_hand = true WHERE connection_id = $1",
        connection
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query(concat!(
        "INSERT INTO ecomail_removals (tenant_id, connection_id, email, what, by_hand)
         SELECT $1, $2, email, 'unsubscribe', true FROM (",
        wishes!(),
        ") w WHERE wish = 'out' AND settled IS DISTINCT FROM 'out'
             AND EXISTS (SELECT 1 FROM ecomail_connections
                         WHERE id = $2 AND started_at IS NOT NULL)
         ON CONFLICT DO NOTHING"
    ))
    .bind(tx.tenant_id())
    .bind(connection)
    .execute(&mut **tx)
    .await?;
    sqlx::query!("DELETE FROM ecomail_contacts")
        .execute(&mut **tx)
        .await?;
    sqlx::query!(
        "UPDATE ecomail_connections SET ended_at = now(), enabled = false, credentials = NULL,
             callback_hash = NULL
         WHERE id = $1",
        connection
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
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
    connection: Uuid,
    key: String,
    list: i64,
    /// Before the first switching on, a connection has only deletions to do.
    started: bool,
    ending: bool,
    until: Instant,
    answered: bool,
}

pub async fn sync(db: &PgPool, ecomail: &Ecomail, tenant: Uuid) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let live = sqlx::query!(
        r#"UPDATE ecomail_connections SET busy_until = now() + interval '2 minutes'
           WHERE ended_at IS NULL AND (enabled OR end_by IS NOT NULL)
             AND (busy_until IS NULL OR busy_until < now())
             AND (wait_until IS NULL OR wait_until <= now() OR end_by <= now())
           RETURNING id, credentials AS "credentials!", list_id, started_at, end_by,
                     coalesce(end_by <= now() AND problem IS NOT NULL, false) AS "given_up!""#
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Ok(());
    };
    if live.given_up {
        finish(&mut tx, live.id).await?;
        return Ok(tx.commit().await?);
    }
    tx.commit().await?;
    let mut run = Run {
        db,
        ecomail,
        tenant,
        connection: live.id,
        key: Credentials::open(ecomail, tenant, &live.credentials)?.key,
        list: live.list_id.unwrap_or_default(),
        started: live.started_at.is_some(),
        ending: live.end_by.is_some(),
        until: Instant::now() + RUN,
        answered: false,
    };
    let stop = run.exchange().await.err();
    let (problem, wait) = match &stop {
        Some(Stop::No(no)) => match no {
            No::KeyRefused => (Some(EcomailProblem::KeyRefused), Some(WAIT_AFTER_A_PROBLEM)),
            No::ListGone => (Some(EcomailProblem::ListGone), Some(WAIT_AFTER_A_PROBLEM)),
            No::Wait(wait) => (Some(EcomailProblem::AskedToWait), Some(*wait)),
            _ => (Some(EcomailProblem::Unreachable), None),
        },
        _ => (None, None),
    };
    let mut tx = tenant_tx(db, tenant).await?;
    let after = sqlx::query!(
        r#"UPDATE ecomail_connections SET busy_until = NULL,
               worked_at = CASE WHEN $2 AND $3::text IS NULL THEN now() ELSE worked_at END,
               problem = CASE WHEN $2 OR $3 IS NOT NULL THEN $3 ELSE problem END,
               problem_at = CASE WHEN $3 IS NOT NULL THEN now()
                                 WHEN $2 THEN NULL ELSE problem_at END,
               wait_until = now() + make_interval(secs => $4),
               end_by = CASE WHEN $2 AND $3 IS NULL AND end_by IS NOT NULL
                             THEN now() + make_interval(secs => $5) ELSE end_by END
           WHERE id = $1 AND ended_at IS NULL
           RETURNING end_by IS NOT NULL AS "ending!",
                     (started_at IS NULL OR (read_at IS NOT NULL AND read_status IS NULL))
                     AND NOT EXISTS (SELECT 1 FROM ecomail_removals WHERE NOT by_hand) AS "rest_done!""#,
        run.connection,
        run.answered,
        problem as Option<EcomailProblem>,
        wait.map(|w| w.as_secs_f64()),
        PATIENCE_SECONDS
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(after) = after.filter(|after| after.ending) {
        let refused = matches!(stop, Some(Stop::No(No::KeyRefused | No::ListGone)));
        let done = stop.is_none() && after.rest_done;
        if refused || (done && waiting(&mut tx).await? == 0) {
            finish(&mut tx, run.connection).await?;
        }
    }
    tx.commit().await?;
    match stop {
        Some(Stop::Failed(e)) => Err(e),
        _ => Ok(()),
    }
}

impl Run<'_> {
    async fn exchange(&mut self) -> Result<(), Stop> {
        let erased = self.erase_waiting().await;
        if !matches!(erased, Ok(()) | Err(Stop::No(No::Unreachable))) {
            return erased;
        }
        if self.started {
            self.read_who_left().await?;
            self.settle_waiting().await?;
        }
        erased
    }

    /// Fails when the connection has ended or was switched since the run began.
    async fn tx_while_connected(&self) -> Result<TenantTx, Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let same = sqlx::query_scalar!(
            "SELECT id FROM ecomail_connections
             WHERE id = $1 AND ended_at IS NULL AND enabled <> $2 FOR SHARE",
            self.connection,
            self.ending
        )
        .fetch_optional(&mut *tx)
        .await?;
        same.ok_or(Stop::Changed)?;
        Ok(tx)
    }

    async fn erase_waiting(&mut self) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        let waiting = sqlx::query!(
            "SELECT id, email FROM ecomail_removals WHERE NOT by_hand
             ORDER BY tried_at NULLS FIRST, id LIMIT $1",
            BATCH
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        for person in waiting {
            if Instant::now() >= self.until {
                break;
            }
            let mut tx = self.tx_while_connected().await?;
            sqlx::query!(
                "UPDATE ecomail_removals SET tried_at = now() WHERE id = $1",
                person.id
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            let done = self.ecomail.delete(&self.key, &person.email).await;
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            match done {
                Ok(()) => sqlx::query!("DELETE FROM ecomail_removals WHERE id = $1", person.id),
                Err(No::ContactRefused) => sqlx::query!(
                    "UPDATE ecomail_removals SET by_hand = true WHERE id = $1",
                    person.id
                ),
                Err(no) => return Err(no.into()),
            }
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            self.answered = true;
        }
        Ok(())
    }

    async fn read_who_left(&mut self) -> Result<(), Stop> {
        for _ in 0..PAGES_PER_RUN {
            let mut tx = self.tx_while_connected().await?;
            let at = sqlx::query!(
                r#"SELECT coalesce(read_status, 'unsubscribed') AS "status!", read_page
                   FROM ecomail_connections
                   WHERE id = $1 AND (read_status IS NOT NULL OR read_at IS NULL
                                      OR read_at <= now() - interval '1 hour')"#,
                self.connection
            )
            .fetch_optional(&mut *tx)
            .await?;
            tx.commit().await?;
            let Some(at) = at else {
                return Ok(());
            };
            let page = self
                .ecomail
                .page(&self.key, self.list, &at.status, at.read_page);
            let read = page.await?;
            self.answered = true;
            let next = match (read.last, at.status.as_str()) {
                (false, status) => Some((status, at.read_page + 1)),
                (true, "unsubscribed") => Some(("bounced", 1)),
                (true, "bounced") => Some(("complained", 1)),
                (true, _) => None,
            };
            let (status, page) = next.unzip();
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            let moved = sqlx::query!(
                "UPDATE ecomail_connections SET read_status = $2, read_page = coalesce($3, 1),
                     read_at = CASE WHEN $2::text IS NULL THEN now() ELSE read_at END
                 WHERE id = $1 AND ended_at IS NULL AND enabled <> $4",
                self.connection,
                status,
                page,
                self.ending
            )
            .execute(&mut *tx)
            .await?;
            if moved.rows_affected() == 0 {
                return Err(Stop::Changed);
            }
            self.hear(&mut tx, &read.contacts).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    async fn hear(&self, tx: &mut TenantTx, contacts: &[Contact]) -> Result<(), Stop> {
        let contacts = contacts.iter();
        let contacts: HashMap<_, _> = contacts
            .filter_map(|c| Some((c.email.as_ref()?.to_lowercase(), c)))
            .collect();
        let locals: Vec<Local> = sqlx::query_as(concat!(
            "SELECT * FROM (",
            wishes!(),
            ") w WHERE email = ANY($1) AND subscribed"
        ))
        .bind(contacts.keys().collect::<Vec<_>>())
        .fetch_all(&mut **tx)
        .await?;
        let mut gone = Vec::new();
        for local in locals {
            if let Some(there) = contacts.get(&local.email)
                && (ended_there(tx, &local, there).await? || there.status == UNSUBSCRIBED)
            {
                gone.push(local.id);
            }
        }
        sqlx::query!(
            "UPDATE ecomail_contacts SET settled = 'out' WHERE subscriber_id = ANY($1)",
            &gone
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn settle_waiting(&mut self) -> Result<(), Stop> {
        loop {
            let mut tx = self.tx_while_connected().await?;
            let due: Vec<Uuid> = sqlx::query_scalar(concat!(
                "SELECT id FROM (",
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
            for id in due {
                if Instant::now() >= self.until {
                    return Ok(());
                }
                self.settle(id).await?;
                self.answered = true;
            }
        }
    }

    async fn settle(&self, id: Uuid) -> Result<(), Stop> {
        let mut tx = self.tx_while_connected().await?;
        let Some(before) = local(&mut tx, id).await? else {
            return Ok(());
        };
        let marked = sqlx::query!(
            "INSERT INTO ecomail_contacts (tenant_id, subscriber_id, tried_at)
             SELECT tenant_id, id, now() FROM subscribers WHERE id = $1 FOR KEY SHARE
             ON CONFLICT (tenant_id, subscriber_id)
                 DO UPDATE SET settled = NULL, tried_at = now()",
            id
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if marked.rows_affected() == 0 {
            return Ok(());
        }

        let mut state = before.wish.clone();
        let refused = match self.agree(&before, &mut state).await {
            Err(Stop::No(No::ContactRefused)) => true,
            done => done.map(|()| false)?,
        };
        let mut tx = self.tx_while_connected().await?;
        sqlx::query!(
            "UPDATE ecomail_contacts SET tried_at = NULL,
                 settled = CASE WHEN NOT $3 THEN $2 END, refused = CASE WHEN $3 THEN $2 END,
                 refused_at = CASE WHEN $3 THEN now() END,
                 look_at = CASE WHEN look_at IS DISTINCT FROM $4 THEN look_at END
             WHERE subscriber_id = $1",
            id,
            state,
            refused,
            before.look_at
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Reads the contact, then writes to one side. `state` is what both have after that.
    async fn agree(&self, before: &Local, state: &mut Option<String>) -> Result<(), Stop> {
        let (key, list, email) = (&self.key, self.list, before.email.as_str());
        let there = self.ecomail.contact(key, list, email).await?;
        let mut tx = self.tx_while_connected().await?;
        let Some(now) = local(&mut tx, before.id).await? else {
            return Ok(());
        };
        let left = match &there {
            Some(there) => ended_there(&mut tx, &now, there).await?,
            None => false,
        };
        tx.commit().await?;
        let status = there.map(|there| there.status);
        let gone = matches!(status, None | Some(UNSUBSCRIBED | HARD_BOUNCE | COMPLAINT));
        let behind = now.wish != before.settled;
        *state = if left { Some("out".into()) } else { now.wish };
        match state.as_deref() {
            _ if left => {}
            Some("in") if self.ending => {}
            Some("in") if behind || status == Some(UNSUBSCRIBED) => {
                let language = now.locale.split('-').next().unwrap_or_default();
                let again = status == Some(UNSUBSCRIBED);
                let sent = self.ecomail.subscribe(key, list, email, language, again);
                sent.await?;
            }
            Some("out") if behind && !gone => self.ecomail.unsubscribe(key, list, email).await?,
            _ => {}
        }
        Ok(())
    }
}

async fn local(tx: &mut TenantTx, id: Uuid) -> Result<Option<Local>, Error> {
    let found = sqlx::query_as(concat!("SELECT * FROM (", wishes!(), ") w WHERE id = $1"));
    Ok(found.bind(id).fetch_optional(&mut **tx).await?)
}

async fn ended_there(tx: &mut TenantTx, local: &Local, there: &Contact) -> Result<bool, Error> {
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
    let kept = sqlx::query!(
        "SELECT id FROM subscribers WHERE id = $1 FOR KEY SHARE",
        local.id
    )
    .fetch_optional(&mut **tx)
    .await?;
    if kept.is_none() {
        return Ok(false);
    }
    notifications::suppress(tx, &local.email, reason, Some("Ecomail")).await?;
    subscribers::mark_undeliverable(tx, &local.email, status).await?;
    Ok(true)
}
