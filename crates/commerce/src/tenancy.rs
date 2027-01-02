//! Tenants, domains and staff membership (spec §5.1, §5.3, A8, A29).

use chrono::{DateTime, Utc};
use platform::Error;
use platform::config::{DomainConfig, is_local};
use platform::db::{TenantTx, tenant_tx};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::checkout_access::ShopOrigin;
use crate::closing::{self, ClosedShop};
use crate::domain_checks::{self, DnsCheck, DomainRecord};
use crate::markets::HomeMarket;
use crate::{audit, capability, id, plans, pricing, storefront, themes, unique_violation};

/// Staff roles, weakest first (spec §5.3). `staff` has no settings, payment config, staff
/// management or exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Staff,
    Admin,
    Owner,
}

impl Role {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "staff" => Some(Self::Staff),
            "admin" => Some(Self::Admin),
            "owner" => Some(Self::Owner),
            _ => None,
        }
    }
}

const RESERVED_SLUGS: &[&str] = &[
    "admin",
    "api",
    "auth",
    "mail",
    "s3",
    "checkout",
    "www",
    "edge",
    "internal",
    "static",
    "accounts",
    "developers",
    "app",
    "apps",
    "assets",
    "autoconfig",
    "autodiscover",
    "billing",
    "cdn",
    "dev",
    "docs",
    "ftp",
    "help",
    "login",
    "media",
    "mocks",
    "ns1",
    "ns2",
    "shops",
    "signup",
    "smtp",
    "status",
    "support",
];

pub fn validate_slug(slug: &str) -> Result<(), Error> {
    let bytes = slug.as_bytes();
    let ok = (1..=63).contains(&bytes.len())
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.starts_with("preview-")
        && !slug.contains("--");
    if !ok {
        return Err(invalid(
            "invalid_slug",
            "slug must be 1-63 lowercase letters, digits or single inner hyphens",
        ));
    }
    if RESERVED_SLUGS.contains(&slug) {
        return Err(invalid("reserved_slug", "slug is reserved by the platform"));
    }
    Ok(())
}

/// Lowercases, drops a `:port` and a trailing dot, and checks DNS hostname syntax.
pub fn normalize_host(host: &str) -> Result<String, Error> {
    let host = host.trim().to_ascii_lowercase();
    let host = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            name.to_owned()
        }
        _ => host,
    };
    let host = host.strip_suffix('.').unwrap_or(&host).to_owned();
    let labels_ok = host.split('.').all(|l| {
        (1..=63).contains(&l.len())
            && l.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    });
    if host.len() > 253 || !host.contains('.') || !labels_ok {
        return Err(invalid("invalid_hostname", "not a valid hostname"));
    }
    Ok(host)
}

fn invalid(code: &'static str, detail: &str) -> Error {
    Error::Validation {
        code,
        detail: detail.into(),
    }
}

/// Where a merchant with a running shop comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MovingFrom {
    Shopify,
    Shoptet,
    Woocommerce,
    Other,
}

pub struct NewTenant<'a> {
    pub slug: &'a str,
    pub name: &'a str,
    pub owner_user_id: &'a str,
    pub owner_email: &'a str,
    pub signup_user_id: Option<&'a str>,
    pub home: &'a HomeMarket,
    pub shop_domain: &'a str,
    pub moving_from: Option<MovingFrom>,
    pub trial: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedTenant {
    pub tenant_id: Uuid,
    pub market_id: Uuid,
    pub hostname: String,
}

fn shop_hostname(slug: &str, shop_domain: &str) -> String {
    format!("{slug}.{shop_domain}")
}

pub async fn address_is_free(db: &PgPool, slug: &str, shop_domain: &str) -> Result<bool, Error> {
    validate_slug(slug)?;
    Ok(sqlx::query_scalar!(
        r#"SELECT NOT EXISTS (SELECT 1 FROM platform.tenants WHERE slug = $1)
              AND NOT EXISTS (SELECT 1 FROM platform.hostname_claims WHERE hostname = $2)
                  AS "free!""#,
        slug,
        shop_hostname(slug, shop_domain)
    )
    .fetch_one(db)
    .await?)
}

