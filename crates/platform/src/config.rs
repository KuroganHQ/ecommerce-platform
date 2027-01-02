//! Configuration from environment variables. Each consumer parses only the sections it needs,
//! so the worker does not require API-only settings.
//!
//! Every section has `from_env()` and `from_lookup()`; tests use the latter instead of mutating
//! the process environment.

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

use reqwest::Url;

/// Source of configuration values (the process environment in production).
pub type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error("missing required environment variable {0}")]
    Missing(&'static str),
    #[error("invalid value for {name}: {reason}")]
    Invalid { name: &'static str, reason: String },
}

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Empty values count as unset, so `FOO=` in an env file does not produce a bogus value.
fn get(lookup: Lookup, name: &str) -> Option<String> {
    lookup(name).filter(|v| !v.trim().is_empty())
}

fn required(lookup: Lookup, name: &'static str) -> Result<String, ConfigError> {
    get(lookup, name).ok_or(ConfigError::Missing(name))
}

fn parsed<T>(lookup: Lookup, name: &'static str, default: T) -> Result<T, ConfigError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    match get(lookup, name) {
        None => Ok(default),
        Some(raw) => raw
            .trim()
            .parse()
            .map_err(|e: T::Err| ConfigError::Invalid {
                name,
                reason: e.to_string(),
            }),
    }
}

fn url(lookup: Lookup, name: &'static str) -> Result<Url, ConfigError> {
    let raw = required(lookup, name)?;
    let url = Url::parse(&raw).map_err(|e| ConfigError::Invalid {
        name,
        reason: e.to_string(),
    })?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(ConfigError::Invalid {
            name,
            reason: format!("unsupported scheme {other:?}"),
        }),
    }
}

fn flag(lookup: Lookup, name: &'static str) -> Result<bool, ConfigError> {
    match get(lookup, name).as_deref().map(str::trim) {
        None | Some("0" | "false") => Ok(false),
        Some("1" | "true") => Ok(true),
        Some(other) => Err(ConfigError::Invalid {
            name,
            reason: format!("expected 1 or 0, got {other:?}"),
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Dev,
    Prod,
}

impl FromStr for AppEnv {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "dev" | "development" => Ok(Self::Dev),
            "prod" | "production" => Ok(Self::Prod),
            other => Err(format!("expected dev or prod, got {other:?}")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// `APP_ENV`, defaults to `prod` so dev-only surfaces (Swagger UI) stay off unless asked for.
    pub env: AppEnv,
    /// `API_BIND`, defaults to `0.0.0.0:8000`.
    pub bind: SocketAddr,
    pub self_signup: bool,
}

impl ApiConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        Ok(Self {
            env: parsed(lookup, "APP_ENV", AppEnv::Prod)?,
            bind: parsed(lookup, "API_BIND", SocketAddr::from(([0, 0, 0, 0], 8000)))?,
            self_signup: flag(lookup, "SELF_SIGNUP")?,
        })
    }
}

/// Not `Debug`: the URL carries the password.
#[derive(Clone)]
pub struct DbConfig {
    /// `DATABASE_URL`
    pub url: String,
    /// `DATABASE_MAX_CONNECTIONS`, defaults to 10.
    pub max_connections: u32,
}

impl DbConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        Ok(Self {
            url: required(lookup, "DATABASE_URL")?,
            max_connections: parsed(lookup, "DATABASE_MAX_CONNECTIONS", 10)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// `WORKER_CONCURRENCY`: parallel job loops, defaults to 4 (spec §13).
    pub concurrency: usize,
}

impl WorkerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let concurrency = parsed(lookup, "WORKER_CONCURRENCY", 4)?;
        if !(1..=64).contains(&concurrency) {
            return Err(ConfigError::Invalid {
                name: "WORKER_CONCURRENCY",
                reason: "must be between 1 and 64".into(),
            });
        }
        Ok(Self { concurrency })
    }
}

/// Not Debug: contains the internal auth service secret.
#[derive(Clone)]
pub struct AuthServiceConfig {
    pub base_url: Url,
    pub token: String,
}
impl AuthServiceConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    /// For the API server: `None` when neither variable is set (the API still boots; staff
    /// invitations answer `503`), a validated config when both are, an error when only one is
    /// or the values are invalid (misconfiguration still fails fast).
    pub fn optional_from_env() -> Result<Option<Self>, ConfigError> {
        Self::optional_from_lookup(&process_env)
    }

    pub fn optional_from_lookup(lookup: Lookup) -> Result<Option<Self>, ConfigError> {
        if get(lookup, "AUTH_INTERNAL_URL").is_none()
            && get(lookup, "AUTH_INTERNAL_TOKEN").is_none()
        {
            return Ok(None);
        }
        Self::from_lookup(lookup).map(Some)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let token = required(lookup, "AUTH_INTERNAL_TOKEN")?;
        if token.chars().count() < 32 {
            return Err(ConfigError::Invalid {
                name: "AUTH_INTERNAL_TOKEN",
                reason: "must be at least 32 characters".into(),
            });
        }
        let mut base_url = url(lookup, "AUTH_INTERNAL_URL")?;
        if !base_url.path().ends_with('/') {
            base_url.set_path(&format!("{}/", base_url.path()));
        }
        Ok(Self { base_url, token })
    }
}

/// Staff authentication (spec A9): JWTs issued by the Better Auth service.
#[derive(Debug, Clone)]
pub struct StaffAuthConfig {
    /// `AUTH_JWKS_URL`, e.g. `http://auth:3000/api/auth/jwks`.
    pub jwks_url: Url,
    /// `AUTH_ISSUER`, defaults to `http://auth.localhost` (the `iss` claim, A9).
    pub issuer: String,
    /// `ADMIN_ORIGIN`: the only CORS origin for `/admin/v1`, e.g. `http://admin.localhost:8080`.
    pub admin_origin: String,
}

impl StaffAuthConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let admin_origin = url(lookup, "ADMIN_ORIGIN")?;
        Ok(Self {
            jwks_url: url(lookup, "AUTH_JWKS_URL")?,
            issuer: get(lookup, "AUTH_ISSUER").unwrap_or_else(|| "http://auth.localhost".into()),
            // Origin form: scheme://host[:port], no path or trailing slash.
            admin_origin: admin_origin.origin().ascii_serialization(),
        })
    }
}

/// Not `Debug`: holds a secret.
#[derive(Clone)]
pub struct ServiceTokenConfig {
    /// `INTERNAL_API_TOKEN`: bearer token for `/internal/v1` (edge), at least 32 characters.
    pub internal_api_token: String,
}

impl ServiceTokenConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let token = required(lookup, "INTERNAL_API_TOKEN")?;
        if token.len() < 32 {
            return Err(ConfigError::Invalid {
                name: "INTERNAL_API_TOKEN",
                reason: "must be at least 32 characters".into(),
            });
        }
        Ok(Self {
            internal_api_token: token,
        })
    }
}

/// Meilisearch endpoint and key. The API gets the search-only key, the worker the admin key
/// (spec A27); the master key stays with Meilisearch. Not `Debug`: holds the key.
#[derive(Clone)]
pub struct MeiliConfig {
    /// `MEILI_URL`
    pub url: Url,
    /// `MEILI_SEARCH_KEY` (API) or `MEILI_ADMIN_KEY` (worker)
    pub key: String,
}

impl MeiliConfig {
    /// API: `MEILI_URL` + `MEILI_SEARCH_KEY`.
    pub fn search_from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, "MEILI_SEARCH_KEY")
    }

    /// Worker: `MEILI_URL` + `MEILI_ADMIN_KEY`.
    pub fn admin_from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, "MEILI_ADMIN_KEY")
    }

    pub fn from_lookup(lookup: Lookup, key_var: &'static str) -> Result<Self, ConfigError> {
        Ok(Self {
            url: url(lookup, "MEILI_URL")?,
            key: required(lookup, key_var)?,
        })
    }
}

/// Not `Debug`: holds the secret key.
#[derive(Clone)]
pub struct S3Config {
    /// `S3_ENDPOINT`, e.g. `http://minio:9000` locally, the R2 endpoint in prod.
    pub endpoint: Url,
    /// `S3_REGION`, defaults to `us-east-1` (MinIO ignores it, R2 wants `auto`).
    pub region: String,
    /// `S3_ACCESS_KEY_ID`
    pub access_key_id: String,
    /// `S3_SECRET_ACCESS_KEY`
    pub secret_access_key: String,
    /// `S3_BUCKET_PUBLIC`, public-read, re-encoded media only (spec A21).
    pub bucket_public: String,
    /// `S3_BUCKET_PRIVATE`
    pub bucket_private: String,
    /// `S3_PUBLIC_ENDPOINT`: the endpoint as clients reach it, used for presigned URLs
    /// (e.g. `http://s3.localhost:8080` through Caddy). Defaults to `S3_ENDPOINT`.
    pub public_endpoint: Url,
    /// `MEDIA_BASE_URL`: base URL of public-bucket objects (a CDN domain in prod). Defaults to
    /// `<S3_PUBLIC_ENDPOINT>/<S3_BUCKET_PUBLIC>/`.
    pub media_base_url: Url,
}

impl S3Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let endpoint = url(lookup, "S3_ENDPOINT")?;
        let public_endpoint = match get(lookup, "S3_PUBLIC_ENDPOINT") {
            Some(_) => url(lookup, "S3_PUBLIC_ENDPOINT")?,
            None => endpoint.clone(),
        };
        let bucket_public = required(lookup, "S3_BUCKET_PUBLIC")?;
        let media_base_url = match get(lookup, "MEDIA_BASE_URL") {
            Some(_) => url(lookup, "MEDIA_BASE_URL")?,
            None => public_endpoint
                .join(&format!("{bucket_public}/"))
                .map_err(|e| ConfigError::Invalid {
                    name: "S3_BUCKET_PUBLIC",
                    reason: e.to_string(),
                })?,
        };
        Ok(Self {
            endpoint,
            region: get(lookup, "S3_REGION").unwrap_or_else(|| "us-east-1".into()),
            access_key_id: required(lookup, "S3_ACCESS_KEY_ID")?,
            secret_access_key: required(lookup, "S3_SECRET_ACCESS_KEY")?,
            bucket_public,
            bucket_private: required(lookup, "S3_BUCKET_PRIVATE")?,
            public_endpoint,
            media_base_url,
        })
    }
}

