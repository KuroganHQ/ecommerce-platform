use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;

const PREFIX: &str = "ecp_";
const MAX_ACTIVE: i64 = 20;
const MAX_NAME: usize = 80;

/// What a key may do. `write` includes `read`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[schema(as = ApiScope)]
pub enum Scope {
    #[serde(rename = "products:read")]
    ProductsRead,
    #[serde(rename = "products:write")]
    ProductsWrite,
    #[serde(rename = "inventory:read")]
    InventoryRead,
    #[serde(rename = "inventory:write")]
    InventoryWrite,
    #[serde(rename = "orders:read")]
    OrdersRead,
    #[serde(rename = "orders:write")]
    OrdersWrite,
    #[serde(rename = "customers:read")]
    CustomersRead,
    #[serde(rename = "discounts:read")]
    DiscountsRead,
    #[serde(rename = "discounts:write")]
    DiscountsWrite,
    #[serde(rename = "content:read")]
    ContentRead,
    #[serde(rename = "content:write")]
    ContentWrite,
    #[serde(rename = "themes:read")]
    ThemesRead,
    #[serde(rename = "themes:write")]
    ThemesWrite,
}

impl Scope {
    pub const ALL: [Self; 13] = [
        Self::ProductsRead,
        Self::ProductsWrite,
        Self::InventoryRead,
        Self::InventoryWrite,
        Self::OrdersRead,
        Self::OrdersWrite,
        Self::CustomersRead,
        Self::DiscountsRead,
        Self::DiscountsWrite,
        Self::ContentRead,
        Self::ContentWrite,
        Self::ThemesRead,
        Self::ThemesWrite,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProductsRead => "products:read",
            Self::ProductsWrite => "products:write",
            Self::InventoryRead => "inventory:read",
            Self::InventoryWrite => "inventory:write",
            Self::OrdersRead => "orders:read",
            Self::OrdersWrite => "orders:write",
            Self::CustomersRead => "customers:read",
            Self::DiscountsRead => "discounts:read",
            Self::DiscountsWrite => "discounts:write",
            Self::ContentRead => "content:read",
            Self::ContentWrite => "content:write",
            Self::ThemesRead => "themes:read",
            Self::ThemesWrite => "themes:write",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }

    pub fn grants(self, asked: Self) -> bool {
        let written = self.as_str().strip_suffix(":write");
        self == asked || written.is_some_and(|area| asked.as_str() == format!("{area}:read"))
    }
}

pub fn actor(id: Uuid) -> String {
    format!("key:{id}")
}

pub fn is_api_key(token: &str) -> bool {
    token.starts_with(PREFIX)
}

fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiKey {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    /// The key's last characters, to tell keys apart.
    pub hint: String,
    pub created_at: DateTime<Utc>,
    /// To the minute; absent until the first request.
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ApiKeyList {
    /// Keys that work, newest first.
    pub items: Vec<ApiKey>,
}

/// Returned by create only: the key is never shown again.
#[derive(Debug, Serialize, ToSchema)]
pub struct CreatedApiKey {
    pub api_key: ApiKey,
    /// Send it as `Authorization: Bearer <key>`.
    pub key: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewApiKey {
    /// 1-80 characters: which program uses the key.
    #[schema(max_length = 80)]
    pub name: String,
    #[schema(min_items = 1)]
    pub scopes: Vec<Scope>,
}

pub async fn list(tx: &mut TenantTx) -> Result<ApiKeyList, Error> {
    let items = sqlx::query_as!(
        ApiKey,
        "SELECT id, name, scopes, hint, created_at, last_used_at
         FROM api_keys WHERE revoked_at IS NULL AND installation_id IS NULL ORDER BY id DESC"
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(ApiKeyList { items })
}

pub async fn create(
    tx: &mut TenantTx,
    actor: &str,
    input: &NewApiKey,
) -> Result<CreatedApiKey, Error> {
    let name = input.name.trim();
    if !(1..=MAX_NAME).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(Error::Validation {
            code: "invalid_name",
            detail: format!("1-{MAX_NAME} characters"),
        });
    }
    let mut scopes = input.scopes.clone();
    scopes.sort_unstable();
    scopes.dedup();
    if scopes.is_empty() {
        return Err(Error::Validation {
            code: "invalid_scopes",
            detail: "choose at least one scope".into(),
        });
    }
    let scopes: Vec<String> = scopes.iter().map(|s| s.as_str().to_owned()).collect();
    let tenant_id = tx.tenant_id();
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('api_keys:' || $1::text, 0))",
        tenant_id.to_string()
    )
    .execute(&mut **tx)
    .await?;
    let active =
        sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM api_keys WHERE revoked_at IS NULL AND installation_id IS NULL"#)
            .fetch_one(&mut **tx)
            .await?;
    if active >= MAX_ACTIVE {
        return Err(Error::Conflict {
            code: "too_many_api_keys",
            detail: format!("at most {MAX_ACTIVE} active keys"),
        });
    }
    let (api_key, key) = insert(tx, actor, name, &scopes, None).await?;
    audit::record(
        tx,
        actor,
        "api_key.created",
        "api_key",
        Some(&api_key.id.to_string()),
        &json!({ "after": { "name": api_key.name, "scopes": api_key.scopes } }),
    )
    .await?;
    Ok(CreatedApiKey { api_key, key })
}