pub async fn create_tenant(db: &PgPool, t: &NewTenant<'_>) -> Result<CreatedTenant, Error> {
    validate_slug(t.slug)?;
    let name = t.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(invalid("invalid_name", "name must be 1-200 characters"));
    }
    let tenant_id = id::new_id();
    let hostname = shop_hostname(t.slug, t.shop_domain);
    let settings = t
        .moving_from
        .map_or_else(|| json!({}), |from| json!({ "moving_from": from }));

    let mut tx = tenant_tx(db, tenant_id).await?;
    sqlx::query!(
        "INSERT INTO platform.tenants (id, slug, name, signup_user_id, settings, plan, trial_ends_at)
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $6::timestamptz IS NULL THEN 'standard' ELSE 'trial' END, $6)",
        tenant_id,
        t.slug,
        name,
        t.signup_user_id,
        settings,
        t.trial.then(|| Utc::now() + chrono::Duration::days(crate::plans::TRIAL_DAYS))
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        let constraint = e.as_database_error().and_then(|d| d.constraint());
        if constraint == Some("tenants_signup_user_id") {
            Error::Conflict {
                code: "store_limit_reached",
                detail: "you already created a store".into(),
            }
        } else if unique_violation(&e) {
            Error::Conflict {
                code: "already_exists",
                detail: format!("tenant {} already exists", t.slug),
            }
        } else {
            e.into()
        }
    })?;
    let market_id = sqlx::query_scalar!(
        "INSERT INTO markets (tenant_id, code, name, country_codes, currency, default_locale, locales, is_default)
         VALUES ($1, $2, $3, ARRAY[$4::text], $5, $6, ARRAY[$6], true)
         RETURNING id",
        tenant_id,
        t.home.country.to_ascii_lowercase(),
        t.home.name,
        t.home.country,
        t.home.currency.code(),
        t.home.locale
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "WITH domain AS (
             INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at)
             VALUES ($1, $2, $3, true, now())
             RETURNING hostname, tenant_id
         )
         INSERT INTO platform.hostname_claims (hostname, tenant_id, platform_issued)
         SELECT hostname, tenant_id, true FROM domain",
        hostname,
        tenant_id,
        market_id
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if unique_violation(&e) {
            Error::Conflict {
                code: "already_exists",
                detail: format!("domain {hostname} is already registered"),
            }
        } else {
            domain_error(e, &hostname)
        }
    })?;
    sqlx::query!(
        "INSERT INTO staff_members (tenant_id, user_id, email, role) VALUES ($1, $2, $3, 'owner')",
        tenant_id,
        t.owner_user_id,
        t.owner_email
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO platform.storefront_tokens (token, tenant_id) VALUES ($1, $2)",
        new_storefront_token(),
        tenant_id
    )
    .execute(&mut *tx)
    .await?;
    themes::assign_default(&mut tx, audit::PLATFORM_ACTOR).await?;
    pricing::start_price_list(
        &mut tx,
        audit::PLATFORM_ACTOR,
        market_id,
        t.home.currency.code(),
        t.home.locale,
    )
    .await?;
    audit::record(
        &mut tx,
        audit::PLATFORM_ACTOR,
        "tenant.created",
        "tenant",
        Some(&tenant_id.to_string()),
        &json!({ "slug": t.slug, "name": name, "owner": t.owner_user_id, "country": t.home.country }),
    )
    .await?;
    platform::queue::publish(
        &mut *tx,
        "tenant.created",
        &json!({ "tenant_id": tenant_id, "slug": t.slug }),
    )
    .await?;
    tx.commit().await?;
    Ok(CreatedTenant {
        tenant_id,
        market_id,
        hostname,
    })
}

pub async fn moving_from(tx: &mut TenantTx) -> Result<Option<MovingFrom>, Error> {
    let stored = sqlx::query_scalar!(
        "SELECT settings -> 'moving_from' FROM platform.tenants WHERE id = $1",
        tx.tenant_id()
    )
    .fetch_one(&mut **tx)
    .await?;
    stored
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| Error::Internal(format!("moving_from: {e}")))
}

#[derive(Debug, Clone, Serialize)]
pub struct Domain {
    pub hostname: String,
    pub verification_token: String,
    pub verified: bool,
}

pub fn txt_name(host: &str) -> String {
    format!("_commerce-verification.{host}")
}

pub fn txt_value(token: &str) -> String {
    format!("commerce-verification={token}")
}

impl Domain {
    pub fn txt_name(&self) -> String {
        txt_name(&self.hostname)
    }

    pub fn txt_value(&self) -> String {
        txt_value(&self.verification_token)
    }
}

const MAX_DOMAINS: i64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DomainState {
    /// Not proven yet, or a record is missing or wrong.
    WaitingDns,
    /// The records are right; the address has no valid certificate yet.
    WaitingCertificate,
    Working,
}

/// A shop's domain as the admin shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ShopDomain {
    pub hostname: String,
    pub market_id: Uuid,
    /// The market's other domains redirect here once it works.
    pub is_main: bool,
    /// Given by the platform: nothing to set up, and it cannot be removed.
    pub is_platform: bool,
    pub state: DomainState,
    /// The name cannot be connected to this shop, whatever its records say.
    pub unavailable: bool,
    pub records: Vec<DomainRecord>,
    pub checked_at: Option<DateTime<Utc>>,
    /// When it is checked again by itself; absent when the checks ended.
    pub next_check_at: Option<DateTime<Utc>>,
}

