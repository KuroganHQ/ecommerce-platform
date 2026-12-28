use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Instant;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use regex::Regex;
use sqlx::PgPool;
use uuid::Uuid;

use super::google::{PAGES, ROWS, Refusal, Row, SearchConsole, Session};
use super::property::{self, Host};
use super::{Problem, RARE, WINDOW_DAYS};

const LEASE_MINUTES: i32 = 10;
const TRIES: i32 = 4;
const TRY_AGAIN: TimeDelta = TimeDelta::minutes(15);
const NEXT_READ: TimeDelta = TimeDelta::days(1);
const MAX_PAGE: usize = 1000;
const MAX_QUERY: usize = 500;

static PERSONAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"@|\d(?:[\s./()-]{0,2}\d){8}").unwrap_or_else(|_| unreachable!()));

pub async fn due(db: &PgPool) -> Result<Vec<Uuid>, Error> {
    let due = sqlx::query_scalar!(
        r#"SELECT tenant AS "tenant!" FROM platform.due_search_console_reads(500) AS tenant"#
    );
    Ok(due.fetch_all(db).await?)
}

enum Stop {
    Refused(Refusal),
    Failed(Error),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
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

struct Turn {
    property: String,
    connected_at: DateTime<Utc>,
    read_through: Option<NaiveDate>,
    failures: i32,
}

pub async fn read(
    db: &PgPool,
    google: &SearchConsole,
    tenant: Uuid,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    let started = Instant::now();
    let mut tx = tenant_tx(db, tenant).await?;
    let turn = sqlx::query_as!(
        Turn,
        "UPDATE search_console_connections
         SET reading_until = $1::timestamptz + make_interval(mins => $2)
         WHERE next_read_at <= $1 AND (reading_until IS NULL OR reading_until < $1)
         RETURNING property, connected_at, read_through, failures",
        now,
        LEASE_MINUTES
    );
    let Some(turn) = turn.fetch_optional(&mut *tx).await? else {
        return Ok(());
    };
    tx.commit().await?;

    let read = Read {
        db,
        tenant,
        turn: &turn,
    };
    let (problem, failures, next) = match read.days(google, now).await {
        Ok(()) => (None, 0, now + NEXT_READ),
        Err(Stop::Failed(error)) => return Err(error),
        Err(Stop::Refused(Refusal { problem, wait })) => {
            let refused_at = now + started.elapsed();
            let soon = matches!(problem, Problem::Busy | Problem::Unreachable);
            let wait = wait.and_then(|w| TimeDelta::from_std(w).ok());
            if soon && turn.failures + 1 < TRIES {
                (
                    Some(problem),
                    turn.failures + 1,
                    refused_at + wait.unwrap_or(TRY_AGAIN),
                )
            } else {
                (Some(problem), 0, now + NEXT_READ)
            }
        }
    };
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE search_console_connections
         SET reading_until = NULL, next_read_at = $2, failures = $3, problem = $4,
             problem_at = CASE WHEN $4::text IS NULL THEN NULL ELSE $5::timestamptz END,
             last_read_at = CASE WHEN $4::text IS NULL THEN $5 ELSE last_read_at END
         WHERE connected_at = $1",
        turn.connected_at,
        next,
        failures,
        problem.map(Problem::as_str),
        now
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM search_console_rows r USING search_console_connections c
         WHERE r.day <= c.read_through - $2::integer AND NOT EXISTS (
             SELECT 1 FROM (
                 SELECT s.page, s.query FROM search_console_rows s, search_console_connections k
                 WHERE s.day > k.read_through - $2::integer
                 GROUP BY s.page, s.query HAVING sum(s.impressions)::bigint >= $1) shown
             WHERE shown.page = r.page AND shown.query = r.query)",
        RARE,
        WINDOW_DAYS
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(%tenant, problem = problem.map(Problem::as_str), "Search Console read");
    Ok(())
}

struct Read<'a> {
    db: &'a PgPool,
    tenant: Uuid,
    turn: &'a Turn,
}

