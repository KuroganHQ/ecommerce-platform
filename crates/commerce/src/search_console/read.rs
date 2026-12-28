use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use platform::Error;
use platform::db::tenant_tx;
use regex::Regex;
use sqlx::PgPool;
use uuid::Uuid;

use super::google::{Refusal, Row, SearchConsole};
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
    let hosts = property::hosts(&mut tx).await?;
    tx.commit().await?;

    let result = if property::covers(&turn.property, &hosts) {
        read_days(db, google, tenant, &turn, &hosts, now).await?
    } else {
        Err(Problem::NotCovered.into())
    };

    let (problem, failures, next) = match result {
        Ok(()) => (None, 0, now + NEXT_READ),
        Err(Refusal { problem, wait }) => {
            let soon = matches!(problem, Problem::Busy | Problem::Unreachable);
            let wait = wait.and_then(|w| TimeDelta::from_std(w).ok());
            if soon && turn.failures + 1 < TRIES {
                (
                    Some(problem),
                    turn.failures + 1,
                    now + wait.unwrap_or(TRY_AGAIN),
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
        "DELETE FROM search_console_rows r USING (
             SELECT page, query FROM search_console_rows
             GROUP BY page, query HAVING sum(impressions)::bigint < $1) rare, search_console_connections c
         WHERE r.page = rare.page AND r.query = rare.query
           AND r.day <= c.read_through - $2::integer",
        RARE,
        WINDOW_DAYS
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(%tenant, problem = problem.map(Problem::as_str), "Search Console read");
    Ok(())
}

async fn read_days(
    db: &PgPool,
    google: &SearchConsole,
    tenant: Uuid,
    turn: &Turn,
    hosts: &[Host],
    now: DateTime<Utc>,
) -> Result<Result<(), Refusal>, Error> {
    let session = match google.open(&turn.property).await {
        Ok(session) => session,
        Err(refused) => return Ok(Err(refused)),
    };
    let last = match session.finished(now).await {
        Ok(last) => last,
        Err(refused) => return Ok(Err(refused)),
    };
    let first = last - TimeDelta::days(i64::from(WINDOW_DAYS) - 1);
    let next = turn.read_through.map(|d| d + Days::new(1));
    let pages = property::pages(hosts);
    for day in next.map_or(first, |n| n.max(first)).iter_days() {
        if day > last {
            break;
        }
        let rows = match session.day(day, &pages).await {
            Ok(rows) => rows,
            Err(refused) => return Ok(Err(refused)),
        };
        if !store(db, tenant, turn, day, &kept(rows, hosts)).await? {
            break;
        }
    }
    Ok(Ok(()))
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

async fn store(
    db: &PgPool,
    tenant: Uuid,
    turn: &Turn,
    day: NaiveDate,
    rows: &BTreeMap<(String, String), Sums>,
) -> Result<bool, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let still = sqlx::query!(
        "UPDATE search_console_connections
         SET read_through = $2, read_from = least(coalesce(read_from, $2), $2),
             reading_until = greatest(reading_until, now() + interval '10 minutes')
         WHERE connected_at = $1",
        turn.connected_at,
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
        pages.push(page.clone());
        queries.push(query.clone());
        clicks.push(sums.clicks);
        impressions.push(sums.impressions);
        positions.push(sums.positions / sums.impressions as f64);
    }
    sqlx::query!(
        "INSERT INTO search_console_rows
             (tenant_id, day, page, query, clicks, impressions, position)
         SELECT $1, $2, r.* FROM unnest($3::text[], $4::text[], $5::bigint[], $6::bigint[],
                                        $7::double precision[]) r",
        tenant,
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