pub async fn domains(tx: &mut TenantTx, cfg: &DomainConfig) -> Result<Vec<ShopDomain>, Error> {
    let rows = sqlx::query!(
        r#"SELECT d.hostname, d.market_id, d.is_primary, d.verification_token, d.dns_check,
                  d.checked_at, d.next_check_at, d.verified_at IS NOT NULL AS "verified!",
                  d.certificate_at IS NOT NULL AS "certificate!",
                  platform.is_platform_hostname(d.hostname) AS "platform!",
                  EXISTS (SELECT 1 FROM platform.hostname_claims c
                          WHERE c.hostname = d.hostname AND c.tenant_id <> d.tenant_id) AS "unavailable!"
           FROM platform.domains d WHERE d.tenant_id = $1
           ORDER BY d.is_primary DESC, d.created_at, d.hostname"#,
        tx.tenant_id()
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter()
        .map(|r| {
            let check: DnsCheck = r
                .dns_check
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| Error::Internal(format!("dns_check of {}: {e}", r.hostname)))?
                .unwrap_or_default();
            let state = if r.platform || r.certificate {
                DomainState::Working
            } else if r.verified && check.addresses_ok() {
                DomainState::WaitingCertificate
            } else {
                DomainState::WaitingDns
            };
            Ok(ShopDomain {
                records: if r.platform {
                    vec![]
                } else {
                    domain_checks::records(cfg, &r.hostname, &r.verification_token, &check)
                },
                hostname: r.hostname,
                market_id: r.market_id,
                is_main: r.is_primary,
                is_platform: r.platform,
                state,
                unavailable: r.unavailable,
                checked_at: r.checked_at,
                next_check_at: r.next_check_at,
            })
        })
        .collect()
}

pub async fn add_domain(
    db: &PgPool,
    tenant_slug: &str,
    host: &str,
    market_code: Option<&str>,
    primary: bool,
) -> Result<Domain, Error> {
    let tenant_id = sqlx::query_scalar!(
        "SELECT id FROM platform.tenants WHERE slug = $1",
        tenant_slug
    )
    .fetch_optional(db)
    .await?
    .ok_or(Error::NotFound)?;

    let mut tx = tenant_tx(db, tenant_id).await?;
    let market_id = sqlx::query_scalar!(
        "SELECT id FROM markets WHERE ($1::text IS NULL AND is_default) OR code = $1",
        market_code
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::NotFound)?;
    let domain =
        add_market_domain(&mut tx, audit::PLATFORM_ACTOR, market_id, host, primary).await?;
    tx.commit().await?;
    Ok(domain)
}

fn check_custom_host(host: &str) -> Result<(), Error> {
    if host.parse::<std::net::IpAddr>().is_ok() || psl::domain_str(host).is_none() {
        return Err(invalid(
            "invalid_hostname",
            "not a domain name a shop can use",
        ));
    }
    if host.starts_with("checkout.") || host.starts_with("preview-") {
        return Err(invalid(
            "reserved_hostname",
            "names starting with checkout. or preview- are used by the platform",
        ));
    }
    Ok(())
}

pub async fn add_market_domain(
    tx: &mut TenantTx,
    actor: &str,
    market_id: Uuid,
    host: &str,
    primary: bool,
) -> Result<Domain, Error> {
    let host = normalize_host(host)?;
    let tenant_id = tx.tenant_id();
    let local = is_local(&host);
    if !local {
        check_custom_host(&host)?;
        if primary {
            return Err(not_ready(&host));
        }
    }
    sqlx::query_scalar!("SELECT id FROM markets WHERE id = $1", market_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    let seen = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM platform.hostname_claims
                          WHERE hostname = $1 AND tenant_id <> $2) AS "unavailable!",
                  (SELECT count(*) FROM platform.domains WHERE tenant_id = $2) AS "count!""#,
        host,
        tenant_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if seen.unavailable {
        return Err(unavailable(&host));
    }
    if seen.count >= MAX_DOMAINS {
        return Err(Error::Conflict {
            code: "too_many_domains",
            detail: format!("a shop can have at most {MAX_DOMAINS} domains"),
        });
    }
    if primary {
        clear_main(tx, market_id).await?;
    }
    let (first_check, check_until) = domain_checks::window();
    let token = sqlx::query_scalar!(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at,
                                       next_check_at, check_until)
         VALUES ($1, $2, $3, $4, CASE WHEN $5 THEN now() END,
                 CASE WHEN NOT $5 THEN $6::timestamptz END,
                 CASE WHEN NOT $5 THEN $7::timestamptz END)
         RETURNING verification_token",
        host,
        tenant_id,
        market_id,
        primary,
        local,
        first_check,
        check_until
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| domain_error(e, &host))?;
    if !local {
        domain_checks::schedule(tx, &host, first_check).await?;
    }
    audit::record(
        tx,
        actor,
        "domain.added",
        "domain",
        Some(&host),
        &json!({ "market_id": market_id, "primary": primary }),
    )
    .await?;
    domain_changed(tx, &host).await?;
    Ok(Domain {
        hostname: host,
        verification_token: token,
        verified: local,
    })
}

async fn clear_main(tx: &mut TenantTx, market_id: Uuid) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        "UPDATE platform.domains SET is_primary = false
         WHERE tenant_id = $1 AND market_id = $2 AND is_primary RETURNING hostname",
        tx.tenant_id(),
        market_id
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn domain_changed(tx: &mut TenantTx, host: &str) -> Result<(), Error> {
    platform::queue::publish(
        &mut **tx,
        storefront::purge::DOMAIN_CHANGED_EVENT,
        &json!({ "hostname": host }),
    )
    .await?;
    Ok(())
}

fn unavailable(host: &str) -> Error {
    Error::Conflict {
        code: "domain_unavailable",
        detail: format!("{host} cannot be connected; contact support"),
    }
}

fn not_ready(host: &str) -> Error {
    Error::Conflict {
        code: "domain_not_ready",
        detail: format!("{host} can become the main domain once it works"),
    }
}