/// Storefront URLs and the edge purge endpoint (spec §9.3). Not `Debug`: holds a secret.
#[derive(Clone)]
pub struct StorefrontConfig {
    /// `PUBLIC_STOREFRONT_SCHEME`: `https` (default) or `http` for local `*.localhost` shops.
    pub scheme: String,
    /// `PUBLIC_STOREFRONT_PORT`: a non-default port of the public shop URLs (local dev).
    pub port: Option<u16>,
    /// `EDGE_PURGE_URL`, e.g. `http://edge:8788/_edge/purge`; unset = no purges (tests).
    pub edge_purge_url: Option<Url>,
    /// `EDGE_PURGE_TOKEN`: the edge's own purge token (distinct service token, A7).
    pub edge_purge_token: String,
    pub experiments_secret: Option<String>,
    /// `ACCOUNT_DOMAIN`: the registrable domain of customer account origins (A1).
    pub account_domain: Option<String>,
}

impl StorefrontConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let scheme = get(lookup, "PUBLIC_STOREFRONT_SCHEME").unwrap_or_else(|| "https".into());
        if scheme != "https" && scheme != "http" {
            return Err(ConfigError::Invalid {
                name: "PUBLIC_STOREFRONT_SCHEME",
                reason: "must be http or https".into(),
            });
        }
        let port = match get(lookup, "PUBLIC_STOREFRONT_PORT") {
            None => None,
            Some(_) => Some(parsed(lookup, "PUBLIC_STOREFRONT_PORT", 0u16)?),
        };
        let edge_purge_url = match get(lookup, "EDGE_PURGE_URL") {
            None => None,
            Some(_) => Some(url(lookup, "EDGE_PURGE_URL")?),
        };
        let edge_purge_token = get(lookup, "EDGE_PURGE_TOKEN").unwrap_or_default();
        if edge_purge_url.is_some() && edge_purge_token.len() < 16 {
            return Err(ConfigError::Invalid {
                name: "EDGE_PURGE_TOKEN",
                reason: "must be at least 16 characters when EDGE_PURGE_URL is set".into(),
            });
        }
        let experiments_secret = get(lookup, "EXPERIMENTS_SECRET");
        if experiments_secret.as_ref().is_some_and(|s| s.len() < 32) {
            return Err(ConfigError::Invalid {
                name: "EXPERIMENTS_SECRET",
                reason: "must be at least 32 characters".into(),
            });
        }
        let account_domain = get(lookup, "ACCOUNT_DOMAIN");
        Ok(Self {
            scheme,
            port,
            edge_purge_url,
            edge_purge_token,
            experiments_secret,
            account_domain,
        })
    }
}

/// Theme builder pipeline (WP23). Every value is optional: without them the theme builder
/// features answer 503 and nothing else is affected. Not `Debug`: holds secrets.
#[derive(Clone, Default)]
pub struct ThemeConfig {
    /// `THEME_SECRET` (≥ 32 characters, API only): signs preview tokens (A21) and derives the
    /// per-tenant `ASTRO_KEY`.
    pub secret: Option<String>,
    /// `THEME_BUILDER_TOKEN` (≥ 32 characters): the builder's service token for builder ↔ api
    /// and worker → builder calls (distinct from the edge's tokens, A7).
    pub builder_token: Option<String>,
    /// `THEME_BUILDER_URL` (API and worker), e.g. `http://theme-builder:4020`.
    pub builder_url: Option<Url>,
}

impl ThemeConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let long = |name: &'static str| -> Result<Option<String>, ConfigError> {
            match get(lookup, name) {
                Some(v) if v.len() < 32 => Err(ConfigError::Invalid {
                    name,
                    reason: "must be at least 32 characters".into(),
                }),
                v => Ok(v),
            }
        };
        let builder_url = match get(lookup, "THEME_BUILDER_URL") {
            None => None,
            Some(_) => Some(url(lookup, "THEME_BUILDER_URL")?),
        };
        Ok(Self {
            secret: long("THEME_SECRET")?,
            builder_token: long("THEME_BUILDER_TOKEN")?,
            builder_url,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DomainConfig {
    pub shop_domain: String,
    pub cname_target: Option<String>,
    /// `DOMAIN_APEX_ADDRESSES` (comma-separated): for bare domains (`example.cz`), which take no
    /// CNAME. Unset = they are refused with the advice to connect `www`.
    pub apex_addresses: Vec<IpAddr>,
    pub dns_query_url: Url,
    pub certificate_check_url: Option<Url>,
    pub local_names: bool,
}

pub const LOCAL_SHOP_DOMAIN: &str = "localhost";

/// Local development hostnames resolve to loopback, so there is nothing to verify.
pub fn is_local(host: &str) -> bool {
    host.ends_with(".localhost")
}

fn shop_domain(lookup: Lookup) -> Result<String, ConfigError> {
    let invalid = |reason: &str| ConfigError::Invalid {
        name: "SHOP_DOMAIN",
        reason: reason.into(),
    };
    let Some(raw) = get(lookup, "SHOP_DOMAIN") else {
        return Ok(LOCAL_SHOP_DOMAIN.into());
    };
    let domain = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let label = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if !domain.split('.').all(label) {
        return Err(invalid("must be a bare domain such as shops.example"));
    }
    let under_accounts = get(lookup, "ACCOUNT_DOMAIN").is_some_and(|accounts| {
        let accounts = accounts.trim().to_ascii_lowercase();
        domain == accounts || domain.ends_with(&format!(".{accounts}"))
    });
    if under_accounts {
        return Err(invalid("must not be ACCOUNT_DOMAIN or lie under it"));
    }
    Ok(domain)
}

impl DomainConfig {
    pub fn from_env(env: AppEnv) -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Self, ConfigError> {
        let dev = env == AppEnv::Dev;
        let apex_addresses = get(lookup, "DOMAIN_APEX_ADDRESSES")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(|a| {
                a.parse().map_err(|_| ConfigError::Invalid {
                    name: "DOMAIN_APEX_ADDRESSES",
                    reason: format!("{a:?} is not an IP address"),
                })
            })
            .collect::<Result<_, _>>()?;
        let shop_domain = shop_domain(lookup)?;
        if !dev && is_local(&format!("shop.{shop_domain}")) && flag(lookup, "SELF_SIGNUP")? {
            return Err(ConfigError::Missing("SHOP_DOMAIN"));
        }
        Ok(Self {
            shop_domain,
            cname_target: get(lookup, "DOMAIN_CNAME_TARGET")
                .map(|t| t.trim().trim_end_matches('.').to_ascii_lowercase()),
            apex_addresses,
            dns_query_url: match get(lookup, "DNS_QUERY_URL") {
                Some(_) => url(lookup, "DNS_QUERY_URL")?,
                None => Url::parse("https://cloudflare-dns.com/dns-query").map_err(|e| {
                    ConfigError::Invalid {
                        name: "DNS_QUERY_URL",
                        reason: e.to_string(),
                    }
                })?,
            },
            certificate_check_url: match get(lookup, "CERTIFICATE_CHECK_URL") {
                Some(_) if dev => Some(url(lookup, "CERTIFICATE_CHECK_URL")?),
                _ => None,
            },
            local_names: dev,
        })
    }
}

/// Checkout integrations (WP10). Not `Debug`: it holds the fake gateway's signing key.
#[derive(Clone, PartialEq, Eq)]
pub struct CheckoutConfig {
    /// `PAYMENTS_FAKE=1`: the fake payment gateway (local and e2e only). Refused with
    /// `APP_ENV=prod`: its pay page lets anyone mark an order paid.
    pub payments_fake: bool,
    /// `PAYMENTS_FAKE_SECRET`: key for the fake provider's event signatures (at least 16
    /// characters). Unset: a random key per process (one API instance, local dev).
    pub fake_secret: Option<String>,
    /// `PACKETA_WIDGET_URL`: the pickup-point widget library (Packeta's
    /// `https://widget.packeta.com/v6/www/js/library.js` or the local mock). Unset: pickup
    /// points cannot be chosen.
    pub packeta_widget_url: Option<Url>,
    /// `PACKETA_API_KEY`: the widget's public API key.
    pub packeta_api_key: Option<String>,
    /// `SAME_ORIGIN_CHECKOUT_READY=1`: the operator declares every same-origin checkout setting
    /// provisioned (SHOP-54), so the admin may switch an eligible origin to same-origin checkout.
    pub same_origin_ready: bool,
}

impl CheckoutConfig {
    pub fn from_env(env: AppEnv) -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Self, ConfigError> {
        let payments_fake = match get(lookup, "PAYMENTS_FAKE").as_deref().map(str::trim) {
            None | Some("0" | "false") => false,
            Some("1" | "true") => true,
            Some(other) => {
                return Err(ConfigError::Invalid {
                    name: "PAYMENTS_FAKE",
                    reason: format!("expected 1 or 0, got {other:?}"),
                });
            }
        };
        if payments_fake && env == AppEnv::Prod {
            return Err(ConfigError::Invalid {
                name: "PAYMENTS_FAKE",
                reason: "the fake payment gateway is refused with APP_ENV=prod".into(),
            });
        }
        let fake_secret = get(lookup, "PAYMENTS_FAKE_SECRET");
        if fake_secret.as_ref().is_some_and(|s| s.len() < 16) {
            return Err(ConfigError::Invalid {
                name: "PAYMENTS_FAKE_SECRET",
                reason: "must be at least 16 characters".into(),
            });
        }
        let packeta_widget_url = match get(lookup, "PACKETA_WIDGET_URL") {
            None => None,
            Some(_) => Some(url(lookup, "PACKETA_WIDGET_URL")?),
        };
        let same_origin_ready = match get(lookup, "SAME_ORIGIN_CHECKOUT_READY")
            .as_deref()
            .map(str::trim)
        {
            None | Some("0" | "false") => false,
            Some("1" | "true") => true,
            Some(other) => {
                return Err(ConfigError::Invalid {
                    name: "SAME_ORIGIN_CHECKOUT_READY",
                    reason: format!("expected 1 or 0, got {other:?}"),
                });
            }
        };
        Ok(Self {
            payments_fake,
            fake_secret,
            packeta_widget_url,
            packeta_api_key: get(lookup, "PACKETA_API_KEY"),
            same_origin_ready,
        })
    }
}

/// Carrier and document integrations (WP12). Defaults are the real services; the local stack
/// points them at `apps/mocks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FulfillmentConfig {
    /// `PACKETA_API_URL`: Packeta's REST/XML endpoint.
    pub packeta_api_url: Url,
    /// `PACKETA_VALIDATE_URL`: the pickup-point validation endpoint of the widget API.
    pub packeta_validate_url: Url,
    /// `PPL_API_URL`: the PPL CPL API base (OAuth + shipments).
    pub ppl_api_url: Url,
    /// `GLS_API_URL`: the MyGLS API, `COUNTRY` where the country of the account goes.
    pub gls_api_url: String,
    /// `INPOST_API_URL`: the InPost ShipX API.
    pub inpost_api_url: String,
    /// `DPD_CZ_API_URL`: DPD Czechia's GeoAPI.
    pub dpd_cz_api_url: String,
    /// `BALIKOVNA_API_URL`: the B2B-ZSK API of Česká pošta.
    pub balikovna_api_url: String,
    /// `BALIKOVNA_POINTS_URL`: the public list of Balíkovna points.
    pub balikovna_points_url: String,
    pub gls_points_url: String,
    /// `DPD_CZ_POINTS_URL`: the pickup points of DPD Czechia, for both countries.
    pub dpd_cz_points_url: String,
    pub inpost_points_url: String,
    /// `CNB_RATES_URL`: the ČNB daily fixing (`denni_kurz.txt`).
    pub cnb_rates_url: Url,
    /// `ECB_RATES_URL`: the ECB Data Portal's exchange rates (`EXR` dataflow).
    pub ecb_rates_url: Url,
    /// `VIES_API_URL`: the European Commission's VAT number check (REST API base).
    pub vies_api_url: Url,
    /// `TYPST_BIN`: the Typst CLI rendering PDFs (worker).
    pub typst_bin: String,
}

impl FulfillmentConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let or = |name: &'static str, default: &str| -> Result<Url, ConfigError> {
            match get(lookup, name) {
                Some(_) => url(lookup, name),
                None => Url::parse(default).map_err(|e| ConfigError::Invalid {
                    name,
                    reason: e.to_string(),
                }),
            }
        };
        Ok(Self {
            packeta_api_url: or("PACKETA_API_URL", "https://www.zasilkovna.cz/api/rest")?,
            packeta_validate_url: or(
                "PACKETA_VALIDATE_URL",
                "https://widget.packeta.com/v6/pps/api/widget/v1/validate",
            )?,
            ppl_api_url: or("PPL_API_URL", "https://api.dhl.com/ecs/ppl/myapi2")?,
            gls_api_url: get(lookup, "GLS_API_URL")
                .unwrap_or_else(|| "https://api.mygls.COUNTRY".into()),
            inpost_api_url: get(lookup, "INPOST_API_URL")
                .unwrap_or_else(|| "https://api-shipx-pl.easypack24.net".into()),
            dpd_cz_api_url: get(lookup, "DPD_CZ_API_URL")
                .unwrap_or_else(|| "https://geoapi.dpd.cz".into()),
            balikovna_api_url: get(lookup, "BALIKOVNA_API_URL").unwrap_or_else(|| {
                "https://b2b.postaonline.cz:444/restservices/ZSKService/v1".into()
            }),
            balikovna_points_url: get(lookup, "BALIKOVNA_POINTS_URL").unwrap_or_else(|| {
                "https://www.balikovna.cz/documents/20124/15302876/ZV_BALIKOVNY.zip".into()
            }),
            inpost_points_url: get(lookup, "INPOST_POINTS_URL")
                .unwrap_or_else(|| "https://api.inpost.pl".into()),
            dpd_cz_points_url: get(lookup, "DPD_CZ_POINTS_URL")
                .unwrap_or_else(|| "https://pickup.dpd.cz/api".into()),
            gls_points_url: get(lookup, "GLS_POINTS_URL").unwrap_or_else(|| {
                "https://map.gls-hungary.com/data/deliveryPoints/COUNTRY.json".into()
            }),
            cnb_rates_url: or(
                "CNB_RATES_URL",
                "https://www.cnb.cz/cs/financni-trhy/devizovy-trh/kurzy-devizoveho-trhu/kurzy-devizoveho-trhu/denni_kurz.txt",
            )?,
            ecb_rates_url: or(
                "ECB_RATES_URL",
                "https://data-api.ecb.europa.eu/service/data/EXR",
            )?,
            vies_api_url: or(
                "VIES_API_URL",
                "https://ec.europa.eu/taxation_customs/vies/rest-api",
            )?,
            typst_bin: get(lookup, "TYPST_BIN").unwrap_or_else(|| "typst".into()),
        })
    }
}

