//! Custom domains: the DNS records a merchant sets, and the worker's check that they work.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use platform::Error;
use platform::config::DomainConfig;
use platform::db::{TenantTx, tenant_tx};
use platform::http::{Limits, SafeClient};
use platform::queue::{self, NewJob};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::markets::invalid;
use crate::storefront::purge::DOMAIN_CHANGED_EVENT;
use crate::tenancy::{self, is_local};

pub const JOB: &str = "domains.check";

/// How long a domain is checked by itself after it was added or "Check now".
const CHECK_HOURS: i64 = 72;
const CHECK_NOW_PAUSE_SECS: i64 = 30;
const TIMEOUT: Duration = Duration::from_secs(5);
/// DNS answers are other people's text: keep what a person needs to recognise them.
const MAX_FOUND: usize = 5;
const MAX_FOUND_CHARS: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordPurpose {
    /// Proves that the shop owns the name.
    Ownership,
    Shop,
    /// The checkout runs on `checkout.<hostname>`.
    Checkout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordStatus {
    #[default]
    Unchecked,
    Ok,
    Missing,
    /// The name has another value; see `found`.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Finding {
    status: RecordStatus,
    found: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DnsCheck {
    ownership: Finding,
    shop: Finding,
    checkout: Finding,
}

impl DnsCheck {
    pub(crate) fn addresses_ok(&self) -> bool {
        self.shop.status == RecordStatus::Ok && self.checkout.status == RecordStatus::Ok
    }
}

/// One DNS record to set, with what the last check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DomainRecord {
    pub purpose: RecordPurpose,
    /// `TXT`, `CNAME`, `A` or `AAAA`.
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub value: String,
    pub status: RecordStatus,
    /// The values the name has instead.
    pub found: Vec<String>,
}

fn is_bare(host: &str) -> bool {
    psl::domain_str(host) == Some(host)
}

/// Refuses names the platform cannot serve with its configuration.
pub fn admit(cfg: &DomainConfig, host: &str) -> Result<(), Error> {
    let host = tenancy::normalize_host(host)?;
    let reserved = || {
        invalid(
            "reserved_hostname",
            "the hostname is reserved by the platform",
        )
    };
    if is_local(&host) {
        return if cfg.local_names {
            Ok(())
        } else {
            Err(reserved())
        };
    }
    let target = cfg
        .cname_target
        .as_deref()
        .ok_or_else(|| Error::Unavailable("DOMAIN_CNAME_TARGET is not configured".into()))?;
    let own = psl::domain_str(target).unwrap_or(target);
    if host == own || host.ends_with(&format!(".{own}")) {
        return Err(reserved());
    }
    if is_bare(&host) && cfg.apex_addresses.is_empty() {
        return Err(invalid(
            "bare_domain",
            format!("connect www.{host} and forward {host} to it at the registrar"),
        ));
    }
    Ok(())
}

pub(crate) fn records(
    cfg: &DomainConfig,
    host: &str,
    token: &str,
    check: &DnsCheck,
) -> Vec<DomainRecord> {
    let record = |purpose, kind: &str, name: String, value: String, f: &Finding| DomainRecord {
        purpose,
        kind: kind.into(),
        name,
        value,
        status: f.status,
        found: f.found.clone(),
    };
    let mut out = vec![record(
        RecordPurpose::Ownership,
        "TXT",
        tenancy::txt_name(host),
        tenancy::txt_value(token),
        &check.ownership,
    )];
    if is_bare(host) {
        out.extend(cfg.apex_addresses.iter().map(|ip| {
            let kind = if ip.is_ipv4() { "A" } else { "AAAA" };
            record(
                RecordPurpose::Shop,
                kind,
                host.into(),
                ip.to_string(),
                &check.shop,
            )
        }));
    } else if let Some(target) = &cfg.cname_target {
        out.push(record(
            RecordPurpose::Shop,
            "CNAME",
            host.into(),
            target.clone(),
            &check.shop,
        ));
    }
    if let Some(target) = &cfg.cname_target {
        out.push(record(
            RecordPurpose::Checkout,
            "CNAME",
            format!("checkout.{host}"),
            target.clone(),
            &check.checkout,
        ));
    }
    out
}

/// Looks names up over DNS over HTTPS (JSON) and opens the shop's address.
#[derive(Clone)]
pub struct Checker {
    cfg: DomainConfig,
    dns: reqwest::Client,
    fetch: SafeClient,
}

#[derive(Deserialize)]
struct Answers {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "Answer", default)]
    answer: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

const NO_ERROR: u16 = 0;
const NO_SUCH_NAME: u16 = 3;

