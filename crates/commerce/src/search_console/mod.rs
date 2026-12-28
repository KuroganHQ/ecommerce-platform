mod google;
mod property;
mod read;

use chrono::{DateTime, NaiveDate, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue::{self, NewJob};
use reqwest::Url;
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

pub use google::SearchConsole;
pub use read::{due, read};

use crate::ai::fields::EntityType;
use crate::audit;
use crate::markets::invalid;

pub const DUE_JOB: &str = "search_console.due";
pub const READ_JOB: &str = "search_console.read";

const WINDOW_DAYS: i32 = 28;
const RARE: i64 = 10;
const JUST_BELOW: std::ops::RangeInclusive<f64> = 8.0..=20.0;
const OFTEN: i64 = 50;
const ENOUGH_DAYS: i64 = 7;
const ENOUGH_IMPRESSIONS: i64 = 200;
const MAX_PAGES: i64 = 50;
const MAX_SEARCHES: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = SearchConsoleProblem)]
pub enum Problem {
    /// The property no longer covers a verified address of the shop.
    NotCovered,
    /// Google does not let our account read the property.
    NoAccess,
    /// Google asked us to slow down.
    Busy,
    /// Google did not answer, or not in a way we know.
    Unreachable,
    /// Google refuses the platform's own key: nothing the merchant can do.
    PlatformKey,
}

impl Problem {
    const ALL: [Self; 5] = [
        Self::NotCovered,
        Self::NoAccess,
        Self::Busy,
        Self::Unreachable,
        Self::PlatformKey,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::NotCovered => "not_covered",
            Self::NoAccess => "no_access",
            Self::Busy => "busy",
            Self::Unreachable => "unreachable",
            Self::PlatformKey => "platform_key",
        }
    }
}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        let refused = |code, detail: &str| Self::Conflict {
            code,
            detail: detail.into(),
        };
        match problem {
            Problem::NotCovered => invalid(
                "search_console_not_covered",
                "the property does not cover a verified address of this shop",
            ),
            Problem::NoAccess => refused(
                "search_console_no_access",
                "Google does not let our account read this property",
            ),
            Problem::Busy => refused("search_console_busy", "Google asked us to slow down"),
            Problem::Unreachable => {
                refused("search_console_unreachable", "Google gave no usable answer")
            }
            Problem::PlatformKey => refused(
                "search_console_platform_key",
                "Google refuses the key of the platform",
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = SearchConsoleConnection)]
pub struct Connection {
    /// As Google writes it: `sc-domain:shop.example` or `https://www.shop.example/`.
    pub property: String,
    pub connected_at: DateTime<Utc>,
    /// The last day whose numbers are here.
    pub read_through: Option<NaiveDate>,
    /// When everything was last read without a problem.
    pub last_read_at: Option<DateTime<Utc>>,
    pub next_read_at: DateTime<Utc>,
    /// What went wrong in the last read; absent when it worked.
    pub problem: Option<Problem>,
    pub problem_at: Option<DateTime<Utc>>,
}

/// The product, category or page behind an address, in the language of the address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = SearchConsoleRecord)]
pub struct Record {
    pub entity_type: EntityType,
    pub id: Uuid,
    pub name: String,
    pub locale: String,
    pub market_code: String,
    pub market_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = SearchConsoleSearch)]
pub struct Search {
    pub query: String,
    pub impressions: i64,
    pub clicks: i64,
    /// The average position; 1 is the first result.
    pub position: f64,
    /// Shown often and just below the first results.
    pub just_below: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = SearchConsolePage)]
pub struct Page {
    pub address: String,
    /// Absent when nothing in the shop has this address: there is no text to propose.
    pub record: Option<Record>,
    /// Of the searches for which the page stands just below the first results.
    pub impressions: i64,
    pub clicks: i64,
    /// Those searches first, then others the page is shown for; at most 10.
    pub searches: Vec<Search>,
}