/// Customers signing in with Google: one client for the whole platform. `None` without
/// `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`: nobody is offered Google.
#[derive(Debug, Clone)]
pub struct GoogleSignInConfig {
    pub client_id: String,
    pub client_secret: String,
    /// `GOOGLE_RETURN_URL`: the public address of `/sign-in/google/return` of the API, exactly as
    /// registered at Google.
    pub return_url: Url,
    /// `GOOGLE_ISSUER_URL`: the local stand-in. Production always asks `https://accounts.google.com`.
    pub issuer: String,
}

impl GoogleSignInConfig {
    pub const ISSUER: &str = "https://accounts.google.com";

    pub fn from_env(env: AppEnv) -> Result<Option<Self>, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Option<Self>, ConfigError> {
        let (client_id, client_secret) = match (
            get(lookup, "GOOGLE_CLIENT_ID"),
            get(lookup, "GOOGLE_CLIENT_SECRET"),
        ) {
            (Some(id), Some(secret)) => (id, secret),
            (None, None) => return Ok(None),
            (None, _) => return Err(ConfigError::Missing("GOOGLE_CLIENT_ID")),
            (_, None) => return Err(ConfigError::Missing("GOOGLE_CLIENT_SECRET")),
        };
        let return_url = url(lookup, "GOOGLE_RETURN_URL")?;
        if env == AppEnv::Prod && return_url.scheme() != "https" {
            return Err(ConfigError::Invalid {
                name: "GOOGLE_RETURN_URL",
                reason: "expected an https address".into(),
            });
        }
        let issuer = get(lookup, "GOOGLE_ISSUER_URL").unwrap_or_else(|| Self::ISSUER.into());
        if env == AppEnv::Prod && issuer != Self::ISSUER {
            return Err(ConfigError::Invalid {
                name: "GOOGLE_ISSUER_URL",
                reason: format!("production signs customers in only at {}", Self::ISSUER),
            });
        }
        Ok(Some(Self {
            client_id,
            client_secret,
            return_url,
            issuer,
        }))
    }
}

/// How the platform talks to Stripe (WP11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripeMode {
    /// `sk_live_…`: real money.
    Live,
    /// `sk_test_…`: Stripe's test mode (the real Payment Element with test cards).
    Test,
    /// No key: API calls go to stripe-mock and the checkout offers a signed-event simulator
    /// (local and CI only, refused with `APP_ENV=prod`).
    Simulator,
}

/// The connection to Ecomail (newsletter contacts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EcomailConfig {
    /// `ECOMAIL_API_URL`: Ecomail API v2 (`https://api2.ecomailapp.cz`, the local mock in compose).
    pub api_url: Url,
    /// `ECOMAIL_NOTIFY_URL`: the public address of `/webhooks/ecomail`. Unset: merchants get no
    /// address for the list's webhook, and changes at Ecomail arrive with the hourly read only.
    pub notify_url: Option<Url>,
}

impl EcomailConfig {
    pub fn from_env(env: AppEnv) -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Self, ConfigError> {
        let https = |name, url: Url| match url.scheme() {
            "http" if env == AppEnv::Prod => Err(ConfigError::Invalid {
                name,
                reason: "expected an https address".into(),
            }),
            _ => Ok(url),
        };
        let or_default = |name: &'static str, default: &str| match get(lookup, name) {
            Some(_) => url(lookup, name),
            None => Url::parse(default).map_err(|e| ConfigError::Invalid {
                name,
                reason: e.to_string(),
            }),
        };
        let api_url = or_default("ECOMAIL_API_URL", "https://api2.ecomailapp.cz/")?;
        let notify_url = match get(lookup, "ECOMAIL_NOTIFY_URL") {
            Some(_) => Some(https(
                "ECOMAIL_NOTIFY_URL",
                url(lookup, "ECOMAIL_NOTIFY_URL")?,
            )?),
            None => None,
        };
        Ok(Self {
            api_url: https("ECOMAIL_API_URL", api_url)?,
            notify_url,
        })
    }
}

/// Stripe Connect settings. Not `Debug`: it holds the secret key and the webhook secret.
#[derive(Clone, PartialEq, Eq)]
pub struct StripeConfig {
    pub mode: StripeMode,
    /// `https://api.stripe.com`, `STRIPE_API_URL` to override, or `STRIPE_MOCK_URL`.
    pub api_url: Url,
    pub secret_key: String,
    /// `STRIPE_PUBLISHABLE_KEY` (real modes only): the Payment Element's key.
    pub publishable_key: Option<String>,
    /// `STRIPE_WEBHOOK_SECRET` (`whsec_…`): the Connect webhook endpoint's signing secret.
    pub webhook_secret: String,
}

