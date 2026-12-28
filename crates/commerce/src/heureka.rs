use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use platform::http::{Limits, SafeClient};
use platform::mail::Stream;
use platform::queue::{self, NewJob};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::consent::{self, ConsentPurpose, Subject};
use crate::markets::invalid;
use crate::notifications;

pub const REPORT_JOB: &str = "heureka.report";
const KEY_LENGTH: usize = 32;
const ITEM_ID_MAX: usize = 36;
const LIMITS: Limits = Limits {
    max_bytes: 64 * 1024,
    timeout: Duration::from_secs(10),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = HeurekaCountry)]
pub enum Country {
    Cz,
    Sk,
}

impl Country {
    pub const ALL: [Self; 2] = [Self::Cz, Self::Sk];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cz => "cz",
            Self::Sk => "sk",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    fn stored(s: &str) -> Result<Self, Error> {
        Self::parse(s).ok_or_else(|| Error::Internal(format!("unknown Heureka country {s}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = HeurekaOrderStatus)]
pub enum Status {
    /// The order is about to be sent.
    Waiting,
    /// The buyer refused the questionnaire at the checkout.
    Refused,
    /// The buyer objected to marketing earlier, or the shop blocked the address.
    Objected,
    /// The service was switched off before the order was sent.
    SwitchedOff,
    /// The call was started and its answer is not known yet.
    Sending,
    Sent,
    /// Heureka does not know the key.
    WrongKey,
    /// Heureka refused the order for another reason.
    Rejected,
    /// No usable answer: Heureka may have the order. It is never sent again.
    Unclear,
}

impl Status {
    const ALL: [Self; 9] = [
        Self::Waiting,
        Self::Refused,
        Self::Objected,
        Self::SwitchedOff,
        Self::Sending,
        Self::Sent,
        Self::WrongKey,
        Self::Rejected,
        Self::Unclear,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Refused => "refused",
            Self::Objected => "objected",
            Self::SwitchedOff => "switched_off",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::WrongKey => "wrong_key",
            Self::Rejected => "rejected",
            Self::Unclear => "unclear",
        }
    }

    fn stored(s: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or_else(|| Error::Internal(format!("unknown Heureka status {s}")))
    }

    fn answered(status: u16) -> Self {
        match status {
            200..=299 => Self::Sent,
            401 | 403 => Self::WrongKey,
            400..=499 => Self::Rejected,
            _ => Self::Unclear,
        }
    }
}

/// The review questionnaire of one Heureka. Never its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = HeurekaAccount)]
pub struct Account {
    pub country: Country,
    /// The market whose orders are sent; absent until a key is stored.
    pub market_id: Option<Uuid>,
    pub enabled: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = HeurekaAccounts)]
pub struct Accounts {
    pub items: Vec<Account>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = HeurekaAccountInput)]
pub struct AccountInput {
    /// The secret key from the shop's administration at Heureka; left out = the stored one.
    #[serde(default)]
    pub key: Option<String>,
    pub market_id: Uuid,
    pub enabled: bool,
}

/// What happened to an order at Heureka's review questionnaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = HeurekaOrder)]
pub struct OrderReport {
    pub country: Country,
    pub status: Status,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct Heureka {
    secrets: SecretBox,
    http: SafeClient,
    base: Option<String>,
}

impl Heureka {
    pub fn new(secrets: SecretBox, http: SafeClient, base: Option<String>) -> Self {
        Self {
            secrets,
            http,
            base,
        }
    }

    pub fn base_from_env() -> Option<String> {
        let base = std::env::var("HEUREKA_BASE_URL")
            .ok()
            .filter(|b| !b.trim().is_empty())?;
        if std::env::var("APP_ENV").is_ok_and(|e| e == "dev") {
            return Some(base);
        }
        tracing::warn!("HEUREKA_BASE_URL is ignored outside APP_ENV=dev");
        None
    }

    fn url(&self, country: Country) -> String {
        let country = country.as_str();
        let host = match &self.base {
            Some(base) => format!("{base}/{country}"),
            None => format!("https://api.heureka.{country}"),
        };
        format!("{host}/shop-certification/v2/order/log")
    }
}

fn aad(tenant: Uuid, country: Country) -> Vec<u8> {
    format!("heureka:{tenant}:{}", country.as_str()).into_bytes()
}

pub async fn list(tx: &mut TenantTx) -> Result<Accounts, Error> {
    let rows = sqlx::query!("SELECT country, market_id, enabled, updated_at FROM heureka_accounts")
        .fetch_all(&mut **tx)
        .await?;
    let account = |country: Country| {
        let row = rows.iter().find(|r| r.country == country.as_str());
        Account {
            country,
            market_id: row.map(|r| r.market_id),
            enabled: row.is_some_and(|r| r.enabled),
            updated_at: row.map(|r| r.updated_at),
        }
    };
    Ok(Accounts {
        items: Country::ALL.map(account).into(),
    })
}

pub async fn configure(
    tx: &mut TenantTx,
    secrets: &SecretBox,
    actor: &str,
    country: Country,
    input: &AccountInput,
) -> Result<Account, Error> {
    let key = input
        .key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if key.is_some_and(|k| k.len() != KEY_LENGTH || !k.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Err(invalid(
            "invalid_heureka_key",
            "the key has 32 letters and digits",
        ));
    }
    sqlx::query_scalar!("SELECT id FROM markets WHERE id = $1", input.market_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| invalid("unknown_market", "this market does not exist"))?;
    let sealed = key.map(|k| secrets.seal(k.as_bytes(), &aad(tx.tenant_id(), country)));
    let updated_at = sqlx::query_scalar!(
        "INSERT INTO heureka_accounts (tenant_id, country, market_id, key_ciphertext, enabled)
         SELECT $1, $2, $3, k.key, $5
         FROM (SELECT coalesce($4, (SELECT key_ciphertext FROM heureka_accounts
                                    WHERE country = $2)) AS key) k
         WHERE k.key IS NOT NULL
         ON CONFLICT (tenant_id, country) DO UPDATE
         SET market_id = EXCLUDED.market_id, key_ciphertext = EXCLUDED.key_ciphertext,
             enabled = EXCLUDED.enabled, updated_at = now()
         RETURNING updated_at",
        tx.tenant_id(),
        country.as_str(),
        input.market_id,
        sealed,
        input.enabled
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| {
        if crate::unique_violation(&e) {
            Error::Conflict {
                code: "heureka_market_taken",
                detail: "the other Heureka already gets the orders of this market".into(),
            }
        } else {
            e.into()
        }
    })?
    .ok_or_else(|| invalid("heureka_key_missing", "enter the key first"))?;
    audit::record(
        tx,
        actor,
        "heureka_account.updated",
        "heureka_account",
        Some(country.as_str()),
        &json!({
            "market_id": input.market_id,
            "enabled": input.enabled,
            "key_changed": key.is_some(),
        }),
    )
    .await?;
    Ok(Account {
        country,
        market_id: Some(input.market_id),
        enabled: input.enabled,
        updated_at: Some(updated_at),
    })
}

pub async fn offered(tx: &mut TenantTx, market: Uuid) -> Result<Option<Country>, Error> {
    sqlx::query_scalar!(
        "SELECT country FROM heureka_accounts WHERE market_id = $1 AND enabled",
        market
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(|c| Country::stored(&c))
    .transpose()
}

pub async fn capture(
    tx: &mut TenantTx,
    market: Uuid,
    order: Uuid,
    refused: bool,
) -> Result<(), Error> {
    let country = sqlx::query_scalar!(
        "SELECT country FROM heureka_accounts WHERE market_id = $1 AND (enabled OR $2)",
        market,
        refused
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(country) = country else {
        return Ok(());
    };
    let status = if refused {
        Status::Refused
    } else {
        Status::Waiting
    };
    sqlx::query!(
        "INSERT INTO heureka_orders (tenant_id, order_id, country, status)
         VALUES ($1, $2, $3, $4)",
        tx.tenant_id(),
        order,
        country,
        status.as_str()
    )
    .execute(&mut **tx)
    .await?;
    if !refused {
        let mut job = NewJob::new(REPORT_JOB, json!({ "order_id": order }));
        job.tenant_id = Some(tx.tenant_id());
        job.idempotency_key = Some(format!("heureka:{order}"));
        queue::enqueue(&mut **tx, &job).await?;
    }
    Ok(())
}

pub async fn for_order(tx: &mut TenantTx, order: Uuid) -> Result<Option<OrderReport>, Error> {
    sqlx::query!(
        "SELECT country, status, updated_at FROM heureka_orders WHERE order_id = $1",
        order
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(|r| {
        Ok(OrderReport {
            country: Country::stored(&r.country)?,
            status: Status::stored(&r.status)?,
            updated_at: r.updated_at,
        })
    })
    .transpose()
}

pub async fn asks(tx: &mut TenantTx, order: Uuid) -> Result<bool, Error> {
    let report = for_order(tx, order).await?;
    Ok(report.is_some_and(|r| {
        matches!(
            r.status,
            Status::Waiting | Status::Sending | Status::Sent | Status::Unclear
        )
    }))
}

async fn objected(tx: &mut TenantTx, email: &str, customer: Option<Uuid>) -> Result<bool, Error> {
    if notifications::is_suppressed(tx, email, Stream::Marketing).await? {
        return Ok(true);
    }
    let owner = sqlx::query_scalar!(
        "SELECT id FROM customers WHERE email = $1 AND email_verified_at IS NOT NULL",
        email
    )
    .fetch_optional(&mut **tx)
    .await?;
    let mut of_the_address = vec![Subject::Email(email.to_owned())];
    of_the_address.extend(owner.map(Subject::Customer));
    let mut people = vec![of_the_address];
    if let Some(who_ordered) = customer.filter(|c| Some(*c) != owner) {
        people.push(vec![Subject::Customer(who_ordered)]);
    }
    for subjects in &people {
        for purpose in [
            ConsentPurpose::EmailMarketing,
            ConsentPurpose::ReviewInvites,
        ] {
            if consent::latest_any(tx, subjects, purpose).await? == Some(false) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

async fn settle(tx: &mut TenantTx, order: Uuid, status: Status) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE heureka_orders SET status = $2, updated_at = now() WHERE order_id = $1",
        order,
        status.as_str()
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderLog {
    api_key: String,
    email: String,
    order_id: i64,
    product_item_ids: Vec<String>,
}

/// Heureka has no idempotency key, so the attempt is committed before the call and an attempt
/// without a result is never repeated:
/// <https://github.com/heureka/overeno-zakazniky/blob/master/docs/api-documentation-en.md>
pub async fn report(
    db: &PgPool,
    heureka: &Heureka,
    tenant: Uuid,
    order: Uuid,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let Some((country, body)) = start(&mut tx, heureka, order).await? else {
        tx.commit().await?;
        return Ok(());
    };
    tx.commit().await?;

    let body = serde_json::to_vec(&body).map_err(|e| Error::Internal(e.to_string()))?;
    let headers =
        HeaderMap::from_iter([(CONTENT_TYPE, HeaderValue::from_static("application/json"))]);
    let url = heureka.url(country);
    let answer = heureka.http.post(&url, headers, body, LIMITS).await;
    let status = answer.map_or(Status::Unclear, Status::answered);

    let mut tx = tenant_tx(db, tenant).await?;
    settle(&mut tx, order, status).await?;
    tx.commit().await?;
    tracing::info!(%tenant, %order, status = status.as_str(), "order sent to Heureka");
    Ok(())
}

async fn start(
    tx: &mut TenantTx,
    heureka: &Heureka,
    order: Uuid,
) -> Result<Option<(Country, OrderLog)>, Error> {
    let Some(row) = sqlx::query!(
        "SELECT h.country, h.status, o.number, o.email, o.customer_id, a.key_ciphertext AS \"key?\"
         FROM heureka_orders h
         JOIN orders o ON o.id = h.order_id
         LEFT JOIN heureka_accounts a
           ON a.country = h.country AND a.market_id = o.market_id AND a.enabled
         WHERE h.order_id = $1
         FOR UPDATE OF h",
        order
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(None);
    };
    match Status::stored(&row.status)? {
        Status::Waiting => {}
        Status::Sending => {
            settle(tx, order, Status::Unclear).await?;
            return Ok(None);
        }
        _ => return Ok(None),
    }
    let country = Country::stored(&row.country)?;
    let Some(key) = row.key else {
        settle(tx, order, Status::SwitchedOff).await?;
        return Ok(None);
    };
    if objected(tx, &row.email, row.customer_id).await? {
        settle(tx, order, Status::Objected).await?;
        return Ok(None);
    }
    let key = heureka
        .secrets
        .open(&key, &aad(tx.tenant_id(), country))
        .map_err(|e| Error::Internal(e.to_string()))?;
    let api_key = String::from_utf8(key)
        .map_err(|_| Error::Internal("the stored Heureka key is not text".into()))?;
    let mut item_ids = sqlx::query_scalar!(
        "SELECT DISTINCT v.sku FROM order_lines l JOIN variants v ON v.id = l.variant_id
         WHERE l.order_id = $1 ORDER BY v.sku",
        order
    )
    .fetch_all(&mut **tx)
    .await?;
    item_ids.retain(|id| {
        id.len() <= ITEM_ID_MAX
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-".contains(&b))
    });
    sqlx::query!(
        "UPDATE heureka_orders SET status = 'sending', item_ids = $2, updated_at = now()
         WHERE order_id = $1",
        order,
        &item_ids
    )
    .execute(&mut **tx)
    .await?;
    let body = OrderLog {
        api_key,
        email: row.email,
        order_id: row.number,
        product_item_ids: item_ids,
    };
    Ok(Some((country, body)))
}