async fn insert(
    tx: &mut TenantTx,
    actor: &str,
    name: &str,
    scopes: &[String],
    installation: Option<Uuid>,
) -> Result<(ApiKey, String), Error> {
    let key = format!("{PREFIX}{}", hex::encode(rand::random::<[u8; 32]>()));
    let api_key = sqlx::query_as!(
        ApiKey,
        "INSERT INTO api_keys
             (id, tenant_id, name, scopes, digest, hint, created_by, installation_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, name, scopes, hint, created_at, last_used_at",
        crate::id::new_id(),
        tx.tenant_id(),
        name,
        scopes,
        digest(&key),
        &key[key.len() - 4..],
        actor,
        installation
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((api_key, key))
}

/// The key of an installed app; the installation has no other. The consent that led to it is
/// in the log, so the key itself is not.
pub(crate) async fn create_for_installation(
    tx: &mut TenantTx,
    installation: Uuid,
    name: &str,
    scopes: &[String],
) -> Result<String, Error> {
    let made_by = format!("installation:{installation}");
    let (_, key) = insert(tx, &made_by, name, scopes, Some(installation)).await?;
    Ok(key)
}

pub(crate) async fn end_of_installation(
    tx: &mut TenantTx,
    installation: Uuid,
) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE api_keys SET revoked_at = now() WHERE installation_id = $1 AND revoked_at IS NULL",
        installation
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn revoke(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let name = sqlx::query_scalar!(
        "UPDATE api_keys SET revoked_at = now()
         WHERE id = $1 AND revoked_at IS NULL AND installation_id IS NULL RETURNING name",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    audit::record(
        tx,
        actor,
        "api_key.revoked",
        "api_key",
        Some(&id.to_string()),
        &json!({ "before": { "name": name } }),
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ActiveKey {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub scopes: Vec<Scope>,
    used_lately: bool,
}

pub async fn active(db: &PgPool, token: &str) -> Result<Option<ActiveKey>, Error> {
    let row = sqlx::query!(
        r#"SELECT id AS "id!", tenant_id AS "tenant_id!", scopes AS "scopes!",
                  used_lately AS "used_lately!"
           FROM platform.active_api_key($1)"#,
        digest(token)
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| ActiveKey {
        id: r.id,
        tenant_id: r.tenant_id,
        scopes: r.scopes.iter().filter_map(|s| Scope::parse(s)).collect(),
        used_lately: r.used_lately,
    }))
}

pub async fn mark_used(db: &PgPool, key: &ActiveKey) -> Result<(), Error> {
    if key.used_lately {
        return Ok(());
    }
    let mut tx = tenant_tx(db, key.tenant_id).await?;
    sqlx::query!(
        "UPDATE api_keys SET last_used_at = now() WHERE id = $1",
        key.id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_includes_read_of_the_same_area_only() {
        assert!(Scope::OrdersWrite.grants(Scope::OrdersRead));
        assert!(Scope::OrdersWrite.grants(Scope::OrdersWrite));
        assert!(!Scope::OrdersRead.grants(Scope::OrdersWrite));
        assert!(!Scope::ProductsWrite.grants(Scope::OrdersRead));
        assert!(!Scope::CustomersRead.grants(Scope::OrdersWrite));
    }

    #[test]
    fn the_stored_name_is_the_name_in_the_api() {
        for scope in Scope::ALL {
            assert_eq!(json!(scope), scope.as_str());
            assert_eq!(Scope::parse(scope.as_str()), Some(scope));
        }
    }
}