fn domain_error(e: sqlx::Error, host: &str) -> Error {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some("domains_pkey" | "domains_hostname_tenant_market") => Error::Conflict {
            code: "already_exists",
            detail: format!("{host} is already one of the shop's domains"),
        },
        Some("domains_one_holder" | "hostname_claims_pkey") => unavailable(host),
        Some("account_domain") => invalid(
            "reserved_hostname",
            "the hostname is reserved for customer accounts",
        ),
        _ => e.into(),
    }
}

pub async fn verify_domain(db: &PgPool, host: &str, txt_records: &[String]) -> Result<bool, Error> {
    let host = normalize_host(host)?;
    let added = sqlx::query!(
        r#"SELECT tenant_id, verification_token, verified_at IS NOT NULL AS "verified!"
           FROM platform.domains WHERE hostname = $1 ORDER BY created_at, tenant_id"#,
        host
    )
    .fetch_all(db)
    .await?;
    if added.is_empty() {
        return Err(Error::NotFound);
    }
    let proven = added.iter().find(|d| {
        let value = txt_value(&d.verification_token);
        !d.verified && txt_records.iter().any(|r| r.trim() == value)
    });
    let Some(proven) = proven else {
        return Ok(added.iter().any(|d| d.verified));
    };
    let mut tx = tenant_tx(db, proven.tenant_id).await?;
    let market = sqlx::query_scalar!(
        "UPDATE platform.domains d
         SET verified_at = now(),
             is_primary = NOT EXISTS (SELECT 1 FROM platform.domains m
                                      WHERE m.market_id = d.market_id AND m.is_primary)
         WHERE tenant_id = $1 AND hostname = $2 AND verified_at IS NULL
         RETURNING market_id",
        proven.tenant_id,
        host
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| domain_error(e, &host))?;
    if let Some(market) = market {
        audit::record(
            &mut tx,
            audit::PLATFORM_ACTOR,
            "domain.verified",
            "domain",
            Some(&host),
            &json!({ "market_id": market }),
        )
        .await?;
        domain_changed(&mut tx, &host).await?;
    }
    tx.commit().await?;
    Ok(true)
}

struct Held {
    hostname: String,
    market_id: Uuid,
    is_main: bool,
    works: bool,
    platform: bool,
}

async fn held(tx: &mut TenantTx, host: &str) -> Result<Held, Error> {
    let host = normalize_host(host)?;
    sqlx::query_as!(
        Held,
        r#"SELECT d.hostname, d.market_id, d.is_primary AS is_main,
                  d.certificate_at IS NOT NULL OR (d.verified_at IS NOT NULL
                      AND platform.is_platform_hostname(d.hostname)) AS "works!",
                  platform.is_platform_hostname(d.hostname) AS "platform!"
           FROM platform.domains d
           WHERE d.tenant_id = $1 AND d.market_id = (SELECT market_id FROM platform.domains
                                                     WHERE tenant_id = $1 AND hostname = $2)
           ORDER BY d.hostname FOR UPDATE"#,
        tx.tenant_id(),
        host
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .find(|d| d.hostname == host)
    .ok_or(Error::NotFound)
}

pub async fn make_main_domain(tx: &mut TenantTx, actor: &str, host: &str) -> Result<(), Error> {
    let d = held(tx, host).await?;
    if d.is_main {
        return Ok(());
    }
    if !d.works {
        return Err(not_ready(&d.hostname));
    }
    let before = set_main(tx, d.market_id, &d.hostname).await?;
    audit::record(
        tx,
        actor,
        "domain.made_main",
        "domain",
        Some(&d.hostname),
        &json!({ "market_id": d.market_id, "before": before }),
    )
    .await?;
    domain_changed(tx, &d.hostname).await
}

async fn set_main(tx: &mut TenantTx, market_id: Uuid, host: &str) -> Result<Option<String>, Error> {
    let before = clear_main(tx, market_id).await?;
    sqlx::query!(
        "UPDATE platform.domains SET is_primary = true WHERE tenant_id = $1 AND hostname = $2",
        tx.tenant_id(),
        host
    )
    .execute(&mut **tx)
    .await?;
    Ok(before)
}

pub async fn remove_domain(tx: &mut TenantTx, actor: &str, host: &str) -> Result<(), Error> {
    let d = held(tx, host).await?;
    if d.platform {
        return Err(Error::Conflict {
            code: "platform_domain",
            detail: "the platform's address cannot be removed".into(),
        });
    }
    let rest = sqlx::query!(
        r#"SELECT hostname, platform.is_platform_hostname(hostname) AS "platform!"
           FROM platform.domains
           WHERE tenant_id = $1 AND market_id = $2 AND hostname <> $3
             AND verified_at IS NOT NULL
           ORDER BY created_at, hostname"#,
        tx.tenant_id(),
        d.market_id,
        d.hostname
    )
    .fetch_all(&mut **tx)
    .await?;
    if d.is_main && rest.iter().any(|o| !o.platform) {
        return Err(Error::Conflict {
            code: "main_domain",
            detail: "make another domain the main one, or remove the others, first".into(),
        });
    }
    sqlx::query!(
        "DELETE FROM platform.domains WHERE tenant_id = $1 AND hostname = $2",
        tx.tenant_id(),
        d.hostname
    )
    .execute(&mut **tx)
    .await?;
    let main = rest.first().filter(|_| d.is_main).map(|o| &o.hostname);
    if let Some(main) = main {
        set_main(tx, d.market_id, main).await?;
    }
    audit::record(
        tx,
        actor,
        "domain.removed",
        "domain",
        Some(&d.hostname),
        &json!({ "market_id": d.market_id, "main": main }),
    )
    .await?;
    domain_changed(tx, &d.hostname).await
}

/// Inserts the platform's account domain (A1) if missing. Its trigger refuses a domain that
/// covers a shop hostname.
pub async fn ensure_account_domain(db: &PgPool, domain: &str) -> Result<(), Error> {
    let domain = normalize_host(domain)?;
    sqlx::query!(
        "INSERT INTO platform.account_domains (domain) VALUES ($1) ON CONFLICT (domain) DO NOTHING",
        domain
    )
    .execute(db)
    .await
    .map_err(|e| {
        if e.as_database_error().and_then(|d| d.constraint()) == Some("account_domain") {
            invalid(
                "account_domain_covers_shop",
                "the account domain covers a shop hostname",
            )
        } else {
            e.into()
        }
    })?;
    Ok(())
}

/// The account origin's label of a market: `<slug>` for the default market,
/// `<market code>--<slug>` otherwise (A1). Not length-checked; see [`account_label`].
pub fn account_host_label(slug: &str, market_code: &str, is_default: bool) -> String {
    if is_default {
        slug.to_owned()
    } else {
        format!("{market_code}--{slug}")
    }
}

/// [`account_host_label`], refused when it does not fit a DNS label.
pub fn account_label(slug: &str, market_code: &str, is_default: bool) -> Result<String, Error> {
    let label = account_host_label(slug, market_code, is_default);
    if label.len() > 63 {
        return Err(invalid(
            "account_label_too_long",
            "market code and tenant slug together exceed 61 characters",
        ));
    }
    Ok(label)
}

/// Which origin a resolved host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    Shop,
    /// `<label>.<account domain>`: customer accounts only (A1).
    Account,
}