/// Payment providers (WP11). Not `Debug`: secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct PaymentsConfig {
    /// `None`: Stripe is not offered.
    pub stripe: Option<StripeConfig>,
    /// `FIO_API_URL`: the Fio banka API (`https://fioapi.fio.cz`, the local mock in compose).
    pub fio_api_url: Url,
    /// `PAYU_API_URL`: PayU Europe (`https://secure.payu.com`, the local mock in compose).
    pub payu_api_url: Url,
    /// `PAYU_NOTIFY_URL`: the public address of `/webhooks/payu`. Unset: nobody can pay with PayU.
    pub payu_notify_url: Option<Url>,
    /// `TATRAPAY_API_URL`: TatraPayPlus of Tatra banka
    /// (`https://api.tatrabanka.sk/tatrapayplus/production`, the local mock in compose).
    pub tatrapay_api_url: Url,
    /// `TATRAPAY_RETURN_URL`: the public address of `/webhooks/tatrapay/return`, which each
    /// merchant registers at the bank. Unset: nobody can pay with TatraPay.
    pub tatrapay_return_url: Option<Url>,
    /// `PAYPAL_API_URL`: PayPal's REST API (`https://api-m.paypal.com`, the local mock in compose).
    pub paypal_api_url: Url,
    /// `PAYPAL_NOTIFY_URL`: the public address of `/webhooks/paypal`. Unset: nobody can pay with
    /// PayPal.
    pub paypal_notify_url: Option<Url>,
    /// `BESTERON_API_URL`: Besteron, with `SERVICE` where its services differ (`gate`, `passive`).
    pub besteron_api_url: String,
    /// `BESTERON_NOTIFY_URL`: the public address of `/webhooks/besteron`. Unset: nobody can pay
    /// with Besteron.
    pub besteron_notify_url: Option<Url>,
    /// `GOPAY_API_URL`: GoPay Payments API v4 (`https://gate.gopay.com/gp-gw/api/4.0`, the
    /// local mock in compose).
    pub gopay_api_url: Url,
    /// `GOPAY_NOTIFY_URL`: the public address of `/webhooks/gopay`. Unset: nobody can pay with
    /// GoPay.
    pub gopay_notify_url: Option<Url>,
}

impl PaymentsConfig {
    pub fn from_env(env: AppEnv) -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Self, ConfigError> {
        let invalid = |name, reason: &str| ConfigError::Invalid {
            name,
            reason: reason.into(),
        };
        let or = |name, default: &str| match get(lookup, name) {
            Some(_) => url(lookup, name),
            None => Url::parse(default).map_err(|e| invalid(name, &e.to_string())),
        };
        let fio_api_url = or("FIO_API_URL", "https://fioapi.fio.cz/")?;
        let payu_api_url = or("PAYU_API_URL", "https://secure.payu.com/")?;
        let tatrapay_api_url = or(
            "TATRAPAY_API_URL",
            "https://api.tatrabanka.sk/tatrapayplus/production",
        )?;
        let paypal_api_url = or("PAYPAL_API_URL", "https://api-m.paypal.com/")?;
        let gopay_api_url = or("GOPAY_API_URL", "https://gate.gopay.com/gp-gw/api/4.0")?;
        let public = |name| match get(lookup, name) {
            None => Ok(None),
            Some(_) => match url(lookup, name)? {
                url if env != AppEnv::Prod || url.scheme() == "https" => Ok(Some(url)),
                _ => Err(invalid(name, "expected an https address")),
            },
        };
        let payu_notify_url = public("PAYU_NOTIFY_URL")?;
        let tatrapay_return_url = public("TATRAPAY_RETURN_URL")?;
        let paypal_notify_url = public("PAYPAL_NOTIFY_URL")?;
        let besteron_notify_url = public("BESTERON_NOTIFY_URL")?;
        let besteron_api_url = get(lookup, "BESTERON_API_URL")
            .unwrap_or_else(|| "https://SERVICE.besteron.com/api/v1".into());
        let gate = Url::parse(&besteron_api_url.replace("SERVICE", "gate"));
        let off = besteron_notify_url.is_none();
        let safe = |url: Url| off || env != AppEnv::Prod || url.scheme() == "https";
        if !besteron_api_url.contains("SERVICE") || !gate.is_ok_and(safe) {
            let expected = "expected an https address with SERVICE in it";
            return Err(invalid("BESTERON_API_URL", expected));
        }
        let gopay_notify_url = public("GOPAY_NOTIFY_URL")?;
        let on = gopay_notify_url.is_some();
        if on && env == AppEnv::Prod && gopay_api_url.scheme() != "https" {
            return Err(invalid("GOPAY_API_URL", "expected an https address"));
        }
        let webhook_secret = get(lookup, "STRIPE_WEBHOOK_SECRET");
        if webhook_secret.as_ref().is_some_and(|s| s.len() < 16) {
            return Err(invalid(
                "STRIPE_WEBHOOK_SECRET",
                "must be at least 16 characters",
            ));
        }
        let stripe = if let Some(key) = get(lookup, "STRIPE_SECRET_KEY") {
            let mode = match key.split('_').take(2).collect::<Vec<_>>()[..] {
                ["sk" | "rk", "live"] => StripeMode::Live,
                ["sk" | "rk", "test"] => StripeMode::Test,
                _ => {
                    return Err(invalid(
                        "STRIPE_SECRET_KEY",
                        "expected sk_live_… or sk_test_…",
                    ));
                }
            };
            let publishable_key = required(lookup, "STRIPE_PUBLISHABLE_KEY")?;
            if !publishable_key.starts_with("pk_") {
                return Err(invalid("STRIPE_PUBLISHABLE_KEY", "expected pk_…"));
            }
            Some(StripeConfig {
                mode,
                api_url: match get(lookup, "STRIPE_API_URL") {
                    Some(_) => url(lookup, "STRIPE_API_URL")?,
                    None => Url::parse("https://api.stripe.com/")
                        .map_err(|e| invalid("STRIPE_API_URL", &e.to_string()))?,
                },
                secret_key: key,
                publishable_key: Some(publishable_key),
                webhook_secret: webhook_secret
                    .ok_or(ConfigError::Missing("STRIPE_WEBHOOK_SECRET"))?,
            })
        } else if get(lookup, "STRIPE_MOCK_URL").is_some() {
            if env == AppEnv::Prod {
                return Err(invalid(
                    "STRIPE_MOCK_URL",
                    "the Stripe simulator is refused with APP_ENV=prod",
                ));
            }
            Some(StripeConfig {
                mode: StripeMode::Simulator,
                api_url: url(lookup, "STRIPE_MOCK_URL")?,
                // stripe-mock accepts any test key.
                secret_key: "sk_test_simulator".into(),
                publishable_key: None,
                webhook_secret: webhook_secret
                    .ok_or(ConfigError::Missing("STRIPE_WEBHOOK_SECRET"))?,
            })
        } else {
            None
        };
        Ok(Self {
            stripe,
            fio_api_url,
            payu_api_url,
            payu_notify_url,
            tatrapay_api_url,
            tatrapay_return_url,
            paypal_api_url,
            paypal_notify_url,
            besteron_api_url,
            besteron_notify_url,
            gopay_api_url,
            gopay_notify_url,
        })
    }
}

/// The platform's reader of Google Search Console. Not `Debug`: it holds a private key.
#[derive(Clone, PartialEq, Eq)]
pub struct SearchConsoleConfig {
    /// `SEARCH_CONSOLE_EMAIL`: the address of the service account, which merchants let in.
    pub email: String,
    /// `SEARCH_CONSOLE_PRIVATE_KEY`: its RSA key as PEM; `\\n` stands for a line break, as in the
    /// key file Google gives out.
    pub private_key: String,
    /// `SEARCH_CONSOLE_API_URL` (`https://www.googleapis.com/webmasters/v3`, the local mock in
    /// compose).
    pub api_url: Url,
    /// `SEARCH_CONSOLE_TOKEN_URL` (`https://oauth2.googleapis.com/token`, the local mock in
    /// compose).
    pub token_url: Url,
}

impl SearchConsoleConfig {
    pub fn from_env(env: AppEnv) -> Result<Option<Self>, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    /// `None` without the two settings of the account: the feature does not exist.
    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Option<Self>, ConfigError> {
        let (email, private_key) = match (
            get(lookup, "SEARCH_CONSOLE_EMAIL"),
            get(lookup, "SEARCH_CONSOLE_PRIVATE_KEY"),
        ) {
            (None, None) => return Ok(None),
            (Some(_), None) => return Err(ConfigError::Missing("SEARCH_CONSOLE_PRIVATE_KEY")),
            (None, Some(_)) => return Err(ConfigError::Missing("SEARCH_CONSOLE_EMAIL")),
            (Some(email), Some(key)) => (email, key.replace("\\n", "\n")),
        };
        let address = |name: &'static str, googles: &str| {
            let url = match get(lookup, name) {
                Some(_) => url(lookup, name)?,
                None => Url::parse(googles).map_err(|e| ConfigError::Invalid {
                    name,
                    reason: e.to_string(),
                })?,
            };
            let google = url.scheme() == "https"
                && url.port().is_none()
                && url
                    .host_str()
                    .is_some_and(|h| h.ends_with(".googleapis.com"));
            if env == AppEnv::Prod && !google {
                return Err(ConfigError::Invalid {
                    name,
                    reason: "expected an https address of googleapis.com".into(),
                });
            }
            Ok(url)
        };
        Ok(Some(Self {
            email,
            private_key,
            api_url: address(
                "SEARCH_CONSOLE_API_URL",
                "https://www.googleapis.com/webmasters/v3",
            )?,
            token_url: address(
                "SEARCH_CONSOLE_TOKEN_URL",
                "https://oauth2.googleapis.com/token",
            )?,
        }))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GithubConfig {
    pub slug: String,
    pub client_id: String,
    pub client_secret: String,
    pub private_key: String,
    pub webhook_secret: String,
    pub api_url: Url,
    pub web_url: Url,
    pub token_url: Url,
}

impl GithubConfig {
    pub fn from_env(env: AppEnv) -> Result<Option<Self>, ConfigError> {
        Self::from_lookup(&process_env, env)
    }