/// The last 28 finished days.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = SearchConsoleReport)]
pub struct Report {
    pub from: Option<NaiveDate>,
    pub through: Option<NaiveDate>,
    /// Days read so far.
    pub days: i64,
    pub impressions: i64,
    /// `false`: too little data to say anything; `pages` is empty.
    pub enough: bool,
    /// Pages just below the first results, the most shown first; at most 50.
    pub pages: Vec<Page>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = SearchConsoleState)]
pub struct State {
    /// The address the merchant lets into their property.
    pub account: String,
    /// The verified hosts of the shop, its own domains first: a property has to cover one.
    pub hosts: Vec<String>,
    pub connection: Option<Connection>,
    pub report: Option<Report>,
}

async fn connection(tx: &mut TenantTx) -> Result<Option<Connection>, Error> {
    let row = sqlx::query!(
        "SELECT property, connected_at, read_through, last_read_at, next_read_at, problem,
                problem_at
         FROM search_console_connections"
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|r| Connection {
        property: r.property,
        connected_at: r.connected_at,
        read_through: r.read_through,
        last_read_at: r.last_read_at,
        next_read_at: r.next_read_at,
        problem: r
            .problem
            .and_then(|p| Problem::ALL.into_iter().find(|k| k.as_str() == p)),
        problem_at: r.problem_at,
    }))
}

pub async fn view(tx: &mut TenantTx, google: &SearchConsole) -> Result<State, Error> {
    let hosts = property::hosts(tx).await?;
    let mut connection = connection(tx).await?;
    let report = match &mut connection {
        None => None,
        Some(c) if property::covers(&c.property, &hosts) => Some(report(tx, &hosts).await?),
        Some(c) => {
            c.problem = Some(Problem::NotCovered);
            None
        }
    };
    Ok(State {
        account: google.email.clone(),
        hosts: property::names(&hosts),
        connection,
        report,
    })
}

pub async fn connect(
    db: &PgPool,
    google: &SearchConsole,
    tenant: Uuid,
    actor: &str,
    typed: &str,
) -> Result<State, Error> {
    let property = property::parse(typed)?;
    let mut tx = tenant_tx(db, tenant).await?;
    let hosts = property::hosts(&mut tx).await?;
    tx.commit().await?;
    if !property::covers(&property, &hosts) {
        return Err(Problem::NotCovered.into());
    }
    let readable = async { google.open(&property).await?.readable().await };
    if !readable.await.map_err(|refused| refused.problem)? {
        return Err(Problem::NoAccess.into());
    }

    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "DELETE FROM search_console_connections WHERE property <> $1",
        property
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO search_console_connections (tenant_id, property) VALUES ($1, $2)
         ON CONFLICT (tenant_id) DO UPDATE
         SET next_read_at = now(), failures = 0, problem = NULL, problem_at = NULL",
        tenant,
        property
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if crate::unique_violation(&e) {
            Error::Conflict {
                code: "search_console_property_taken",
                detail: "another shop already reads this property".into(),
            }
        } else {
            e.into()
        }
    })?;
    queue::enqueue(&mut *tx, &read_job(tenant)).await?;
    audit::record(
        &mut tx,
        actor,
        "search_console.connected",
        "search_console",
        Some(&property),
        &json!({}),
    )
    .await?;
    let state = view(&mut tx, google).await?;
    tx.commit().await?;
    Ok(state)
}

pub fn read_job(tenant: Uuid) -> NewJob<'static> {
    let mut job = NewJob::new(READ_JOB, json!({}));
    job.tenant_id = Some(tenant);
    job.max_attempts = 3;
    job
}

pub async fn disconnect(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    let property = sqlx::query_scalar!("DELETE FROM search_console_connections RETURNING property")
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(property) = property {
        audit::record(
            tx,
            actor,
            "search_console.disconnected",
            "search_console",
            Some(&property),
            &json!({}),
        )
        .await?;
    }
    Ok(())
}