/// What the edge needs to serve a hostname (spec §5.1, `GET /internal/v1/resolve`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Resolved {
    pub hostname: String,
    pub kind: HostKind,
    /// The market's shop host: `hostname` itself for a shop, the market's primary domain for
    /// an account origin.
    pub shop_hostname: String,
    /// The market's main domain, when it works and this host is another of its domains: the
    /// edge sends page reads there.
    pub redirect_hostname: Option<String>,
    /// The market's account origin label ([`account_host_label`]).
    pub account_label: String,
    pub tenant_id: Uuid,
    pub tenant_slug: String,
    pub market_id: Uuid,
    pub market_code: String,
    pub currency: String,
    pub default_locale: String,
    pub locales: Vec<String>,
    pub country_codes: Vec<String>,
    /// The tenant's public storefront token (§5.5); the edge injects it, never the browser.
    pub storefront_token: String,
    /// Active theme artifact; `None` until a theme is published for the tenant.
    pub theme_artifact: Option<String>,
    /// Earlier artifacts whose `/_astro/*` assets stay served (A22).
    pub retained_artifacts: Vec<String>,
    /// Colours, fonts and corners saved for `theme_artifact`; absent while its own values count.
    #[schema(value_type = Option<Object>)]
    pub look: Option<serde_json::Value>,
    /// The platform checkout artifact (same for every tenant, §9.4).
    pub checkout_artifact: Option<String>,
    /// Checkout policy of each exact origin of this hostname. An origin without one is isolated.
    pub checkout_origins: Vec<CheckoutOriginPolicy>,
    /// The running A/B experiment (SHOP-96); the edge asks for an arm only while it is set.
    pub experiment: Option<crate::experiments::ExperimentRef>,
    /// Whether AI assistants may use the shop over MCP.
    pub assistant_access: bool,
    /// When the shop stops selling unless somebody pays before. Ask again from that moment on:
    /// time alone closes a shop.
    pub closes_at: Option<DateTime<Utc>>,
    /// Set while the shop is closed for visitors.
    pub closed: Option<ClosedShop>,
}

/// Where checkout runs for one exact shop origin (same-origin-checkout.md, Routing).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutMode {
    Isolated,
    SameOrigin,
}

impl CheckoutMode {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "isolated" => Some(Self::Isolated),
            "same_origin" => Some(Self::SameOrigin),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Isolated => "isolated",
            Self::SameOrigin => "same_origin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CheckoutOriginPolicy {
    /// As browsers serialize it: scheme, host and a non-default port (`https://shop.example`).
    pub origin: String,
    pub mode: CheckoutMode,
    /// Every mode switch increments it; credentials record the generation they were issued under.
    pub mode_generation: i64,
    /// The origin itself in same-origin mode, `checkout.<host>` in isolated mode.
    pub checkout_origin: String,
}

/// The version of the full-history attestation text a merchant accepts (docs/runbook.md).
pub const ATTESTATION_VERSION: i32 = 1;