    pub fn from_lookup(lookup: Lookup, env: AppEnv) -> Result<Option<Self>, ConfigError> {
        const APP: [&str; 5] = [
            "GITHUB_APP_SLUG",
            "GITHUB_APP_CLIENT_ID",
            "GITHUB_APP_CLIENT_SECRET",
            "GITHUB_APP_PRIVATE_KEY",
            "GITHUB_APP_WEBHOOK_SECRET",
        ];
        if APP.iter().all(|name| get(lookup, name).is_none()) {
            return Ok(None);
        }
        let needed = |name| get(lookup, name).ok_or(ConfigError::Missing(name));
        let address = |name: &'static str, githubs: &str| {
            let url = match get(lookup, name) {
                Some(_) => url(lookup, name)?,
                None => Url::parse(githubs).map_err(|e| ConfigError::Invalid {
                    name,
                    reason: e.to_string(),
                })?,
            };
            let github = url.scheme() == "https"
                && url.port().is_none()
                && url
                    .host_str()
                    .is_some_and(|h| h == "github.com" || h == "api.github.com");
            if env == AppEnv::Prod && !github {
                return Err(ConfigError::Invalid {
                    name,
                    reason: "expected an https address of github.com".into(),
                });
            }
            Ok(url)
        };
        Ok(Some(Self {
            slug: needed(APP[0])?,
            client_id: needed(APP[1])?,
            client_secret: needed(APP[2])?,
            private_key: needed(APP[3])?.replace("\\n", "\n"),
            webhook_secret: needed(APP[4])?,
            api_url: address("GITHUB_APP_API_URL", "https://api.github.com")?,
            web_url: address("GITHUB_APP_WEB_URL", "https://github.com")?,
            token_url: address(
                "GITHUB_APP_TOKEN_URL",
                "https://github.com/login/oauth/access_token",
            )?,
        }))
    }
}

#[derive(Clone, Default)]
pub struct BillingConfig {
    pub plans: Vec<(String, String)>,
    pub webhook_secret: Option<String>,
}

impl BillingConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let invalid = |reason: String| ConfigError::Invalid {
            name: "BILLING_PLANS",
            reason,
        };
        let mut plans: Vec<(String, String)> = Vec::new();
        for entry in get(lookup, "BILLING_PLANS")
            .iter()
            .flat_map(|v| v.split(','))
        {
            let (plan, price) = entry
                .trim()
                .split_once(':')
                .ok_or_else(|| invalid(format!("expected <plan>:<price id>, got {entry:?}")))?;
            let plan_ok = (1..=40).contains(&plan.len())
                && plan.bytes().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-'
                });
            if !plan_ok || !price.starts_with("price_") || price.len() > 255 {
                return Err(invalid(format!(
                    "expected a lowercase plan name and a price_… id, got {entry:?}"
                )));
            }
            if plans.iter().any(|(_, p)| p == price) {
                return Err(invalid(format!("price {price:?} listed twice")));
            }
            plans.push((plan.to_owned(), price.to_owned()));
        }
        let webhook_secret = get(lookup, "STRIPE_BILLING_WEBHOOK_SECRET");
        if webhook_secret.as_ref().is_some_and(|s| s.len() < 16) {
            return Err(ConfigError::Invalid {
                name: "STRIPE_BILLING_WEBHOOK_SECRET",
                reason: "must be at least 16 characters".into(),
            });
        }
        if !plans.is_empty() && webhook_secret.is_none() {
            return Err(ConfigError::Missing("STRIPE_BILLING_WEBHOOK_SECRET"));
        }
        Ok(Self {
            plans,
            webhook_secret,
        })
    }
}

/// Operations and integrations shared by api and worker (WP14). Not `Debug`: holds the
/// secrets key.
#[derive(Clone)]
pub struct OpsConfig {
    /// `METRICS_BIND`: the internal Prometheus listener (`/metrics`), e.g. `0.0.0.0:9100`. It
    /// is a separate port that the public proxy never routes; unset = no metrics endpoint.
    pub metrics_bind: Option<SocketAddr>,
    /// `SECRETS_KEY`: 64 hex characters (AES-256 key) encrypting stored integration secrets
    /// (webhook signing secrets, Fio API tokens). Unset = webhook subscriptions are unavailable
    /// and Fio tokens cannot be stored or used.
    pub secrets_key: Option<[u8; 32]>,
    /// `STOREFRONT_RATE_PER_SECOND` (default 20) and `STOREFRONT_RATE_BURST` (default 120):
    /// Storefront API requests per storefront token + client IP (spec §8.1).
    pub storefront_rate_per_second: u32,
    pub storefront_rate_burst: u32,
}

