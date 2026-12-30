mod google;
mod property;
mod read;

use std::collections::HashMap;
use std::collections::hash_map::Entry;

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
use crate::home::Shown;
use crate::markets::invalid;
use crate::storefront::{self, Context, MarketCtx, PublicUrls, content, pages, product};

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

/// The product, category or page behind an address, in the language of the text it shows.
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
    /// Of the searches that are looked at: on addresses the shop has now, shown at least 10 times.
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
    let before = connected_since(&mut tx).await?;
    tx.commit().await?;
    if !property::covers(&property, &hosts) {
        return Err(Problem::NotCovered.into());
    }
    let readable = async { google.open(&property).await?.readable().await };
    if !readable.await.map_err(|refused| refused.problem)? {
        return Err(Problem::NoAccess.into());
    }

    let mut tx = tenant_tx(db, tenant).await?;
    if connected_since(&mut tx).await? != before {
        return Err(Error::Conflict {
            code: "search_console_changed",
            detail: "the connection was ended or replaced while Google was asked".into(),
        });
    }
    forget_all_but(&mut tx, Some(&property)).await?;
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

async fn connected_since(tx: &mut TenantTx) -> Result<Option<DateTime<Utc>>, Error> {
    Ok(
        sqlx::query_scalar!("SELECT connected_at FROM search_console_connections FOR UPDATE")
            .fetch_optional(&mut **tx)
            .await?,
    )
}

pub fn read_job(tenant: Uuid) -> NewJob<'static> {
    let mut job = NewJob::new(READ_JOB, json!({}));
    job.tenant_id = Some(tenant);
    job.max_attempts = 3;
    job
}

async fn forget_all_but(tx: &mut TenantTx, keep: Option<&str>) -> Result<Option<String>, Error> {
    let property = sqlx::query_scalar!(
        "DELETE FROM search_console_connections WHERE property IS DISTINCT FROM $1
         RETURNING property",
        keep
    )
    .fetch_optional(&mut **tx)
    .await?;
    if property.is_some() {
        sqlx::query!(
            "DELETE FROM ai_proposals WHERE params ? 'search_page' AND status <> 'accepted'"
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(property)
}

pub async fn disconnect(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    if let Some(property) = forget_all_but(tx, None).await? {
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
                  coalesce((SELECT sum(shown) FROM (
                      SELECT sum(impressions) AS shown FROM search_console_rows
                      WHERE day > c.read_through - $1::integer AND page ~ $2
                      GROUP BY page, query HAVING sum(impressions)::bigint >= $3
                  ) looked_at), 0)::bigint AS "impressions!"
           FROM search_console_connections c"#,
        WINDOW_DAYS,
        property::pages(hosts),
        RARE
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
               WHERE day > c.read_through - $1::integer AND page ~ $8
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
        MAX_SEARCHES,
        property::pages(hosts)
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut pages: Vec<Page> = vec![];
    for r in rows {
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

pub(crate) async fn searches(
    tx: &mut TenantTx,
    address: &str,
) -> Result<(Vec<String>, Option<NaiveDate>), Error> {
    let hosts = property::hosts(tx).await?;
    if property::own(address, &hosts).is_none() {
        return Ok((vec![], None));
    }
    let rows = sqlx::query!(
        r#"WITH searches AS (
               SELECT query, sum(impressions)::bigint AS impressions, min(day) AS oldest,
                      sum(r.position * impressions) / sum(impressions) AS place
               FROM search_console_rows r, search_console_connections c
               WHERE page = $1 AND day > c.read_through - $2::integer
               GROUP BY query HAVING sum(impressions)::bigint >= $3
           )
           SELECT query, oldest AS "oldest!" FROM searches
           ORDER BY place BETWEEN $4 AND $5 AND impressions >= $6 DESC, impressions DESC, query
           LIMIT $7"#,
        address,
        WINDOW_DAYS,
        RARE,
        JUST_BELOW.start(),
        JUST_BELOW.end(),
        OFTEN,
        MAX_SEARCHES
    )
    .fetch_all(&mut **tx)
    .await?;
    let oldest = rows.iter().map(|r| r.oldest).min();
    Ok((rows.into_iter().map(|r| r.query).collect(), oldest))
}

pub async fn record(tx: &mut TenantTx, address: &str) -> Result<Option<Record>, Error> {
    Ok(records(tx, &[address]).await?.pop().flatten())
}

struct Place<'a> {
    kind: &'a str,
    slug: &'a str,
    locale: &'a str,
    market: &'a MarketCtx,
}

fn place<'a>(market: &'a MarketCtx, url: &'a Url) -> Option<Place<'a>> {
    let mut parts: Vec<&str> = url.path_segments()?.collect();
    parts.pop_if(|last| last.is_empty());
    let first = parts.first()?;
    let foreign = market.locales_default_first().skip(1).find(|l| l == first);
    if foreign.is_some() {
        parts.remove(0);
    }
    let [kind, slug] = parts[..] else {
        return None;
    };
    Some(Place {
        kind,
        slug,
        locale: foreign.unwrap_or(&market.default_locale),
        market,
    })
}

async fn records(tx: &mut TenantTx, addresses: &[&str]) -> Result<Vec<Option<Record>>, Error> {
    let (urls, now) = (PublicUrls::default(), Utc::now());
    let markets = storefront::markets(tx, &urls).await?;
    let hosts: HashMap<String, Uuid> = sqlx::query!(
        "SELECT d.hostname, m.id FROM platform.domains d JOIN markets m ON m.id = d.market_id
         WHERE d.tenant_id = $1 AND d.verified_at IS NOT NULL",
        tx.tenant_id()
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.hostname, r.id))
    .collect();
    let mut contexts: HashMap<(Uuid, String), Context> = HashMap::new();
    let mut records = vec![];
    for address in addresses {
        let url = Url::parse(address).ok();
        let place = url.as_ref().and_then(|url| {
            let market = hosts.get(url.host_str()?)?;
            place(markets.iter().find(|m| m.id == *market)?, url)
        });
        let Some(place) = place else {
            records.push(None);
            continue;
        };
        let key = (place.market.id, place.locale.to_owned());
        let ctx = match contexts.entry(key) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                let (market, locale) = (place.market.id, Some(place.locale));
                new.insert(storefront::context(tx, &urls, market, locale, now).await?)
            }
        };
        records.push(shown(tx, ctx, place.kind, place.slug).await?);
    }
    Ok(records)
}

async fn shown(
    tx: &mut TenantTx,
    ctx: &Context,
    kind: &str,
    slug: &str,
) -> Result<Option<Record>, Error> {
    let page = |p: content::Found| (EntityType::Page, p.id, p.title, p.locale);
    let found = match kind {
        "p" => product::find(tx, ctx, slug)
            .await?
            .map(|(id, _, text)| (EntityType::Product, id, text.name, text.locale)),
        "c" => pages::find_category(tx, ctx, slug)
            .await?
            .map(|c| (EntityType::Category, c.id, c.name, c.locale)),
        "pages" => content::find(tx, ctx, slug, content::CMS, Shown::Live)
            .await?
            .map(page),
        "blog" => content::find(tx, ctx, slug, content::POSTS, Shown::Live)
            .await?
            .map(page),
        _ => None,
    };
    Ok(found.map(|(entity_type, id, name, locale)| Record {
        entity_type,
        id,
        name,
        locale,
        market_code: ctx.market.code.clone(),
        market_name: ctx.market.name.clone(),
    }))
}
