//! Apps: services of third parties that work with a shop over the Admin API and webhooks.
//! Their code never runs here. An app belongs to the shop that registered it; what it asks for
//! is an immutable revision, and an installation points at the revision its shop agreed to.

pub mod installs;
pub mod review;

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::api_keys::Scope;
use crate::media::AssetVariant;
use crate::webhooks::{self, Webhooks};
use crate::{audit, staff};

const MAX_APPS: i64 = 20;
const ICON_WIDTH: u32 = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AppCategory {
    Orders,
    Products,
    Marketing,
    Shipping,
    Payments,
    Accounting,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AppRevisionState {
    /// Works in the app's home shop only.
    Draft,
    InReview,
    /// Was approved for the catalog.
    Listed,
    /// Sent back by the platform with a `reason`.
    Returned,
}

/// What an app says about itself and asks for. It never changes; an edit makes a new one.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AppRevision {
    pub id: Uuid,
    pub name: String,
    pub tagline: String,
    /// Plain text.
    pub description: String,
    pub category: AppCategory,
    pub icon_asset_id: Option<Uuid>,
    /// Key of the picture in the public bucket.
    pub icon_key: Option<String>,
    pub website: String,
    pub support_email: String,
    pub privacy_url: String,
    /// Where the browser goes with `?code=` after a shop agreed.
    pub install_url: String,
    /// Gets the events, and `app.uninstalled` always.
    pub webhook_url: String,
    pub scopes: Vec<String>,
    pub events: Vec<String>,
    pub state: AppRevisionState,
    /// Why it was returned.
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl AppRevision {
    fn asks_the_same_as(&self, other: &Self) -> bool {
        self.scopes == other.scopes
            && self.events == other.events
            && self.install_url == other.install_url
            && self.webhook_url == other.webhook_url
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppDraft {
    #[schema(min_length = 2, max_length = 40)]
    pub name: String,
    #[schema(min_length = 1, max_length = 90)]
    pub tagline: String,
    /// Plain text.
    #[schema(min_length = 1, max_length = 2000)]
    pub description: String,
    pub category: AppCategory,
    /// A ready picture of this shop.
    #[serde(default)]
    pub icon_asset_id: Option<Uuid>,
    pub website: String,
    pub support_email: String,
    pub privacy_url: String,
    pub install_url: String,
    pub webhook_url: String,
    #[schema(min_items = 1)]
    pub scopes: Vec<Scope>,
    #[serde(default)]
    #[schema(schema_with = webhooks::events_schema)]
    pub events: Vec<String>,
}

/// An app of this shop, for its developer.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MyApp {
    /// The `client_id` of the code exchange.
    pub id: Uuid,
    pub slug: String,
    pub latest: AppRevision,
    /// What other shops see in the catalog.
    pub listed: Option<AppRevision>,
    /// Why the platform suspended the app; absent while it works.
    pub suspended: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MyAppList {
    pub items: Vec<MyApp>,
}

/// Returned by the registration only: the secrets are never shown again.
#[derive(Debug, Serialize, ToSchema)]
pub struct RegisteredApp {
    pub app: MyApp,
    /// Proves the app when it exchanges a code.
    pub client_secret: String,
    /// Signs the webhooks the app gets, from every shop.
    pub signing_secret: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppSecretKind {
    Client,
    Signing,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppSecretRequest {
    pub kind: AppSecretKind,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AppSecret {
    pub secret: String,
}

fn digest(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

fn random(prefix: &str) -> String {
    format!("{prefix}{}", hex::encode(rand::random::<[u8; 32]>()))
}

/// What a new app is known by. The seed of the local stack brings its own.
pub struct AppKeys {
    pub id: Uuid,
    pub client_secret: String,
    pub signing_secret: String,
}

impl AppKeys {
    pub fn random() -> Self {
        Self {
            id: crate::id::new_id(),
            client_secret: random("ecs_"),
            signing_secret: random("whsec_"),
        }
    }
}

fn aad(app: Uuid) -> Vec<u8> {
    format!("app:{app}").into_bytes()
}

/// The secret that signs what the app gets, as stored in `platform.apps`.
pub(crate) fn open_signing_secret(
    secrets: &SecretBox,
    app: Uuid,
    sealed: &[u8],
) -> Result<String, Error> {
    let secret = secrets
        .open(sealed, &aad(app))
        .map_err(|e| Error::Internal(e.to_string()))?;
    String::from_utf8(secret).map_err(|e| Error::Internal(e.to_string()))
}

fn conflict(code: &'static str, detail: &str) -> Error {
    Error::Conflict {
        code,
        detail: detail.to_owned(),
    }
}

async fn revisions(
    db: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, AppRevision>, Error> {
    let rows = sqlx::query_as!(
        AppRevision,
        r#"SELECT id, name, tagline, description, category AS "category: AppCategory",
                  icon_asset_id, icon_key, website, support_email, privacy_url, install_url,
                  webhook_url, scopes, events, state AS "state: AppRevisionState", reason, created_at
           FROM platform.app_revisions WHERE id = ANY($1)"#,
        ids
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r)).collect())
}

fn line(text: &str, field: &str, (min, max): (usize, usize)) -> Result<String, Error> {
    let text = text.trim();
    let length = text.chars().count();
    let printable = text.chars().all(|c| !c.is_control() || c == '\n');
    let one_line = field == "description" || !text.contains('\n');
    if (min..=max).contains(&length) && printable && one_line {
        return Ok(text.to_owned());
    }
    Err(Error::Field {
        code: "invalid_app_text",
        detail: format!("{min}-{max} characters"),
        field: field.to_owned(),
    })
}

async fn icon_key(tx: &mut TenantTx, asset: Uuid) -> Result<String, Error> {
    let variants = sqlx::query_scalar!(
        "SELECT variants FROM assets WHERE id = $1 AND status = 'ready'",
        asset
    )
    .fetch_optional(&mut **tx)
    .await?
    .and_then(|v| serde_json::from_value::<Vec<AssetVariant>>(v).ok())
    .unwrap_or_default();
    let webp = variants.into_iter().filter(|v| v.format == "webp");
    webp.min_by_key(|v| v.width.abs_diff(ICON_WIDTH))
        .map(|v| v.key)
        .ok_or_else(|| Error::Field {
            code: "asset_not_ready",
            detail: "choose a picture of this shop that is ready".into(),
            field: "icon_asset_id".into(),
        })
}

async fn add_revision(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    app: Uuid,
    input: &AppDraft,
) -> Result<(), Error> {
    let address = |url: &str, field: &str| {
        webhooks::check_url(url, hooks.require_https).map_err(|e| e.in_field(field))
    };
    let mut scopes = input.scopes.clone();
    scopes.sort_unstable();
    scopes.dedup();
    if scopes.is_empty() {
        return Err(Error::Field {
            code: "invalid_scopes",
            detail: "choose at least one scope".into(),
            field: "scopes".into(),
        });
    }
    let scopes: Vec<String> = scopes.iter().map(|s| s.as_str().to_owned()).collect();
    let events = if input.events.is_empty() {
        Vec::new()
    } else {
        webhooks::check_events(&input.events)?
    };
    let icon_key = match input.icon_asset_id {
        Some(asset) => Some(icon_key(tx, asset).await?),
        None => None,
    };
    sqlx::query!(
        "INSERT INTO platform.app_revisions
             (id, app_id, name, tagline, description, category, icon_asset_id, icon_key, website,
              support_email, privacy_url, install_url, webhook_url, scopes, events, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        crate::id::new_id(),
        app,
        line(&input.name, "name", (2, 40))?,
        line(&input.tagline, "tagline", (1, 90))?,
        line(&input.description, "description", (1, 2000))?,
        input.category as AppCategory,
        input.icon_asset_id,
        icon_key,
        address(&input.website, "website")?,
        staff::normalize_email(&input.support_email).map_err(|e| e.in_field("support_email"))?,
        address(&input.privacy_url, "privacy_url")?,
        address(&input.install_url, "install_url")?,
        address(&input.webhook_url, "webhook_url")?,
        &scopes,
        &events,
        actor
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn mine(tx: &mut TenantTx, only: Option<Uuid>) -> Result<Vec<MyApp>, Error> {
    let apps = sqlx::query!(
        r#"SELECT a.id, a.slug, a.listed_revision_id, a.suspended_reason,
                  (SELECT r.id FROM platform.app_revisions r WHERE r.app_id = a.id
                   ORDER BY r.id DESC LIMIT 1) AS "latest!"
           FROM platform.apps a
           WHERE a.tenant_id = $1 AND ($2::uuid IS NULL OR a.id = $2) ORDER BY a.id DESC"#,
        tx.tenant_id(),
        only
    )
    .fetch_all(&mut **tx)
    .await?;
    let ids: Vec<Uuid> = apps
        .iter()
        .flat_map(|a| [Some(a.latest), a.listed_revision_id])
        .flatten()
        .collect();
    let revisions = revisions(tx, &ids).await?;
    Ok(apps
        .into_iter()
        .filter_map(|a| {
            Some(MyApp {
                id: a.id,
                slug: a.slug,
                latest: revisions.get(&a.latest)?.clone(),
                listed: a
                    .listed_revision_id
                    .and_then(|id| revisions.get(&id).cloned()),
                suspended: a.suspended_reason,
            })
        })
        .collect())
}

pub async fn my_apps(tx: &mut TenantTx) -> Result<MyAppList, Error> {
    let items = mine(tx, None).await?;
    Ok(MyAppList { items })
}

async fn my_app(tx: &mut TenantTx, id: Uuid) -> Result<MyApp, Error> {
    mine(tx, Some(id)).await?.pop().ok_or(Error::NotFound)
}

/// Locks an app of this shop, so that an edit, a submission and a decision about it take turns.
async fn lock_mine(tx: &mut TenantTx, id: Uuid) -> Result<(), Error> {
    sqlx::query_scalar!(
        "SELECT id FROM platform.apps WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
        id,
        tx.tenant_id()
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(|_| ())
    .ok_or(Error::NotFound)
}

async fn record(
    tx: &mut TenantTx,
    actor: &str,
    action: &str,
    app: Uuid,
    change: &Value,
) -> Result<(), Error> {
    let id = app.to_string();
    audit::record(tx, actor, action, "app", Some(&id), change).await?;
    Ok(())
}

async fn free_slug(tx: &mut TenantTx, name: &str) -> Result<String, Error> {
    let slug = match crate::feeds::slugify(name, 40) {
        s if s.is_empty() => "app".to_owned(),
        s => s,
    };
    let taken = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM platform.apps WHERE slug = $1) AS "taken!""#,
        slug
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(if taken {
        format!("{slug}-{}", hex::encode(rand::random::<[u8; 4]>()))
    } else {
        slug
    })
}

pub async fn register(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    input: &AppDraft,
    keys: AppKeys,
) -> Result<RegisteredApp, Error> {
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM platform.apps WHERE tenant_id = $1"#,
        tx.tenant_id()
    )
    .fetch_one(&mut **tx)
    .await?;
    if count >= MAX_APPS {
        return Err(conflict("too_many_apps", "at most 20 apps of one shop"));
    }
    let AppKeys {
        id,
        client_secret,
        signing_secret,
    } = keys;
    let slug = free_slug(tx, &input.name).await?;
    sqlx::query!(
        "INSERT INTO platform.apps (id, tenant_id, slug, client_secret_digest, signing_secret)
         VALUES ($1, $2, $3, $4, $5)",
        id,
        tx.tenant_id(),
        slug,
        digest(&client_secret),
        hooks.secrets.seal(signing_secret.as_bytes(), &aad(id))
    )
    .execute(&mut **tx)
    .await?;
    add_revision(tx, hooks, actor, id, input).await?;
    let app = my_app(tx, id).await?;
    let change = json!({ "after": app.latest });
    record(tx, actor, "app.registered", id, &change).await?;
    Ok(RegisteredApp {
        app,
        client_secret,
        signing_secret,
    })
}

/// Saves a new revision. One that waited for a decision goes back to a draft.
pub async fn edit(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    id: Uuid,
    input: &AppDraft,
) -> Result<MyApp, Error> {
    lock_mine(tx, id).await?;
    let before = my_app(tx, id).await?;
    sqlx::query!(
        "UPDATE platform.app_revisions SET state = 'draft', submitted_at = NULL
         WHERE app_id = $1 AND state = 'in_review'",
        id
    )
    .execute(&mut **tx)
    .await?;
    add_revision(tx, hooks, actor, id, input).await?;
    let app = my_app(tx, id).await?;
    let change = json!({ "before": before.latest, "after": app.latest });
    record(tx, actor, "app.updated", id, &change).await?;
    Ok(app)
}

pub async fn submit(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<MyApp, Error> {
    lock_mine(tx, id).await?;
    let app = my_app(tx, id).await?;
    if app.suspended.is_some() {
        return Err(conflict("app_suspended", "the platform suspended the app"));
    }
    if matches!(
        app.latest.state,
        AppRevisionState::InReview | AppRevisionState::Listed
    ) {
        return Err(conflict(
            "app_already_submitted",
            "the latest version was sent already",
        ));
    }
    sqlx::query!(
        "UPDATE platform.app_revisions
         SET state = 'in_review', reason = NULL, submitted_at = now() WHERE id = $1",
        app.latest.id
    )
    .execute(&mut **tx)
    .await?;
    let change = json!({ "name": app.latest.name });
    record(tx, actor, "app.submitted", id, &change).await?;
    my_app(tx, id).await
}

/// A new secret; the old one stops working at once.
pub async fn replace_secret(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    id: Uuid,
    kind: AppSecretKind,
) -> Result<AppSecret, Error> {
    lock_mine(tx, id).await?;
    let secret = match kind {
        AppSecretKind::Client => {
            let secret = random("ecs_");
            sqlx::query!(
                "UPDATE platform.apps SET client_secret_digest = $2 WHERE id = $1",
                id,
                digest(&secret)
            )
            .execute(&mut **tx)
            .await?;
            secret
        }
        AppSecretKind::Signing => {
            let secret = random("whsec_");
            sqlx::query!(
                "UPDATE platform.apps SET signing_secret = $2 WHERE id = $1",
                id,
                hooks.secrets.seal(secret.as_bytes(), &aad(id))
            )
            .execute(&mut **tx)
            .await?;
            secret
        }
    };
    let name = my_app(tx, id).await?.latest.name;
    record(
        tx,
        actor,
        "app.secret_replaced",
        id,
        &json!({ "name": name }),
    )
    .await?;
    Ok(AppSecret { secret })
}