impl Read<'_> {
    async fn hosts_now(&self, tx: &mut TenantTx) -> Result<Vec<Host>, Stop> {
        let hosts = property::hosts(tx).await?;
        if !property::covers(&self.turn.property, &hosts) {
            return Err(Refusal::from(Problem::NotCovered).into());
        }
        Ok(hosts)
    }

    async fn may_ask(&self) -> Result<Vec<Host>, Stop> {
        self.hosts_now(&mut tenant_tx(self.db, self.tenant).await?)
            .await
    }

    async fn days(&self, google: &SearchConsole, now: DateTime<Utc>) -> Result<(), Stop> {
        self.may_ask().await?;
        let session = google.open(&self.turn.property).await?;
        self.may_ask().await?;
        let Some(last) = session.finished(now).await? else {
            return Ok(());
        };
        let first = last - TimeDelta::days(i64::from(WINDOW_DAYS) - 1);
        let next = self.turn.read_through.map(|d| d + Days::new(1));
        for day in next.map_or(first, |n| n.max(first)).iter_days() {
            if day > last {
                break;
            }
            let rows = self.day(&session, day).await?;
            if !self.store(day, rows).await? {
                break;
            }
        }
        Ok(())
    }

    async fn day(&self, session: &Session<'_>, day: NaiveDate) -> Result<Vec<Row>, Stop> {
        let (mut rows, mut pages) = (vec![], String::new());
        loop {
            let now = property::pages(&self.may_ask().await?);
            if now != pages {
                (rows, pages) = (vec![], now);
            }
            let more = session.rows(day, rows.len(), &pages).await?;
            let last = more.len() < ROWS;
            rows.extend(more);
            if last || rows.len() >= PAGES * ROWS {
                return Ok(rows);
            }
        }
    }

    async fn store(&self, day: NaiveDate, rows: Vec<Row>) -> Result<bool, Stop> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let rows = kept(rows, &self.hosts_now(&mut tx).await?);
        let still = sqlx::query!(
            "UPDATE search_console_connections
             SET read_through = $2, read_from = least(coalesce(read_from, $2), $2),
                 reading_until = greatest(reading_until, now() + interval '10 minutes')
             WHERE connected_at = $1",
            self.turn.connected_at,
            day
        )
        .execute(&mut *tx)
        .await?;
        if still.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query!("DELETE FROM search_console_rows WHERE day = $1", day)
            .execute(&mut *tx)
            .await?;
        let (mut pages, mut queries, mut clicks, mut impressions, mut positions) =
            (vec![], vec![], vec![], vec![], vec![]);
        for ((page, query), sums) in rows {
            pages.push(page);
            queries.push(query);
            clicks.push(sums.clicks);
            impressions.push(sums.impressions);
            positions.push(sums.positions / sums.impressions as f64);
        }
        sqlx::query!(
            "INSERT INTO search_console_rows
                 (tenant_id, day, page, query, clicks, impressions, position)
             SELECT $1, $2, r.* FROM unnest($3::text[], $4::text[], $5::bigint[], $6::bigint[],
                                            $7::double precision[]) r",
            self.tenant,
            day,
            &pages,
            &queries,
            &clicks,
            &impressions,
            &positions
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }
}

#[derive(Default)]
struct Sums {
    clicks: i64,
    impressions: i64,
    positions: f64,
}

fn kept(rows: Vec<Row>, hosts: &[Host]) -> BTreeMap<(String, String), Sums> {
    let mut kept: BTreeMap<(String, String), Sums> = BTreeMap::new();
    for row in rows {
        let [page, query] = row.keys;
        let Some(page) = property::own(&page, hosts).map(String::from) else {
            continue;
        };
        let query = query.trim();
        let fits = page.len() <= MAX_PAGE && (1..=MAX_QUERY).contains(&query.len());
        if !fits || query.contains('\0') || row.impressions < 1.0 || PERSONAL.is_match(query) {
            continue;
        }
        let sums = kept.entry((page, query.to_owned())).or_default();
        let (clicks, impressions) = (row.clicks as i64, row.impressions as i64);
        sums.clicks += clicks;
        sums.impressions += impressions;
        sums.positions += row.position * row.impressions;
    }
    kept
}