/// What is known about everything an exact origin ever served (same-origin-checkout.md, C3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OriginHistory {
    /// Same-origin checkout stays off.
    UnknownOrUsed,
    /// A platform hostname, claimed by this tenant from its first response and never
    /// reassigned.
    PlatformNeverReassigned,
    /// A custom domain whose merchant attested that it never served a site outside the platform.
    MerchantAttestedNeverServed,
}

impl OriginHistory {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "unknown_or_used" => Some(Self::UnknownOrUsed),
            "platform_never_reassigned" => Some(Self::PlatformNeverReassigned),
            "merchant_attested_never_served" => Some(Self::MerchantAttestedNeverServed),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::UnknownOrUsed => "unknown_or_used",
            Self::PlatformNeverReassigned => "platform_never_reassigned",
            Self::MerchantAttestedNeverServed => "merchant_attested_never_served",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Attestation {
    /// The staff user who attested.
    pub by: String,
    pub at: DateTime<Utc>,
    /// The version of the attestation text they accepted.
    pub version: i32,
}

/// The checkout policy of one exact origin of the tenant, as the admin sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CheckoutOrigin {
    pub origin: String,
    pub mode: CheckoutMode,
    pub mode_generation: i64,
    pub history: OriginHistory,
    /// Present when `history` is `merchant_attested_never_served`.
    pub attestation: Option<Attestation>,
    /// A hostname the platform gave: its history is the platform's own claim. Any other needs
    /// the merchant's attestation.
    pub platform_hostname: bool,
}

pub async fn checkout_origins(tx: &mut TenantTx) -> Result<Vec<CheckoutOrigin>, Error> {
    let rows = sqlx::query!(
        r#"SELECT origin AS "origin!", mode, mode_generation, history, attested_by, attested_at,
                  attestation_version,
                  platform.is_platform_hostname(hostname) AS "platform_hostname!"
           FROM platform.checkout_origins WHERE tenant_id = $1 ORDER BY origin"#,
        tx.tenant_id()
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter()
        .map(|r| {
            let mode = CheckoutMode::parse(&r.mode)
                .ok_or_else(|| Error::Internal(format!("checkout mode {}", r.mode)))?;
            let history = OriginHistory::parse(&r.history)
                .ok_or_else(|| Error::Internal(format!("origin history {}", r.history)))?;
            let attestation = match (r.attested_by, r.attested_at, r.attestation_version) {
                (Some(by), Some(at), Some(version)) => Some(Attestation { by, at, version }),
                _ => None,
            };
            Ok(CheckoutOrigin {
                origin: r.origin,
                mode,
                mode_generation: r.mode_generation,
                history,
                attestation,
                platform_hostname: r.platform_hostname,
            })
        })
        .collect()
}

pub async fn checkout_origin(
    tx: &mut TenantTx,
    origin: &ShopOrigin,
) -> Result<CheckoutOrigin, Error> {
    checkout_origins(tx)
        .await?
        .into_iter()
        .find(|o| o.origin == origin.as_str())
        .ok_or(Error::NotFound)
}

/// Records what is known about the origin's whole history (C3), never its mode. A platform
/// hostname records its platform claim, which must be complete (`409 origin_history_unknown`)
/// and takes no attestation (`409 platform_hostname`). A custom domain records the merchant's
/// attestation of [`ATTESTATION_VERSION`] by `actor`, now.
pub async fn record_origin_history(
    tx: &mut TenantTx,
    actor: &str,
    origin: &ShopOrigin,
    attestation_version: Option<i32>,
) -> Result<CheckoutOrigin, Error> {
    let platform = sqlx::query_scalar!(
        r#"SELECT platform.is_platform_hostname(hostname) AS "platform!"
           FROM platform.checkout_origins WHERE origin = $1 AND tenant_id = $2"#,
        origin.as_str(),
        tx.tenant_id()
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    let (history, version) = match (platform, attestation_version) {
        (true, None) => (OriginHistory::PlatformNeverReassigned, None),
        (true, Some(_)) => {
            return Err(Error::Conflict {
                code: "platform_hostname",
                detail:
                    "a platform hostname's history is the platform's own; it takes no attestation"
                        .into(),
            });
        }
        (false, Some(ATTESTATION_VERSION)) => (
            OriginHistory::MerchantAttestedNeverServed,
            Some(ATTESTATION_VERSION),
        ),
        (false, Some(_)) => {
            return Err(invalid(
                "unsupported_attestation_version",
                &format!("the current attestation is version {ATTESTATION_VERSION}"),
            ));
        }
        (false, None) => {
            return Err(invalid(
                "attestation_required",
                "a custom domain needs the merchant's full-history attestation",
            ));
        }
    };
    sqlx::query!(
        "UPDATE platform.checkout_origins
         SET history = $3, attestation_version = $4,
             attested_by = CASE WHEN $4::integer IS NULL THEN NULL ELSE $5 END,
             attested_at = CASE WHEN $4::integer IS NULL THEN NULL ELSE now() END
         WHERE origin = $1 AND tenant_id = $2",
        origin.as_str(),
        tx.tenant_id(),
        history.as_str(),
        version,
        actor
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        if e.as_database_error().and_then(|d| d.constraint())
            == Some("checkout_origins_platform_history")
        {
            Error::Conflict {
                code: "origin_history_unknown",
                detail: "the platform claim of this hostname is incomplete".into(),
            }
        } else {
            e.into()
        }
    })?;
    let recorded = checkout_origin(tx, origin).await?;
    audit::record(
        tx,
        actor,
        "checkout_origin.history_recorded",
        "checkout_origin",
        Some(origin.as_str()),
        &json!({
            "history": recorded.history,
            "attestation_version": version,
            "mode": recorded.mode,
            "mode_generation": recorded.mode_generation,
        }),
    )
    .await?;
    Ok(recorded)
}

/// Resolves a verified domain of an active tenant, or an account origin of one of its
/// markets; `None` for anything else.
pub async fn resolve_host(db: &PgPool, host: &str) -> Result<Option<Resolved>, Error> {
    let Ok(host) = normalize_host(host) else {
        return Ok(None);
    };
    let label = sqlx::query_scalar!(
        r#"SELECT left($1, length($1) - length(domain) - 1) AS "label!"
           FROM platform.account_domains WHERE $1 LIKE '%.' || domain"#,
        host
    )
    .fetch_optional(db)
    .await?;
    let Some(label) = label else {
        return resolve_shop(db, host).await;
    };
    let Some(shop_host) = account_shop_host(db, &label).await? else {
        return Ok(None);
    };
    Ok(resolve_shop(db, shop_host).await?.map(|r| Resolved {
        hostname: host,
        kind: HostKind::Account,
        ..r
    }))
}

async fn account_shop_host(db: &PgPool, label: &str) -> Result<Option<String>, Error> {
    if label.contains('.') {
        return Ok(None);
    }
    let (code, slug) = match label.rsplit_once("--") {
        Some((code, slug)) => (Some(code), slug),
        None => (None, label),
    };
    let Some(tenant_id) =
        sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE slug = $1", slug)
            .fetch_optional(db)
            .await?
    else {
        return Ok(None);
    };
    let mut tx = tenant_tx(db, tenant_id).await?;
    let host = sqlx::query_scalar!(
        "SELECT (SELECT d.hostname FROM platform.domains d
                 WHERE d.market_id = m.id AND d.verified_at IS NOT NULL
                 ORDER BY d.is_primary DESC, d.hostname LIMIT 1)
         FROM markets m
         WHERE CASE WHEN $1::text IS NULL THEN m.is_default
                    ELSE m.code = $1 AND NOT m.is_default END",
        code
    )
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    tx.commit().await?;
    Ok(host)
}