const A: u16 = 1;
const CNAME: u16 = 5;
const TXT: u16 = 16;
const AAAA: u16 = 28;

/// `"part one" "part two"` is one TXT value in presentation format.
fn unquote(data: &str) -> String {
    if !data.starts_with('"') {
        return data.to_owned();
    }
    let (mut out, mut quoted, mut chars) = (String::new(), false, data.chars());
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => out.extend(chars.next()),
            c if quoted => out.push(c),
            _ => {}
        }
    }
    out
}

#[derive(Default)]
struct Addresses {
    aliases: Vec<String>,
    ips: BTreeSet<IpAddr>,
}

impl Checker {
    pub fn new(cfg: DomainConfig, fetch: SafeClient) -> Result<Self, reqwest::Error> {
        Ok(Self {
            cfg,
            dns: reqwest::Client::builder().timeout(TIMEOUT).build()?,
            fetch,
        })
    }

    async fn query(&self, name: &str, kind: u16) -> Result<Vec<Answer>, Error> {
        let mut url = self.cfg.dns_query_url.clone();
        url.query_pairs_mut()
            .append_pair("name", name)
            .append_pair("type", &kind.to_string());
        let unavailable = |e: reqwest::Error| Error::Unavailable(format!("DNS lookup: {e}"));
        let answers: Answers = self
            .dns
            .get(url)
            .header("accept", "application/dns-json")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(unavailable)?
            .json()
            .await
            .map_err(unavailable)?;
        // Any other status is the resolver failing, not the name lacking a record.
        match answers.status {
            NO_ERROR | NO_SUCH_NAME => Ok(answers.answer),
            status => Err(Error::Unavailable(format!("DNS lookup: status {status}"))),
        }
    }

    /// The TXT values of `name`.
    pub async fn txt(&self, name: &str) -> Result<Vec<String>, Error> {
        let answers = self.query(name, TXT).await?;
        Ok(answers
            .iter()
            .filter(|a| a.kind == TXT)
            .map(|a| unquote(&a.data))
            .collect())
    }

    async fn addresses(&self, host: &str) -> Result<Addresses, Error> {
        let mut out = Addresses::default();
        for kind in [A, AAAA] {
            for a in self.query(host, kind).await? {
                match a.kind {
                    CNAME => {
                        let alias = a.data.trim_end_matches('.').to_ascii_lowercase();
                        if !out.aliases.contains(&alias) {
                            out.aliases.push(alias);
                        }
                    }
                    A | AAAA => out.ips.extend(a.data.parse::<IpAddr>().ok()),
                    _ => {}
                }
            }
        }
        Ok(out)
    }

    /// The addresses that count as the platform's: the configured ones and the CNAME target's.
    async fn platform_ips(&self) -> Result<BTreeSet<IpAddr>, Error> {
        let mut ours: BTreeSet<IpAddr> = self.cfg.apex_addresses.iter().copied().collect();
        if let Some(target) = &self.cfg.cname_target {
            ours.extend(self.addresses(target).await?.ips);
        }
        Ok(ours)
    }

    async fn points_here(&self, host: &str, ours: &BTreeSet<IpAddr>) -> Result<Finding, Error> {
        let at = self.addresses(host).await?;
        let aliased = self
            .cfg
            .cname_target
            .as_ref()
            .is_some_and(|t| at.aliases.contains(t));
        if aliased || (!at.ips.is_empty() && at.ips.is_subset(ours)) {
            return Ok(Finding {
                status: RecordStatus::Ok,
                found: vec![],
            });
        }
        Ok(found(match at.aliases.is_empty() {
            true => at.ips.iter().map(IpAddr::to_string).collect(),
            false => at.aliases,
        }))
    }

    /// Whether the internet gets a valid certificate for `host`. We order none here (SHOP-18).
    async fn has_certificate(&self, host: &str) -> bool {
        match &self.cfg.certificate_check_url {
            Some(url) => {
                let mut url = url.clone();
                url.query_pairs_mut().append_pair("host", host);
                self.fetch.get(url.as_str(), Limits::IMAGE).await.is_ok()
            }
            None => self.fetch.has_certificate(host).await,
        }
    }
}

fn found(values: Vec<String>) -> Finding {
    Finding {
        status: if values.is_empty() {
            RecordStatus::Missing
        } else {
            RecordStatus::Other
        },
        found: values
            .into_iter()
            .take(MAX_FOUND)
            .map(|v| v.chars().take(MAX_FOUND_CHARS).collect())
            .collect(),
    }
}