async fn report(tx: &mut TenantTx, hosts: &[property::Host]) -> Result<Report, Error> {
    let seen = sqlx::query!(
        r#"SELECT greatest(c.read_from, c.read_through - $1::integer + 1) AS "from?",
                  c.read_through AS "through?",
                  coalesce((SELECT sum(impressions) FROM search_console_rows
                            WHERE day > c.read_through - $1::integer), 0)::bigint AS "impressions!"
           FROM search_console_connections c"#,
        WINDOW_DAYS
    )
    .fetch_one(&mut **tx)
    .await?;
    let days = match (seen.from, seen.through) {
        (Some(from), Some(through)) => (through - from).num_days() + 1,
        _ => 0,
    };
    let enough = days >= ENOUGH_DAYS && seen.impressions >= ENOUGH_IMPRESSIONS;
    Ok(Report {
        from: seen.from,
        through: seen.through,
        days,
        impressions: seen.impressions,
        enough,
        pages: if enough {
            pages(tx, hosts).await?
        } else {
            vec![]
        },
    })
}

async fn pages(tx: &mut TenantTx, hosts: &[property::Host]) -> Result<Vec<Page>, Error> {
    let rows = sqlx::query!(
        r#"WITH searches AS (
               SELECT page, query, sum(impressions)::bigint AS impressions,
                      sum(clicks)::bigint AS clicks,
                      sum(r.position * impressions) / sum(impressions) AS place
               FROM search_console_rows r, search_console_connections c
               WHERE day > c.read_through - $1::integer
               GROUP BY page, query HAVING sum(impressions)::bigint >= $2
           ), judged AS (
               SELECT *, place BETWEEN $3 AND $4 AND impressions >= $5 AS just_below FROM searches
           ), best AS (
               SELECT page, sum(impressions)::bigint AS shown, sum(clicks)::bigint AS clicked
               FROM judged WHERE just_below GROUP BY page ORDER BY 2 DESC, 1 LIMIT $6
           ), ranked AS (
               SELECT j.*, b.shown, b.clicked,
                      row_number() OVER (PARTITION BY page
                          ORDER BY just_below DESC, j.impressions DESC, query) AS rank
               FROM judged j JOIN best b USING (page)
           )
           SELECT page AS "page!", shown AS "shown!", clicked AS "clicked!", query AS "query!",
                  impressions AS "impressions!", clicks AS "clicks!", place AS "place!",
                  just_below AS "just_below!"
           FROM ranked WHERE rank <= $7 ORDER BY shown DESC, page, rank"#,
        WINDOW_DAYS,
        RARE,
        JUST_BELOW.start(),
        JUST_BELOW.end(),
        OFTEN,
        MAX_PAGES,
        MAX_SEARCHES
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut pages: Vec<Page> = vec![];
    for r in rows {
        if property::own(&r.page, hosts).is_none() {
            continue;
        }
        if pages.last().is_none_or(|p| p.address != r.page) {
            pages.push(Page {
                address: r.page,
                record: None,
                impressions: r.shown,
                clicks: r.clicked,
                searches: vec![],
            });
        }
        if let Some(page) = pages.last_mut() {
            page.searches.push(Search {
                query: r.query,
                impressions: r.impressions,
                clicks: r.clicks,
                position: r.place,
                just_below: r.just_below,
            });
        }
    }
    let addresses: Vec<&str> = pages.iter().map(|p| p.address.as_str()).collect();
    let records = records(tx, &addresses).await?;
    for (page, record) in pages.iter_mut().zip(records) {
        page.record = record;
    }
    Ok(pages)
}

pub(crate) async fn searches(tx: &mut TenantTx, address: &str) -> Result<Vec<String>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT query FROM search_console_rows r, search_console_connections c
         WHERE page = $1 AND day > c.read_through - $2::integer
         GROUP BY query HAVING sum(impressions)::bigint >= $3
         ORDER BY sum(impressions) DESC, query LIMIT $4",
        address,
        WINDOW_DAYS,
        RARE,
        MAX_SEARCHES
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn record(tx: &mut TenantTx, address: &str) -> Result<Option<Record>, Error> {
    Ok(records(tx, &[address]).await?.pop().flatten())
}