impl OpsConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let metrics_bind = match get(lookup, "METRICS_BIND") {
            None => None,
            Some(_) => Some(parsed(
                lookup,
                "METRICS_BIND",
                SocketAddr::from(([0, 0, 0, 0], 0)),
            )?),
        };
        let secrets_key = match get(lookup, "SECRETS_KEY") {
            None => None,
            Some(raw) => {
                let bytes = hex::decode(raw.trim())
                    .ok()
                    .and_then(|b| <[u8; 32]>::try_from(b).ok());
                Some(bytes.ok_or(ConfigError::Invalid {
                    name: "SECRETS_KEY",
                    reason: "must be 64 hex characters (32 random bytes)".into(),
                })?)
            }
        };
        let storefront_rate_per_second = parsed(lookup, "STOREFRONT_RATE_PER_SECOND", 20u32)?;
        let storefront_rate_burst = parsed(lookup, "STOREFRONT_RATE_BURST", 120u32)?;
        if storefront_rate_per_second == 0 || storefront_rate_burst == 0 {
            return Err(ConfigError::Invalid {
                name: "STOREFRONT_RATE_PER_SECOND",
                reason: "rate and burst must be positive".into(),
            });
        }
        Ok(Self {
            metrics_bind,
            secrets_key,
            storefront_rate_per_second,
            storefront_rate_burst,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payments(vars: &[(&str, &str)], env: AppEnv) -> Result<PaymentsConfig, ConfigError> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let lookup = move |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        PaymentsConfig::from_lookup(&lookup, env)
    }

    #[test]
    fn the_points_a_parcel_goes_to_are_read_over_https() {
        let config = FulfillmentConfig::from_lookup(&|_| None).unwrap();
        for url in [
            config.balikovna_points_url,
            config.gls_points_url,
            config.dpd_cz_points_url,
            config.inpost_points_url,
        ] {
            assert!(url.starts_with("https://"), "{url}");
        }
    }

    #[test]
    fn besterons_address_must_be_https_once_customers_can_pay() {
        let stand_in = "http://mocks:4010/besteron/SERVICE/api/v1";
        let sandbox = "https://SERVICE.snd.besteron.com/api/v1";
        let on = Some("https://api.shop.example/webhooks/besteron");
        for (address, notify, env, starts) in [
            (stand_in, None, AppEnv::Prod, true),
            (stand_in, Some(""), AppEnv::Prod, true),
            (stand_in, on, AppEnv::Prod, false),
            (stand_in, on, AppEnv::Dev, true),
            (sandbox, on, AppEnv::Prod, true),
            (
                "https://gate.besteron.com/api/v1",
                None,
                AppEnv::Prod,
                false,
            ),
            ("https://gate.besteron.com/api/v1", on, AppEnv::Prod, false),
        ] {
            let mut vars = vec![("BESTERON_API_URL", address)];
            vars.extend(notify.map(|url| ("BESTERON_NOTIFY_URL", url)));
            let config = payments(&vars, env);
            assert_eq!(config.is_ok(), starts, "{address} {notify:?} {env:?}");
        }
    }

    #[test]
    fn google_is_off_until_its_client_exists_and_production_asks_only_google() {
        let stand_in = ("GOOGLE_ISSUER_URL", "http://mocks:4010/google");
        let id = ("GOOGLE_CLIENT_ID", "client");
        let secret = ("GOOGLE_CLIENT_SECRET", "secret");
        let back = (
            "GOOGLE_RETURN_URL",
            "https://api.shop.example/sign-in/google/return",
        );
        let plain = (
            "GOOGLE_RETURN_URL",
            "http://api.localhost/sign-in/google/return",
        );
        let look_alike = (
            "GOOGLE_ISSUER_URL",
            "https://accounts.google.com.attacker.example",
        );
        let config = |vars: &[(&'static str, &'static str)], app| {
            GoogleSignInConfig::from_lookup(&env(vars), app).map(|c| c.map(|c| c.issuer))
        };
        assert_eq!(config(&[back, stand_in], AppEnv::Prod), Ok(None));
        assert_eq!(
            config(&[id, secret, back], AppEnv::Prod),
            Ok(Some("https://accounts.google.com".into()))
        );
        assert_eq!(
            config(&[id, secret, plain, stand_in], AppEnv::Dev),
            Ok(Some("http://mocks:4010/google".into()))
        );
        for refused in [
            vec![id, back],
            vec![secret, back],
            vec![id, secret],
            vec![id, secret, plain],
            vec![id, secret, back, stand_in],
            vec![id, secret, back, look_alike],
        ] {
            assert!(config(&refused, AppEnv::Prod).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn gopays_address_must_be_https_once_customers_can_pay() {
        let stand_in = "http://mocks:4010/gopay";
        let sandbox = "https://gw.sandbox.gopay.com/gp-gw/api/4.0";
        let on = Some("https://api.shop.example/webhooks/gopay");
        for (address, notify, env, starts) in [
            (stand_in, None, AppEnv::Prod, true),
            (stand_in, Some(""), AppEnv::Prod, true),
            (stand_in, on, AppEnv::Prod, false),
            (stand_in, on, AppEnv::Dev, true),
            (sandbox, on, AppEnv::Prod, true),
        ] {
            let mut vars = vec![("GOPAY_API_URL", address)];
            vars.extend(notify.map(|url| ("GOPAY_NOTIFY_URL", url)));
            let config = payments(&vars, env);
            assert_eq!(config.is_ok(), starts, "{address} {notify:?} {env:?}");
        }
    }

    #[test]
    fn search_console_is_off_without_a_key_and_only_googles_in_production() {
        let read = |vars: &[(&str, &str)], env_: AppEnv| {
            SearchConsoleConfig::from_lookup(&env(vars), env_)
        };
        let account = [
            ("SEARCH_CONSOLE_EMAIL", "reader@platform.example"),
            ("SEARCH_CONSOLE_PRIVATE_KEY", "-----BEGIN\\nx"),
        ];
        assert!(read(&[], AppEnv::Prod).unwrap().is_none());
        assert!(read(&account[..1], AppEnv::Prod).is_err());
        assert!(read(&account[1..], AppEnv::Prod).is_err());
        let own = read(&account, AppEnv::Prod).unwrap().unwrap();
        assert_eq!(own.private_key, "-----BEGIN\nx");
        assert_eq!(
            [own.api_url.as_str(), own.token_url.as_str()],
            [
                "https://www.googleapis.com/webmasters/v3",
                "https://oauth2.googleapis.com/token"
            ]
        );
        for name in ["SEARCH_CONSOLE_API_URL", "SEARCH_CONSOLE_TOKEN_URL"] {
            for (address, in_production) in [
                ("http://mocks:4010/google", false),
                ("https://mocks.example/google", false),
                ("http://www.googleapis.com/x", false),
                ("https://googleapis.com.evil.example/x", false),
                ("https://searchconsole.googleapis.com/webmasters/v3", true),
            ] {
                let vars = [account[0], account[1], (name, address)];
                assert_eq!(
                    read(&vars, AppEnv::Prod).is_ok(),
                    in_production,
                    "{address}"
                );
                assert!(read(&vars, AppEnv::Dev).is_ok(), "{address}");
            }
        }
    }

    #[test]
    fn github_is_off_without_settings_and_a_missing_one_stops_the_start() {
        let read =
            |vars: &[(&str, &str)], env_: AppEnv| GithubConfig::from_lookup(&env(vars), env_);
        let app = [
            ("GITHUB_APP_SLUG", "shop-themes"),
            ("GITHUB_APP_CLIENT_ID", "Iv1.abc"),
            ("GITHUB_APP_CLIENT_SECRET", "secret"),
            ("GITHUB_APP_PRIVATE_KEY", "-----BEGIN\\nx"),
            ("GITHUB_APP_WEBHOOK_SECRET", "hook"),
        ];
        assert!(read(&[], AppEnv::Prod).unwrap().is_none());
        for missing in 0..app.len() {
            let mut some = app.to_vec();
            let (name, _) = some.remove(missing);
            let refused = read(&some, AppEnv::Prod).err().unwrap();
            assert!(refused.to_string().contains(name), "{refused}");
        }
        let own = read(&app, AppEnv::Prod).unwrap().unwrap();
        assert_eq!(own.private_key, "-----BEGIN\nx");
        assert_eq!(own.api_url.as_str(), "https://api.github.com/");
        for (address, in_production) in [
            ("http://mocks:4010/github", false),
            ("https://github.com.evil.example/x", false),
            ("https://github.com/x", true),
        ] {
            let vars = [&app[..], &[("GITHUB_APP_WEB_URL", address)]].concat();
            assert_eq!(
                read(&vars, AppEnv::Prod).is_ok(),
                in_production,
                "{address}"
            );
            assert!(read(&vars, AppEnv::Dev).is_ok(), "{address}");
        }
    }

    #[test]
    fn ecomails_addresses_must_be_https_in_production() {
        let config = |vars: &[(&'static str, &'static str)], env| {
            let vars = vars.to_vec();
            let lookup = move |name: &str| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).to_owned())
            };
            EcomailConfig::from_lookup(&lookup, env)
        };
        let none = config(&[], AppEnv::Prod).unwrap();
        assert_eq!(none.api_url.as_str(), "https://api2.ecomailapp.cz/");
        assert_eq!(none.notify_url, None);
        for name in ["ECOMAIL_API_URL", "ECOMAIL_NOTIFY_URL"] {
            let local = [(name, "http://mocks:4010/ecomail")];
            assert!(config(&local, AppEnv::Dev).is_ok());
            assert!(config(&local, AppEnv::Prod).is_err(), "{name}");
        }
    }

    #[test]
    fn payments_config_modes() {
        let none = payments(&[], AppEnv::Dev).unwrap();
        assert!(none.stripe.is_none());
        assert_eq!(none.fio_api_url.as_str(), "https://fioapi.fio.cz/");
        assert_eq!(none.payu_api_url.as_str(), "https://secure.payu.com/");
        assert_eq!(none.payu_notify_url, None, "nobody can pay with PayU");
        assert_eq!(
            none.tatrapay_api_url.as_str(),
            "https://api.tatrabanka.sk/tatrapayplus/production"
        );
        assert_eq!(none.paypal_api_url.as_str(), "https://api-m.paypal.com/");
        assert_eq!(none.paypal_notify_url, None, "nobody can pay with PayPal");
        assert_eq!(
            none.gopay_api_url.as_str(),
            "https://gate.gopay.com/gp-gw/api/4.0"
        );
        assert_eq!(none.gopay_notify_url, None, "nobody can pay with GoPay");
        for (address, env, starts) in [
            ("https://api.shop.example/webhooks/payu", AppEnv::Prod, true),
            ("http://api.shop.example/webhooks/payu", AppEnv::Prod, false),
            ("http://api:8000/webhooks/payu", AppEnv::Dev, true),
        ] {
            for name in [
                "PAYU_NOTIFY_URL",
                "TATRAPAY_RETURN_URL",
                "PAYPAL_NOTIFY_URL",
            ] {
                let config = payments(&[(name, address)], env);
                assert_eq!(config.is_ok(), starts, "{name} {address}");
            }
        }
        assert_eq!(none.besteron_api_url, "https://SERVICE.besteron.com/api/v1");

        let sim = payments(
            &[
                ("STRIPE_MOCK_URL", "http://stripe-mock:12111"),
                ("STRIPE_WEBHOOK_SECRET", "whsec_local_0123456789"),
            ],
            AppEnv::Dev,
        )
        .unwrap()
        .stripe
        .unwrap();
        assert_eq!(sim.mode, StripeMode::Simulator);
        assert_eq!(sim.api_url.as_str(), "http://stripe-mock:12111/");
        assert!(
            payments(
                &[
                    ("STRIPE_MOCK_URL", "http://stripe-mock:12111"),
                    ("STRIPE_WEBHOOK_SECRET", "whsec_local_0123456789"),
                ],
                AppEnv::Prod,
            )
            .is_err(),
            "no simulator in prod"
        );

        let real = payments(
            &[
                ("STRIPE_SECRET_KEY", "sk_live_abc"),
                ("STRIPE_PUBLISHABLE_KEY", "pk_live_abc"),
                ("STRIPE_WEBHOOK_SECRET", "whsec_0123456789abcdef"),
                ("STRIPE_MOCK_URL", "http://ignored"),
            ],
            AppEnv::Prod,
        )
        .unwrap()
        .stripe
        .unwrap();
        assert_eq!(real.mode, StripeMode::Live);
        assert_eq!(real.api_url.as_str(), "https://api.stripe.com/");
        assert!(
            payments(&[("STRIPE_SECRET_KEY", "sk_test_abc")], AppEnv::Dev).is_err(),
            "a real key needs the publishable key and the webhook secret"
        );
        assert!(payments(&[("STRIPE_SECRET_KEY", "pk_test_abc")], AppEnv::Dev).is_err());
    }
    use std::collections::HashMap;

    #[test]
    fn self_signup_is_off_unless_enabled() {
        assert!(!ApiConfig::from_lookup(&env(&[])).unwrap().self_signup);
        assert!(
            ApiConfig::from_lookup(&env(&[("SELF_SIGNUP", "1")]))
                .unwrap()
                .self_signup
        );
        assert!(ApiConfig::from_lookup(&env(&[("SELF_SIGNUP", "yes")])).is_err());
    }

    #[test]
    fn a_shop_domain_is_needed_to_sign_shops_up_in_production() {
        let domain = |env_name, vars: &[(&'static str, &'static str)]| {
            DomainConfig::from_lookup(&env(vars), env_name)
                .map(|c| c.shop_domain)
                .map_err(|e| e.to_string())
        };
        let on = ("SELF_SIGNUP", "1");
        assert_eq!(domain(AppEnv::Dev, &[on]).unwrap(), "localhost");
        assert_eq!(domain(AppEnv::Prod, &[]).unwrap(), "localhost");
        for local in [
            &[on][..],
            &[on, ("SHOP_DOMAIN", "localhost")],
            &[on, ("SHOP_DOMAIN", "shops.localhost")],
        ] {
            let refused = domain(AppEnv::Prod, local).unwrap_err();
            assert_eq!(refused, "missing required environment variable SHOP_DOMAIN");
        }
        let set = [on, ("SHOP_DOMAIN", " Shops.Example. ")];
        assert_eq!(domain(AppEnv::Prod, &set).unwrap(), "shops.example");
        for bad in ["https://shops.example", ".shops.example", "*.shops.example"] {
            assert!(
                domain(AppEnv::Prod, &[("SHOP_DOMAIN", bad)]).is_err(),
                "{bad}"
            );
        }
        let accounts = ("ACCOUNT_DOMAIN", "accounts.example");
        assert!(
            domain(
                AppEnv::Prod,
                &[accounts, ("SHOP_DOMAIN", "x.accounts.example")]
            )
            .is_err()
        );
        let beside = [("ACCOUNT_DOMAIN", "accounts.shops.example"), set[1]];
        assert_eq!(domain(AppEnv::Prod, &beside).unwrap(), "shops.example");
    }

    #[test]
    fn billing_plans_parse_or_refuse_to_start() {
        let none = BillingConfig::from_lookup(&env(&[])).unwrap();
        assert!(none.plans.is_empty());
        let secret = ("STRIPE_BILLING_WEBHOOK_SECRET", "whsec_billing_0123456789");
        let c = BillingConfig::from_lookup(&env(&[
            (
                "BILLING_PLANS",
                " pro:price_123 , growth:price_456,pro:price_old",
            ),
            secret,
        ]))
        .unwrap();
        let plan = |plan: &str, price: &str| (plan.to_owned(), price.to_owned());
        assert_eq!(
            c.plans,
            [
                plan("pro", "price_123"),
                plan("growth", "price_456"),
                plan("pro", "price_old")
            ]
        );
        assert_eq!(c.webhook_secret.as_deref(), Some(secret.1));
        for bad in [
            "pro",
            "pro:",
            ":price_1",
            "Pro:price_1",
            "pro:price_1,growth:price_1",
            "pro:prod_1",
        ] {
            assert!(
                BillingConfig::from_lookup(&env(&[("BILLING_PLANS", bad), secret])).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            BillingConfig::from_lookup(&env(&[("BILLING_PLANS", "pro:price_1")])).err(),
            Some(ConfigError::Missing("STRIPE_BILLING_WEBHOOK_SECRET"))
        );
    }

    #[test]
    fn ops_config_validates_the_secrets_key() {
        assert!(OpsConfig::from_lookup(&env(&[("SECRETS_KEY", "abcd")])).is_err());
        let key = "11".repeat(32);
        let c = OpsConfig::from_lookup(&env(&[("SECRETS_KEY", &key)])).unwrap();
        assert_eq!(c.secrets_key, Some([0x11; 32]));
        assert!(c.metrics_bind.is_none());
        assert_eq!(
            (c.storefront_rate_per_second, c.storefront_rate_burst),
            (20, 120)
        );
    }

    #[test]
    fn checkout_config_refuses_the_fake_gateway_in_prod() {
        let fake = HashMap::from([("PAYMENTS_FAKE", "1")]);
        let lookup = |k: &str| fake.get(k).map(|v| (*v).to_owned());
        assert!(
            CheckoutConfig::from_lookup(&lookup, AppEnv::Dev)
                .unwrap()
                .payments_fake
        );
        assert!(CheckoutConfig::from_lookup(&lookup, AppEnv::Prod).is_err());
        let none = |_: &str| None;
        let c = CheckoutConfig::from_lookup(&none, AppEnv::Prod).unwrap();
        assert!(!c.payments_fake && c.packeta_widget_url.is_none());
        let bad = |k: &str| (k == "PAYMENTS_FAKE").then(|| "yes".to_owned());
        assert!(CheckoutConfig::from_lookup(&bad, AppEnv::Dev).is_err());
    }

    #[test]
    fn storefront_defaults_to_https_without_purges() {
        let cfg = StorefrontConfig::from_lookup(&env(&[])).expect("defaults");
        assert_eq!((cfg.scheme.as_str(), cfg.port), ("https", None));
        assert!(cfg.edge_purge_url.is_none());
        let cfg = StorefrontConfig::from_lookup(&env(&[
            ("PUBLIC_STOREFRONT_SCHEME", "http"),
            ("PUBLIC_STOREFRONT_PORT", "8080"),
        ]))
        .expect("valid");
        assert_eq!((cfg.scheme.as_str(), cfg.port), ("http", Some(8080)));
        assert!(
            StorefrontConfig::from_lookup(&env(&[("PUBLIC_STOREFRONT_SCHEME", "ftp")])).is_err()
        );
        assert!(
            StorefrontConfig::from_lookup(&env(&[(
                "EDGE_PURGE_URL",
                "http://edge:8788/_edge/purge"
            )]))
            .is_err(),
            "purge URL without a token"
        );
    }

    #[test]
    fn experiments_secret_is_optional_but_long() {
        let cfg = StorefrontConfig::from_lookup(&env(&[])).expect("defaults");
        assert!(cfg.experiments_secret.is_none());
        let secret = "0123456789abcdef0123456789abcdef";
        let cfg =
            StorefrontConfig::from_lookup(&env(&[("EXPERIMENTS_SECRET", secret)])).expect("valid");
        assert_eq!(cfg.experiments_secret.as_deref(), Some(secret));
        assert!(matches!(
            StorefrontConfig::from_lookup(&env(&[("EXPERIMENTS_SECRET", "short")])),
            Err(ConfigError::Invalid {
                name: "EXPERIMENTS_SECRET",
                ..
            })
        ));
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn api_defaults_to_prod_on_port_8000() {
        let cfg = ApiConfig::from_lookup(&env(&[])).expect("defaults");
        assert_eq!(cfg.env, AppEnv::Prod);
        assert_eq!(cfg.bind.port(), 8000);
    }

    #[test]
    fn api_rejects_unknown_env() {
        let err = ApiConfig::from_lookup(&env(&[("APP_ENV", "staging")])).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::Invalid {
                name: "APP_ENV",
                ..
            }
        ));
    }

    #[test]
    fn db_requires_url_and_treats_empty_as_missing() {
        let err = DbConfig::from_lookup(&env(&[("DATABASE_URL", "")])).err();
        assert_eq!(err, Some(ConfigError::Missing("DATABASE_URL")));
    }

    #[test]
    fn db_rejects_non_numeric_pool_size() {
        let err = DbConfig::from_lookup(&env(&[
            ("DATABASE_URL", "postgres://x"),
            ("DATABASE_MAX_CONNECTIONS", "lots"),
        ]))
        .err();
        assert!(matches!(
            err,
            Some(ConfigError::Invalid {
                name: "DATABASE_MAX_CONNECTIONS",
                ..
            })
        ));
    }

    #[test]
    fn staff_auth_normalizes_origin_and_defaults_issuer() {
        let cfg = StaffAuthConfig::from_lookup(&env(&[
            ("AUTH_JWKS_URL", "http://auth:3000/api/auth/jwks"),
            ("ADMIN_ORIGIN", "http://admin.localhost:8180/"),
        ]))
        .expect("valid");
        assert_eq!(cfg.admin_origin, "http://admin.localhost:8180");
        assert_eq!(cfg.issuer, "http://auth.localhost");
    }

    #[test]
    fn service_token_must_be_long() {
        let err = ServiceTokenConfig::from_lookup(&env(&[("INTERNAL_API_TOKEN", "short")])).err();
        assert!(matches!(
            err,
            Some(ConfigError::Invalid {
                name: "INTERNAL_API_TOKEN",
                ..
            })
        ));
    }

    #[test]
    fn worker_concurrency_is_bounded() {
        assert_eq!(WorkerConfig::from_lookup(&env(&[])).unwrap().concurrency, 4);
        assert!(WorkerConfig::from_lookup(&env(&[("WORKER_CONCURRENCY", "0")])).is_err());
    }

    #[test]
    fn meili_rejects_non_http_url() {
        let err = MeiliConfig::from_lookup(
            &env(&[
                ("MEILI_URL", "file:///etc/passwd"),
                ("MEILI_SEARCH_KEY", "k"),
            ]),
            "MEILI_SEARCH_KEY",
        )
        .err();
        assert!(matches!(
            err,
            Some(ConfigError::Invalid {
                name: "MEILI_URL",
                ..
            })
        ));
        let missing = MeiliConfig::from_lookup(
            &env(&[("MEILI_URL", "http://meili:7700")]),
            "MEILI_ADMIN_KEY",
        )
        .err();
        assert_eq!(missing, Some(ConfigError::Missing("MEILI_ADMIN_KEY")));
    }

    #[test]
    fn s3_defaults_region() {
        let cfg = S3Config::from_lookup(&env(&[
            ("S3_ENDPOINT", "http://minio:9000"),
            ("S3_ACCESS_KEY_ID", "k"),
            ("S3_SECRET_ACCESS_KEY", "s"),
            ("S3_BUCKET_PUBLIC", "public"),
            ("S3_BUCKET_PRIVATE", "private"),
        ]))
        .expect("valid");
        assert_eq!(cfg.region, "us-east-1");
        assert_eq!(cfg.public_endpoint.as_str(), "http://minio:9000/");
        assert_eq!(cfg.media_base_url.as_str(), "http://minio:9000/public/");
    }

    #[test]
    fn s3_public_endpoint_and_media_url() {
        let cfg = S3Config::from_lookup(&env(&[
            ("S3_ENDPOINT", "http://minio:9000"),
            ("S3_PUBLIC_ENDPOINT", "http://s3.localhost:8080"),
            ("S3_ACCESS_KEY_ID", "k"),
            ("S3_SECRET_ACCESS_KEY", "s"),
            ("S3_BUCKET_PUBLIC", "public"),
            ("S3_BUCKET_PRIVATE", "private"),
        ]))
        .expect("valid");
        assert_eq!(
            cfg.media_base_url.as_str(),
            "http://s3.localhost:8080/public/"
        );
    }
}