#[derive(Serialize, Deserialize)]
struct Due {
    hostname: String,
    /// The `next_check_at` this job was queued for; a newer schedule makes it stale.
    at: DateTime<Utc>,
}

pub(crate) async fn schedule(
    tx: &mut TenantTx,
    host: &str,
    at: DateTime<Utc>,
) -> Result<(), Error> {
    let mut job = NewJob::new(JOB, json!({ "hostname": host, "at": at }));
    job.tenant_id = Some(tx.tenant_id());
    job.run_at = Some(at);
    job.idempotency_key = Some(format!(
        "{JOB}:{}:{host}:{}",
        tx.tenant_id(),
        at.timestamp_micros()
    ));
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

/// Starts the automatic checks of `host` again from now.
pub async fn check_now(tx: &mut TenantTx, host: &str) -> Result<(), Error> {
    let host = tenancy::normalize_host(host)?;
    let tenant_id = tx.tenant_id();
    let at = sqlx::query_scalar!(
        r#"UPDATE platform.domains
           SET next_check_at = now(), check_until = now() + make_interval(hours => $3)
           WHERE tenant_id = $1 AND hostname = $2 AND NOT platform.is_platform_hostname(hostname)
             AND coalesce(checked_at < now() - make_interval(secs => $4), true)
             AND coalesce(next_check_at NOT BETWEEN now() - make_interval(secs => $4) AND now(),
                          true)
           RETURNING next_check_at AS "at!""#,
        tenant_id,
        host,
        CHECK_HOURS as i32,
        CHECK_NOW_PAUSE_SECS as f64
    )
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(at) = at {
        return schedule(tx, &host, at).await;
    }
    let exists = sqlx::query_scalar!(
        r#"SELECT 1 AS "one!" FROM platform.domains
           WHERE tenant_id = $1 AND hostname = $2 AND NOT platform.is_platform_hostname(hostname)"#,
        tenant_id,
        host
    )
    .fetch_optional(&mut **tx)
    .await?;
    Err(match exists {
        Some(_) => Error::TooManyRequests {
            code: "checked_just_now",
        },
        None => Error::NotFound,
    })
}

/// Every minute at first, then a tenth of the time passed, at most hourly.
fn pause(elapsed: TimeDelta) -> TimeDelta {
    (elapsed / 10).clamp(TimeDelta::minutes(1), TimeDelta::hours(1))
}

/// The `domains.check` job: proves the name, looks at the addresses and the certificate, stores
/// what it saw and queues the next check while the domain does not work yet.
pub async fn run(
    db: &PgPool,
    checker: &Checker,
    tenant_id: Uuid,
    payload: &Value,
) -> Result<(), Error> {
    let due: Due = serde_json::from_value(payload.clone())
        .map_err(|e| Error::Internal(format!("{JOB} payload: {e}")))?;
    let host = &due.hostname;
    if state(db, tenant_id, &due).await?.is_none() {
        return Ok(());
    }

    let txt = checker.txt(&tenancy::txt_name(host)).await?;
    match tenancy::verify_domain(db, host, &txt).await {
        Ok(_) => {}
        Err(e) if e.code() == "domain_unavailable" || e.code() == "reserved_hostname" => {}
        Err(Error::NotFound) => return Ok(()),
        Err(e) => return Err(e),
    }
    let Some(now) = state(db, tenant_id, &due).await? else {
        return Ok(());
    };
    let ours = checker.platform_ips().await?;
    let checkout_host = format!("checkout.{host}");
    let check = DnsCheck {
        ownership: if now.verified {
            Finding {
                status: RecordStatus::Ok,
                found: vec![],
            }
        } else {
            found(txt)
        },
        shop: checker.points_here(host, &ours).await?,
        checkout: checker.points_here(&checkout_host, &ours).await?,
    };
    let works = now.verified
        && check.addresses_ok()
        && checker.has_certificate(host).await
        && checker.has_certificate(&checkout_host).await;

    let wait = pause(Utc::now() - (now.check_until - TimeDelta::hours(CHECK_HOURS)));
    let mut tx = tenant_tx(db, tenant_id).await?;
    let Some(next) = sqlx::query_scalar!(
        "UPDATE platform.domains
         SET dns_check = $4, checked_at = now(),
             certificate_at = CASE WHEN $5 THEN coalesce(certificate_at, now()) END,
             next_check_at = CASE WHEN NOT $5 AND now() < check_until
                                  THEN now() + make_interval(secs => $6) END
         WHERE tenant_id = $1 AND hostname = $2 AND next_check_at = $3
         RETURNING next_check_at",
        tenant_id,
        host,
        due.at,
        serde_json::to_value(&check).map_err(|e| Error::Internal(e.to_string()))?,
        works,
        wait.num_seconds() as f64
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(());
    };
    if let Some(at) = next {
        schedule(&mut tx, host, at).await?;
    }
    if works != now.worked {
        queue::publish(&mut *tx, DOMAIN_CHANGED_EVENT, &json!({ "hostname": host })).await?;
    }
    tx.commit().await?;
    Ok(())
}

struct State {
    verified: bool,
    worked: bool,
    check_until: DateTime<Utc>,
}

/// The domain as this job finds it; `None` when it is gone or a newer check is queued.
async fn state(db: &PgPool, tenant_id: Uuid, due: &Due) -> Result<Option<State>, Error> {
    Ok(sqlx::query_as!(
        State,
        r#"SELECT verified_at IS NOT NULL AS "verified!", certificate_at IS NOT NULL AS "worked!",
                  coalesce(check_until, now()) AS "check_until!"
           FROM platform.domains
           WHERE tenant_id = $1 AND hostname = $2 AND next_check_at = $3"#,
        tenant_id,
        due.hostname,
        due.at
    )
    .fetch_optional(db)
    .await?)
}

/// When the first check of a new domain is due and until when it is repeated.
pub(crate) fn window() -> (DateTime<Utc>, DateTime<Utc>) {
    let now = Utc::now();
    // Postgres keeps microseconds; the job is matched on the exact value.
    let now = DateTime::from_timestamp_micros(now.timestamp_micros()).unwrap_or(now);
    (now, now + TimeDelta::hours(CHECK_HOURS))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn cfg(apex: &[&str]) -> DomainConfig {
        DomainConfig {
            cname_target: Some("shops.platform.example".into()),
            apex_addresses: apex.iter().map(|a| a.parse().unwrap()).collect(),
            dns_query_url: "http://dns.invalid/".parse().unwrap(),
            certificate_check_url: None,
            local_names: false,
        }
    }

    #[test]
    fn names_the_platform_cannot_serve_are_refused() {
        let code = |apex: &[&str], host: &str| admit(&cfg(apex), host).map_err(|e| e.code());
        assert_eq!(code(&[], "www.lnen.cz"), Ok(()));
        for own in ["platform.example", "x.platform.example", "demo.localhost"] {
            assert_eq!(code(&[], own), Err("reserved_hostname"), "{own}");
        }
        for bare in ["lnen.cz", "lnen.com.pl"] {
            assert_eq!(code(&[], bare), Err("bare_domain"), "{bare}");
            assert_eq!(code(&["192.0.2.10"], bare), Ok(()), "{bare}");
        }
        let unset = DomainConfig {
            cname_target: None,
            ..cfg(&[])
        };
        assert_eq!(
            admit(&unset, "www.lnen.cz").unwrap_err().code(),
            "service_unavailable"
        );
    }

    #[test]
    fn records_name_what_to_set() {
        let shown = |cfg: &DomainConfig, host: &str| -> Vec<String> {
            records(cfg, host, "abc", &DnsCheck::default())
                .into_iter()
                .map(|r| format!("{} {} {}", r.kind, r.name, r.value))
                .collect()
        };
        assert_eq!(
            shown(&cfg(&[]), "www.lnen.cz"),
            [
                "TXT _commerce-verification.www.lnen.cz commerce-verification=abc",
                "CNAME www.lnen.cz shops.platform.example",
                "CNAME checkout.www.lnen.cz shops.platform.example",
            ]
        );
        assert_eq!(
            shown(&cfg(&["192.0.2.10", "2001:db8::10"]), "lnen.cz")[1..],
            [
                "A lnen.cz 192.0.2.10",
                "AAAA lnen.cz 2001:db8::10",
                "CNAME checkout.lnen.cz shops.platform.example",
            ]
        );
    }

    #[test]
    fn txt_values_are_read_from_presentation_format() {
        assert_eq!(unquote(r#""v=spf1 -all""#), "v=spf1 -all");
        assert_eq!(
            unquote(r#""commerce-" "verification=a""#),
            "commerce-verification=a"
        );
        assert_eq!(unquote(r#""a \"b\"""#), r#"a "b""#);
        assert_eq!(unquote("plain"), "plain");
    }

    #[test]
    fn checks_slow_down() {
        assert_eq!(pause(TimeDelta::zero()), TimeDelta::minutes(1));
        assert_eq!(pause(TimeDelta::hours(5)), TimeDelta::minutes(30));
        assert_eq!(pause(TimeDelta::hours(48)), TimeDelta::hours(1));
    }
}