struct Place {
    kind: &'static str,
    slug: String,
    locale: String,
    market_code: String,
    market_name: String,
}

struct Market {
    host: String,
    code: String,
    name: String,
    default_locale: String,
    locales: Vec<String>,
}

fn place(markets: &[Market], address: &str) -> Option<Place> {
    let url = Url::parse(address).ok()?;
    let market = markets
        .iter()
        .find(|m| Some(m.host.as_str()) == url.host_str())?;
    let mut parts: Vec<&str> = url.path_segments()?.collect();
    parts.pop_if(|last| last.is_empty());
    let first = parts.first()?;
    let foreign = |l: &&String| **l != market.default_locale && l.as_str() == *first;
    let locale = match market.locales.iter().find(foreign) {
        Some(locale) => {
            parts.remove(0);
            locale
        }
        None => &market.default_locale,
    };
    let [kind, slug] = parts[..] else {
        return None;
    };
    let kind = ["p", "c", "pages", "blog"]
        .into_iter()
        .find(|k| *k == kind)?;
    Some(Place {
        kind,
        slug: slug.to_owned(),
        locale: locale.clone(),
        market_code: market.code.clone(),
        market_name: market.name.clone(),
    })
}

async fn records(tx: &mut TenantTx, addresses: &[&str]) -> Result<Vec<Option<Record>>, Error> {
    let markets = sqlx::query_as!(
        Market,
        "SELECT d.hostname AS host, m.code, m.name, m.default_locale, m.locales
         FROM platform.domains d JOIN markets m ON m.id = d.market_id
         WHERE d.tenant_id = $1 AND d.verified_at IS NOT NULL",
        tx.tenant_id()
    )
    .fetch_all(&mut **tx)
    .await?;
    let places: Vec<Option<Place>> = addresses.iter().map(|a| place(&markets, a)).collect();
    let column = |of: fn(&Place) -> &str| -> Vec<String> {
        let texts = places.iter().map(|p| p.as_ref().map_or("", of));
        texts.map(str::to_owned).collect()
    };
    let found = sqlx::query!(
        r#"SELECT w.at AS "at!", e.id AS "id!", e.name AS "name!"
           FROM unnest($1::text[], $2::text[], $3::text[]) WITH ORDINALITY w(kind, locale, slug, at)
           JOIN LATERAL (
               SELECT p.id, t.name FROM product_translations t JOIN products p ON p.id = t.product_id
               WHERE w.kind = 'p' AND t.locale = w.locale AND t.slug = w.slug AND p.status = 'active'
               UNION ALL
               SELECT t.category_id, t.name FROM category_translations t
               WHERE w.kind = 'c' AND t.locale = w.locale AND t.slug = w.slug
               UNION ALL
               SELECT p.id, t.title FROM page_translations t JOIN pages p ON p.id = t.page_id
               WHERE w.kind = CASE p.kind WHEN 'blog_post' THEN 'blog' ELSE 'pages' END
                 AND t.locale = w.locale AND t.slug = w.slug AND p.status = 'published'
           ) e ON true"#,
        &column(|p| p.kind),
        &column(|p| &p.locale),
        &column(|p| &p.slug)
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut records: Vec<Option<Record>> = places.iter().map(|_| None).collect();
    for hit in found {
        let at = usize::try_from(hit.at - 1).unwrap_or(usize::MAX);
        if let (Some(Some(place)), Some(record)) = (places.get(at), records.get_mut(at)) {
            *record = Some(Record {
                entity_type: match place.kind {
                    "p" => EntityType::Product,
                    "c" => EntityType::Category,
                    _ => EntityType::Page,
                },
                id: hit.id,
                name: hit.name,
                locale: place.locale.clone(),
                market_code: place.market_code.clone(),
                market_name: place.market_name.clone(),
            });
        }
    }
    Ok(records)
}