#[cfg(test)]
mod auth_service_config_tests {
    use super::*;
    #[test]
    fn internal_auth_configuration_is_required_and_secret_is_validated() {
        assert!(matches!(
            AuthServiceConfig::from_lookup(&|_| None),
            Err(ConfigError::Missing("AUTH_INTERNAL_TOKEN"))
        ));
        let lookup = |key: &str| match key {
            "AUTH_INTERNAL_URL" => Some("http://auth:3000/base".into()),
            "AUTH_INTERNAL_TOKEN" => Some("x".repeat(32)),
            _ => None,
        };
        let cfg = AuthServiceConfig::from_lookup(&lookup).expect("valid configuration");
        assert_eq!(cfg.base_url.as_str(), "http://auth:3000/base/");
        assert!(matches!(
            AuthServiceConfig::from_lookup(&|key| if key == "AUTH_INTERNAL_TOKEN" {
                Some("short".into())
            } else {
                lookup(key)
            }),
            Err(ConfigError::Invalid {
                name: "AUTH_INTERNAL_TOKEN",
                ..
            })
        ));
        assert!(matches!(
            AuthServiceConfig::from_lookup(&|key| if key == "AUTH_INTERNAL_URL" {
                None
            } else {
                lookup(key)
            }),
            Err(ConfigError::Missing("AUTH_INTERNAL_URL"))
        ));
    }