async fn resolve_shop(db: &PgPool, host: String) -> Result<Option<Resolved>, Error> {
    let Some(d) = sqlx::query!(
        r#"SELECT d.tenant_id, d.market_id, t.slug, t.name, s.token AS "token?",
                t.settings -> 'assistant_access' IS DISTINCT FROM 'false'::jsonb
                    AS "assistant_access!",
                (SELECT m.hostname FROM platform.domains m
                 WHERE m.market_id = d.market_id AND m.is_primary AND m.verified_at IS NOT NULL
                   AND m.certificate_at IS NOT NULL AND m.hostname <> d.hostname
                ) AS "redirect_hostname?"
         FROM platform.domains d JOIN platform.tenants t ON t.id = d.tenant_id
         LEFT JOIN platform.storefront_tokens s ON s.tenant_id = t.id AND s.expires_at IS NULL
         WHERE d.hostname = $1 AND d.verified_at IS NOT NULL AND t.status = 'active'"#,
        host
    )
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let token = d.token.ok_or_else(|| {
        Error::Internal(format!("tenant {} has no storefront token", d.tenant_id))
    })?;
    let checkout_artifact = themes::channel(db, themes::CHECKOUT).await?;
    let checkout_origins = sqlx::query!(
        r#"SELECT origin AS "origin!", mode, mode_generation FROM platform.checkout_origins
           WHERE hostname = $1 ORDER BY origin"#,
        host
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| {
        let mode = CheckoutMode::parse(&r.mode)
            .ok_or_else(|| Error::Internal(format!("checkout mode {}", r.mode)))?;
        let checkout_origin = match mode {
            CheckoutMode::SameOrigin => r.origin.clone(),
            CheckoutMode::Isolated => storefront::checkout_base(&r.origin),
        };
        Ok(CheckoutOriginPolicy {
            origin: r.origin,
            mode,
            mode_generation: r.mode_generation,
            checkout_origin,
        })
    })
    .collect::<Result<_, Error>>()?;
    let mut tx = tenant_tx(db, d.tenant_id).await?;
    let m = sqlx::query!(
        "SELECT code, currency, default_locale, locales, country_codes, is_default
         FROM markets WHERE id = $1",
        d.market_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let theme = themes::active(&mut tx).await?;
    let experiment = crate::experiments::running(&mut tx).await?;
    let state = plans::state(&mut tx, d.tenant_id).await?;
    let closed = if state.is_closed() {
        Some(closing::closed_shop(&mut tx, d.name, Utc::now()).await?)
    } else {
        None
    };
    tx.commit().await?;
    Ok(Some(Resolved {
        shop_hostname: host.clone(),
        redirect_hostname: d.redirect_hostname,
        hostname: host,
        kind: HostKind::Shop,
        account_label: account_host_label(&d.slug, &m.code, m.is_default),
        tenant_id: d.tenant_id,
        tenant_slug: d.slug,
        market_id: d.market_id,
        market_code: m.code,
        currency: m.currency,
        default_locale: m.default_locale,
        locales: m.locales,
        country_codes: m.country_codes,
        storefront_token: token,
        theme_artifact: theme.artifact_id,
        retained_artifacts: theme.retained,
        look: theme.look,
        checkout_artifact,
        checkout_origins,
        experiment,
        assistant_access: d.assistant_access,
        closes_at: state.closes_at(),
        closed,
    }))
}

// ---------------------------------------------------------------------------------------
// Storefront tokens (§5.5)

/// How long a rotated-out token keeps working (longer than the edge's 60 s resolver cache).
pub const TOKEN_GRACE_SECS: i32 = 300;

fn new_storefront_token() -> String {
    format!("sf_{}", capability::mint().token)
}

/// The tenant a storefront token belongs to: the current token or one still in its grace
/// period, of an active tenant.
pub async fn storefront_token_tenant(db: &PgPool, token: &str) -> Result<Option<Uuid>, Error> {
    let shaped = token.len() == 67
        && token
            .strip_prefix("sf_")
            .is_some_and(|t| t.bytes().all(|b| b.is_ascii_hexdigit()));
    if !shaped {
        return Ok(None);
    }
    Ok(sqlx::query_scalar!(
        "SELECT s.tenant_id FROM platform.storefront_tokens s
         JOIN platform.tenants t ON t.id = s.tenant_id
         WHERE s.token = $1 AND (s.expires_at IS NULL OR s.expires_at > now())
           AND t.status = 'active'",
        token
    )
    .fetch_optional(db)
    .await?)
}

/// The current storefront token of the tenant in `tx`.
pub async fn storefront_token(tx: &mut TenantTx) -> Result<String, Error> {
    sqlx::query_scalar!(
        "SELECT token FROM platform.storefront_tokens WHERE tenant_id = $1 AND expires_at IS NULL",
        tx.tenant_id()
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)
}

/// Issues a new storefront token. The previous one keeps working for [`TOKEN_GRACE_SECS`].
/// Audited (without the token values).
pub async fn rotate_storefront_token(tx: &mut TenantTx, actor: &str) -> Result<String, Error> {
    let tenant_id = tx.tenant_id();
    sqlx::query!(
        "UPDATE platform.storefront_tokens SET expires_at = now() + make_interval(secs => $2)
         WHERE tenant_id = $1 AND expires_at IS NULL",
        tenant_id,
        f64::from(TOKEN_GRACE_SECS)
    )
    .execute(&mut **tx)
    .await?;
    let token = new_storefront_token();
    sqlx::query!(
        "INSERT INTO platform.storefront_tokens (token, tenant_id) VALUES ($1, $2)",
        token,
        tenant_id
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "storefront_token.rotated",
        "storefront_token",
        None,
        &json!({ "grace_seconds": TOKEN_GRACE_SECS }),
    )
    .await?;
    Ok(token)
}

/// The caller's role in an active tenant (A8 bootstrap), or `None`.
pub async fn membership(
    db: &PgPool,
    user_id: &str,
    tenant_id: Uuid,
) -> Result<Option<Role>, Error> {
    let role = sqlx::query_scalar!(
        "SELECT platform.staff_membership($1, $2)",
        user_id,
        tenant_id
    )
    .fetch_one(db)
    .await?;
    Ok(role.as_deref().and_then(Role::parse))
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Membership {
    pub tenant_id: Uuid,
    pub slug: String,
    pub name: String,
    pub role: Role,
}

/// Every active tenant the user belongs to.
pub async fn memberships(db: &PgPool, user_id: &str) -> Result<Vec<Membership>, Error> {
    let rows = sqlx::query!(
        r#"SELECT tenant_id AS "tenant_id!", slug AS "slug!", name AS "name!", role AS "role!"
           FROM platform.staff_tenants($1)"#,
        user_id
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(Membership {
                tenant_id: r.tenant_id,
                slug: r.slug,
                name: r.name,
                role: Role::parse(&r.role)?,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert!(validate_slug("demo").is_ok());
        assert!(validate_slug("demo-sk2").is_ok());
        for bad in [
            "",
            "Demo",
            "-demo",
            "demo-",
            "de_mo",
            "demo.cz",
            "preview-x",
            "api",
            "auth",
            "accounts",
            "de--mo",
        ] {
            assert!(validate_slug(bad).is_err(), "{bad}");
        }
        assert!(validate_slug(&"a".repeat(64)).is_err());
    }

    #[test]
    fn hosts() {
        assert_eq!(
            normalize_host("Demo.LocalHost:8180").unwrap(),
            "demo.localhost"
        );
        assert_eq!(
            normalize_host("shop.example.cz.").unwrap(),
            "shop.example.cz"
        );
        for bad in [
            "localhost",
            "",
            "a..b",
            "-a.cz",
            "a_b.cz",
            "a.cz/x",
            "a.cz:",
            "exa mple.cz",
        ] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn roles_are_ordered() {
        assert!(Role::Owner > Role::Admin && Role::Admin > Role::Staff);
        assert_eq!(Role::parse("admin"), Some(Role::Admin));
        assert_eq!(Role::parse("root"), None);
    }
}
