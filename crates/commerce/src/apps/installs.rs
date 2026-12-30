//! A shop's side of an app: the catalog, the consent, the code exchange and uninstalling.
//!
//! The consent makes a one-time code, and the browser takes it to the app's own address. The
//! app exchanges it with its client secret for an API key that belongs to the installation.

use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue::{self, NewJob};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{
    AppCategory, AppRevision, conflict, digest, open_signing_secret, random, record, revisions,
};
use crate::api_keys;
use crate::webhooks::{self, Webhooks};

pub const CODE_TTL: Duration = Duration::from_secs(10 * 60);
/// Tells an app that a shop uninstalled it.
pub const NOTICE_JOB: &str = "apps.uninstalled";
const UNINSTALLED: &str = "app.uninstalled";
const CATALOG_MAX: i64 = 500;

/// The platform's own integrations that are neither a carrier nor a payment method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BuiltInKey {
    Feeds,
    Heureka,
    SearchConsole,
    Ecomail,
    Ga4,
    GoogleAds,
    Meta,
    Sklik,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BuiltIn {
    pub key: BuiltInKey,
    pub on: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CatalogApp {
    pub slug: String,
    pub name: String,
    pub tagline: String,
    pub category: AppCategory,
    pub icon_key: Option<String>,
    pub installed: bool,
    /// Other shops see it too; otherwise it is an app of this shop that is not in the catalog.
    pub listed: bool,
    pub suspended: bool,
    /// Installed, and the shop has something to do: agree to a new version or finish connecting.
    pub needs_attention: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AppCatalog {
    pub apps: Vec<CatalogApp>,
    pub built_in: Vec<BuiltIn>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AppInstallation {
    pub installed_at: DateTime<Utc>,
    /// Absent when the person left the team.
    pub installed_by: Option<String>,
    /// What the shop agreed to, and all the app may do.
    pub agreed: AppRevision,
    /// The app exchanged its code and holds a key.
    pub connected: bool,
    pub last_used_at: Option<DateTime<Utc>>,
    /// The app now asks for something else than the shop agreed to.
    pub asks_again: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AppPage {
    pub slug: String,
    /// What this shop would agree to now.
    pub offered: AppRevision,
    pub listed: bool,
    pub suspended: bool,
    pub installation: Option<AppInstallation>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppConsent {
    /// `offered.id`: exactly what the person read.
    pub revision_id: Uuid,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AppRedirect {
    /// The app's install address with a one-time `code`.
    pub url: String,
}

struct Found {
    id: Uuid,
    slug: String,
    listed: bool,
    suspended: bool,
    offered: Uuid,
    installation: Option<Installed>,
}

struct Installed {
    id: Uuid,
    agreed: Uuid,
    at: DateTime<Utc>,
    by: Option<String>,
    connected: bool,
    last_used_at: Option<DateTime<Utc>>,
}

/// The apps this shop can see: installed, its own, and the catalog.
async fn visible(tx: &mut TenantTx, slug: Option<&str>) -> Result<Vec<Found>, Error> {
    let rows = sqlx::query!(
        r#"SELECT a.id, a.slug, a.listed_revision_id IS NOT NULL AS "listed!",
                  a.suspended_at IS NOT NULL AS "suspended!",
                  CASE WHEN a.tenant_id = $1 THEN (
                      SELECT r.id FROM platform.app_revisions r WHERE r.app_id = a.id
                      ORDER BY r.id DESC LIMIT 1)
                  ELSE coalesce(a.listed_revision_id, i.revision_id) END AS "offered!",
                  i.id AS "installation?", i.revision_id AS "agreed?", i.installed_at AS "at?",
                  s.email AS "by?", k.id IS NOT NULL AS "connected!",
                  k.last_used_at AS "last_used_at?"
           FROM platform.apps a
           LEFT JOIN app_installations i ON i.app_id = a.id AND i.uninstalled_at IS NULL
           LEFT JOIN staff_members s ON s.user_id = i.installed_by
           LEFT JOIN api_keys k ON k.installation_id = i.id AND k.revoked_at IS NULL
           WHERE ($2::text IS NULL OR a.slug = $2)
             AND (i.id IS NOT NULL OR a.tenant_id = $1
                  OR (a.listed_revision_id IS NOT NULL AND a.suspended_at IS NULL))
           ORDER BY i.id IS NULL, a.id LIMIT $3"#,
        tx.tenant_id(),
        slug,
        CATALOG_MAX
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Found {
            id: r.id,
            slug: r.slug,
            listed: r.listed,
            suspended: r.suspended,
            offered: r.offered,
            installation: match (r.installation, r.agreed, r.at) {
                (Some(id), Some(agreed), Some(at)) => Some(Installed {
                    id,
                    agreed,
                    at,
                    by: r.by,
                    connected: r.connected,
                    last_used_at: r.last_used_at,
                }),
                _ => None,
            },
        })
        .collect())
}

async fn pages(
    tx: &mut TenantTx,
    slug: Option<&str>,
) -> Result<Vec<(Uuid, Option<Uuid>, AppPage)>, Error> {
    let found = visible(tx, slug).await?;
    let ids: Vec<Uuid> = found
        .iter()
        .flat_map(|f| [Some(f.offered), f.installation.as_ref().map(|i| i.agreed)])
        .flatten()
        .collect();
    let revisions = revisions(tx, &ids).await?;
    Ok(found
        .into_iter()
        .filter_map(|f| {
            let offered = revisions.get(&f.offered)?.clone();
            let installation = f.installation.as_ref().and_then(|i| {
                let agreed = revisions.get(&i.agreed)?.clone();
                Some(AppInstallation {
                    installed_at: i.at,
                    installed_by: i.by.clone(),
                    connected: i.connected,
                    last_used_at: i.last_used_at,
                    asks_again: !agreed.asks_the_same_as(&offered),
                    agreed,
                })
            });
            let page = AppPage {
                slug: f.slug,
                offered,
                listed: f.listed,
                suspended: f.suspended,
                installation,
            };
            Some((f.id, f.installation.map(|i| i.id), page))
        })
        .collect())
}

async fn built_in(tx: &mut TenantTx, search_console: bool) -> Result<Vec<BuiltIn>, Error> {
    let on = sqlx::query!(
        r#"SELECT EXISTS (SELECT FROM feed_exports) AS "feeds!",
                  EXISTS (SELECT FROM heureka_accounts WHERE enabled) AS "heureka!",
                  EXISTS (SELECT FROM search_console_connections) AS "search_console!",
                  EXISTS (SELECT FROM ecomail_connections WHERE enabled) AS "ecomail!",
                  ARRAY(SELECT platform FROM ad_platforms WHERE enabled) AS "ads!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    let ads = |platform: &str| on.ads.iter().any(|p| p == platform);
    let all = [
        (BuiltInKey::Feeds, on.feeds),
        (BuiltInKey::Heureka, on.heureka),
        (BuiltInKey::SearchConsole, on.search_console),
        (BuiltInKey::Ecomail, on.ecomail),
        (BuiltInKey::Ga4, ads("ga4")),
        (BuiltInKey::GoogleAds, ads("google_ads")),
        (BuiltInKey::Meta, ads("meta")),
        (BuiltInKey::Sklik, ads("sklik")),
    ];
    Ok(all
        .into_iter()
        .filter(|(key, _)| search_console || *key != BuiltInKey::SearchConsole)
        .map(|(key, on)| BuiltIn { key, on })
        .collect())
}

pub async fn catalog(tx: &mut TenantTx, search_console: bool) -> Result<AppCatalog, Error> {
    let apps = pages(tx, None)
        .await?
        .into_iter()
        .map(|(_, _, page)| CatalogApp {
            name: page.offered.name,
            tagline: page.offered.tagline,
            category: page.offered.category,
            icon_key: page.offered.icon_key,
            installed: page.installation.is_some(),
            listed: page.listed,
            suspended: page.suspended,
            needs_attention: !page.suspended
                && page
                    .installation
                    .is_some_and(|i| i.asks_again || !i.connected),
            slug: page.slug,
        })
        .collect();
    Ok(AppCatalog {
        apps,
        built_in: built_in(tx, search_console).await?,
    })
}

async fn find(tx: &mut TenantTx, slug: &str) -> Result<(Uuid, Option<Uuid>, AppPage), Error> {
    pages(tx, Some(slug)).await?.pop().ok_or(Error::NotFound)
}

pub async fn page(tx: &mut TenantTx, slug: &str) -> Result<AppPage, Error> {
    Ok(find(tx, slug).await?.2)
}

/// The shop agrees to `consent.revision_id`. An installed app gets what is new, and its old key
/// ends: the exchange of the new code gives it another one.
pub async fn install(
    tx: &mut TenantTx,
    actor: &str,
    slug: &str,
    consent: &AppConsent,
) -> Result<AppRedirect, Error> {
    let (app, _, page) = find(tx, slug).await?;
    if page.suspended {
        return Err(conflict("app_suspended", "the platform suspended the app"));
    }
    let agreed = page.offered;
    if agreed.id != consent.revision_id {
        return Err(conflict("app_changed", "the app now asks for other things"));
    }
    let mut url =
        reqwest::Url::parse(&agreed.install_url).map_err(|e| Error::Internal(e.to_string()))?;
    let code = random("");
    let expires = Utc::now() + CODE_TTL;
    let installation = sqlx::query!(
        r#"INSERT INTO app_installations
               (id, tenant_id, app_id, revision_id, code_digest, code_expires_at, installed_by)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (tenant_id, app_id) WHERE uninstalled_at IS NULL
           DO UPDATE SET revision_id = $4, code_digest = $5, code_expires_at = $6,
                         installed_by = $7, installed_at = now()
           RETURNING id, (xmax = 0) AS "new!""#,
        crate::id::new_id(),
        tx.tenant_id(),
        app,
        agreed.id,
        digest(&code),
        expires,
        actor
    )
    .fetch_one(&mut **tx)
    .await?;
    api_keys::end_of_installation(tx, installation.id).await?;
    webhooks::subscribe_app(tx, installation.id, &agreed.webhook_url, &agreed.events).await?;
    let change = json!({ "name": agreed.name, "scopes": agreed.scopes, "events": agreed.events });
    record(
        tx,
        actor,
        if installation.new {
            "app.installed"
        } else {
            "app.reconnected"
        },
        app,
        &change,
    )
    .await?;
    url.query_pairs_mut().append_pair("code", &code);
    Ok(AppRedirect { url: url.into() })
}

pub async fn uninstall(tx: &mut TenantTx, actor: &str, slug: &str) -> Result<(), Error> {
    let (app, installation, page) = find(tx, slug).await?;
    let id = installation.ok_or(Error::NotFound)?;
    let agreed = sqlx::query_scalar!(
        "UPDATE app_installations
         SET uninstalled_at = now(), code_digest = NULL, code_expires_at = NULL
         WHERE id = $1 AND uninstalled_at IS NULL RETURNING revision_id",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    api_keys::end_of_installation(tx, id).await?;
    webhooks::unsubscribe_app(tx, id).await?;
    let address = sqlx::query_scalar!(
        "SELECT webhook_url FROM platform.app_revisions WHERE id = $1",
        agreed
    )
    .fetch_one(&mut **tx)
    .await?;
    let body = json!({
        "id": format!("evt_{id}"),
        "type": UNINSTALLED,
        "created_at": Utc::now(),
        "shop_id": tx.tenant_id(),
        "data": {},
    });
    let mut notice = NewJob::new(
        NOTICE_JOB,
        json!({ "app_id": app, "installation_id": id, "url": address, "body": body }),
    );
    notice.tenant_id = Some(tx.tenant_id());
    notice.max_attempts = 40;
    queue::enqueue(&mut **tx, &notice).await?;
    let change = json!({ "name": page.offered.name });
    record(tx, actor, "app.uninstalled", app, &change).await
}

#[derive(Debug, Deserialize)]
struct Notice {
    app_id: Uuid,
    installation_id: Uuid,
    url: String,
    body: Value,
}

/// Worker step for [`NOTICE_JOB`]. The subscription is gone by now, so the notice carries what
/// it needs; only the app's secret is read when it is sent.
pub async fn send_notice(db: &PgPool, hooks: &Webhooks, payload: &Value) -> Result<(), Error> {
    let notice =
        Notice::deserialize(payload).map_err(|e| Error::Internal(format!("notice: {e}")))?;
    let sealed = sqlx::query_scalar!(
        "SELECT signing_secret FROM platform.apps WHERE id = $1",
        notice.app_id
    )
    .fetch_one(db)
    .await?;
    let secret = open_signing_secret(&hooks.secrets, notice.app_id, &sealed)?;
    let id = notice.installation_id;
    webhooks::send(hooks, &notice.url, &secret, id, UNINSTALLED, &notice.body)
        .await
        .map(|_| ())
        .map_err(|(_, why)| Error::Unavailable(why))
}

/// `application/x-www-form-urlencoded`, named as in RFC 6749 §4.1.3.
#[derive(Deserialize, ToSchema)]
pub struct TokenRequest {
    #[schema(example = "authorization_code")]
    pub grant_type: String,
    /// The app's id.
    pub client_id: Uuid,
    pub client_secret: String,
    /// The `code` the browser brought to the install address. Works once, for ten minutes.
    pub code: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TokenResponse {
    /// The API key of this shop: `Authorization: Bearer <access_token>`.
    pub access_token: String,
    /// `Bearer`.
    pub token_type: String,
    /// The scopes the shop agreed to, separated by spaces.
    pub scope: String,
    /// The same id every webhook of this shop carries.
    pub shop_id: Uuid,
    pub shop_name: String,
}

pub async fn exchange(db: &PgPool, request: &TokenRequest) -> Result<TokenResponse, Error> {
    if request.grant_type != "authorization_code" {
        return Err(Error::BadRequest {
            code: "unsupported_grant_type",
            detail: "grant_type must be authorization_code".into(),
        });
    }
    let invalid_grant = || Error::BadRequest {
        code: "invalid_grant",
        detail: "the code is unknown, used, expired or of another app".into(),
    };
    let app = sqlx::query!(
        r#"SELECT client_secret_digest, suspended_at IS NOT NULL AS "suspended!"
           FROM platform.apps WHERE id = $1"#,
        request.client_id
    )
    .fetch_optional(db)
    .await?
    .filter(|app| app.client_secret_digest == digest(&request.client_secret))
    .ok_or(Error::Unauthorized {
        code: "invalid_client",
    })?;
    if app.suspended {
        return Err(Error::Forbidden {
            code: "app_suspended",
        });
    }
    let code = digest(&request.code);
    let shop_id = sqlx::query_scalar!(
        "SELECT platform.install_code_shop($1, $2)",
        request.client_id,
        &code
    )
    .fetch_one(db)
    .await?
    .ok_or_else(invalid_grant)?;
    let mut tx = tenant_tx(db, shop_id).await?;
    let taken = sqlx::query!(
        r#"UPDATE app_installations i SET code_digest = NULL, code_expires_at = NULL
           FROM platform.app_revisions r, platform.tenants t
           WHERE i.code_digest = $1 AND i.app_id = $2 AND i.code_expires_at > now()
             AND i.uninstalled_at IS NULL AND r.id = i.revision_id AND t.id = i.tenant_id
           RETURNING i.id, r.name, r.scopes, t.name AS shop_name"#,
        &code,
        request.client_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(invalid_grant)?;
    let access_token =
        api_keys::create_for_installation(&mut tx, taken.id, &taken.name, &taken.scopes).await?;
    tx.commit().await?;
    Ok(TokenResponse {
        access_token,
        token_type: "Bearer".into(),
        scope: taken.scopes.join(" "),
        shop_id,
        shop_name: taken.shop_name,
    })
}