    #[test]
    fn internal_auth_is_optional_for_the_server_but_never_half_configured() {
        assert!(matches!(
            AuthServiceConfig::optional_from_lookup(&|_| None),
            Ok(None)
        ));
        assert!(matches!(
            AuthServiceConfig::optional_from_lookup(
                &|key| (key == "AUTH_INTERNAL_URL").then(|| "http://auth:3000/".into())
            ),
            Err(ConfigError::Missing("AUTH_INTERNAL_TOKEN"))
        ));
        let full = |key: &str| match key {
            "AUTH_INTERNAL_URL" => Some("http://auth:3000/".into()),
            "AUTH_INTERNAL_TOKEN" => Some("x".repeat(32)),
            _ => None,
        };
        assert!(matches!(
            AuthServiceConfig::optional_from_lookup(&full),
            Ok(Some(_))
        ));
    }
}

/// Which model provider serves the AI helpers.
#[derive(Clone, PartialEq, Eq)]
pub enum AiProvider {
    /// The Anthropic Messages API with this key.
    Anthropic { api_key: String },
    /// Deterministic fixtures (tests, local stacks without a key; never with `APP_ENV=prod`).
    Fake,
    /// No key in production: AI endpoints answer `503 ai_unavailable`.
    Disabled,
}

/// AI gateway (spec D21, §12.1). Not `Debug`: holds the API key.
#[derive(Clone)]
pub struct AiConfig {
    /// `ANTHROPIC_API_KEY` set: Anthropic. Unset: the fake provider, or `Disabled` with
    /// `APP_ENV=prod` (fixture text must never reach a real shop).
    pub provider: AiProvider,
    /// `ANTHROPIC_BASE_URL`, default `https://api.anthropic.com/`.
    pub base_url: Url,
    /// The model per helper feature: `AI_MODELS` (`feature=model;...`) over the built-in table.
    /// Features neither names use `AI_HELPER_MODEL`, default `claude-sonnet-5-6`.
    pub models: crate::ai::ModelTable,
    /// `AI_THEME_MODEL`, default `claude-opus-5-6` (AI theme editing, WP24).
    pub theme_model: String,
    /// `AI_TIMEOUT_SECS` per attempt, default 90.
    pub timeout: std::time::Duration,
    /// `AI_MAX_RETRIES` on 408/429/5xx/529 and network errors, default 2.
    pub max_retries: u32,
    /// `AI_PRICES`: `model=input:output[:cache_read];...` USD per MTok over the built-in list
    /// prices.
    pub prices: crate::ai::PriceTable,
    /// `AI_PLAN_QUOTAS`: `plan=tokens;...` monthly tokens per tenant plan, default
    /// `standard=2000000`. Plans not listed get the `standard` quota.
    pub plan_quotas: std::collections::BTreeMap<String, i64>,
}

impl AiConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(&process_env)
    }

    pub fn from_lookup(lookup: Lookup) -> Result<Self, ConfigError> {
        let env: AppEnv = parsed(lookup, "APP_ENV", AppEnv::Prod)?;
        let provider = match get(lookup, "ANTHROPIC_API_KEY") {
            Some(api_key) => AiProvider::Anthropic {
                api_key: api_key.trim().to_owned(),
            },
            None if env == AppEnv::Prod => AiProvider::Disabled,
            None => AiProvider::Fake,
        };
        let base_url = match get(lookup, "ANTHROPIC_BASE_URL") {
            None => Url::parse("https://api.anthropic.com/").map_err(|e| ConfigError::Invalid {
                name: "ANTHROPIC_BASE_URL",
                reason: e.to_string(),
            })?,
            Some(_) => {
                let mut u = url(lookup, "ANTHROPIC_BASE_URL")?;
                if !u.path().ends_with('/') {
                    u.set_path(&format!("{}/", u.path()));
                }
                u
            }
        };
        let prices = match get(lookup, "AI_PRICES") {
            None => crate::ai::PriceTable::default(),
            Some(spec) => {
                crate::ai::PriceTable::parse(&spec).map_err(|reason| ConfigError::Invalid {
                    name: "AI_PRICES",
                    reason,
                })?
            }
        };
        let mut plan_quotas =
            std::collections::BTreeMap::from([("standard".to_owned(), 2_000_000)]);
        for entry in get(lookup, "AI_PLAN_QUOTAS")
            .unwrap_or_default()
            .split(';')
            .map(str::trim)
            .filter(|e| !e.is_empty())
        {
            let invalid = || ConfigError::Invalid {
                name: "AI_PLAN_QUOTAS",
                reason: format!("{entry:?}: expected plan=tokens"),
            };
            let (plan, tokens) = entry.split_once('=').ok_or_else(invalid)?;
            let tokens: i64 = tokens.trim().parse().map_err(|_| invalid())?;
            if tokens < 0 {
                return Err(invalid());
            }
            plan_quotas.insert(plan.trim().to_owned(), tokens);
        }
        let model = |name: &'static str| match get(lookup, name) {
            Some(m) if !crate::ai::is_model_id(&m) => Err(ConfigError::Invalid {
                name,
                reason: "expected a model id".into(),
            }),
            m => Ok(m),
        };
        let models = model("AI_HELPER_MODEL")?
            .map(crate::ai::ModelTable::new)
            .unwrap_or_default()
            .merge(&get(lookup, "AI_MODELS").unwrap_or_default())
            .map_err(|reason| ConfigError::Invalid {
                name: "AI_MODELS",
                reason,
            })?;
        Ok(Self {
            provider,
            base_url,
            models,
            theme_model: model("AI_THEME_MODEL")?.unwrap_or_else(|| "claude-opus-5-6".into()),
            timeout: std::time::Duration::from_secs(parsed(lookup, "AI_TIMEOUT_SECS", 90u64)?),
            max_retries: parsed(lookup, "AI_MAX_RETRIES", 2u32)?,
            prices,
            plan_quotas,
        })
    }
}

#[cfg(test)]
mod ai_config_tests {
    use super::*;

    #[test]
    fn provider_follows_key_and_environment() {
        let dev = |k: &str| (k == "APP_ENV").then(|| "dev".to_owned());
        let cfg = AiConfig::from_lookup(&dev).unwrap();
        assert!(cfg.provider == AiProvider::Fake);
        assert_eq!(cfg.models.get("assistant_chat"), "claude-sonnet-5-6");
        assert_eq!(cfg.models.get("alt_text"), "claude-haiku-5-5");
        assert_eq!(cfg.theme_model, "claude-opus-5-6");
        assert_eq!(cfg.plan_quotas["standard"], 2_000_000);
        assert_eq!(cfg.base_url.as_str(), "https://api.anthropic.com/");
        // Production without a key never falls back to fixtures.
        assert!(AiConfig::from_lookup(&|_| None).unwrap().provider == AiProvider::Disabled);
        let keyed = |k: &str| match k {
            "ANTHROPIC_API_KEY" => Some("sk-test".into()),
            "AI_PLAN_QUOTAS" => Some("pro=9000000; free=0".into()),
            "ANTHROPIC_BASE_URL" => Some("http://127.0.0.1:9/base".into()),
            _ => None,
        };
        let cfg = AiConfig::from_lookup(&keyed).unwrap();
        assert!(matches!(cfg.provider, AiProvider::Anthropic { .. }));
        assert_eq!(cfg.plan_quotas["pro"], 9_000_000);
        assert_eq!(cfg.plan_quotas["free"], 0);
        assert_eq!(cfg.base_url.as_str(), "http://127.0.0.1:9/base/");
        let bad = |k: &str| (k == "AI_PLAN_QUOTAS").then(|| "pro=lots".to_owned());
        assert!(AiConfig::from_lookup(&bad).is_err());
        let bad_model = |k: &str| (k == "AI_HELPER_MODEL").then(|| "a b".to_owned());
        assert!(AiConfig::from_lookup(&bad_model).is_err());
    }

    #[test]
    fn ai_models_overrides_single_features() {
        let with = |helper: &'static str, models: &'static str| {
            AiConfig::from_lookup(&move |k: &str| match k {
                "AI_HELPER_MODEL" => Some(helper.into()),
                "AI_MODELS" => Some(models.into()),
                _ => None,
            })
        };
        let cfg = with("claude-sonnet-5", "alt_text=claude-sonnet-5-6; seo=custom").unwrap();
        for (feature, model) in [
            ("alt_text", "claude-sonnet-5-6"),
            ("seo", "custom"),
            ("review_summary", "claude-haiku-5-5"),
            ("translate", "claude-sonnet-5"),
            ("bulk_plan", "claude-sonnet-5"),
        ] {
            assert_eq!(cfg.models.get(feature), model, "{feature}");
        }
        for bad in ["alt_texts=claude-sonnet-5-6", "alt_text", "alt_text=a b"] {
            assert!(with("claude-sonnet-5", bad).is_err(), "{bad}");
        }
    }
}
