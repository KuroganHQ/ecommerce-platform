use platform::Error;
use platform::db::TenantTx;
use platform::queue;
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::markets::invalid;

pub const CHANGED_EVENT: &str = "brand.changed";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Brand {
    pub name: String,
    /// The image at the top of every email (`null` = the shop's name).
    pub logo_asset_id: Option<Uuid>,
    /// Whether the storefront and checkout show the logo too.
    pub logo_in_shop: bool,
}

pub async fn load(tx: &mut TenantTx) -> Result<Brand, Error> {
    let tenant_id = tx.tenant_id();
    Ok(sqlx::query_as!(
        Brand,
        r#"SELECT t.name, s.logo_asset_id AS "logo_asset_id?",
                  coalesce(s.logo_in_shop, false) AS "logo_in_shop!"
           FROM platform.tenants t LEFT JOIN email_settings s ON s.tenant_id = t.id
           WHERE t.id = $1"#,
        tenant_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn set_name(tx: &mut TenantTx, actor: &str, name: &str) -> Result<Brand, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(invalid("invalid_name", "name must be 1-200 characters"));
    }
    let old = load(tx).await?.name;
    let tenant_id = tx.tenant_id();
    sqlx::query!(
        "UPDATE platform.tenants SET name = $2 WHERE id = $1",
        tenant_id,
        name
    )
    .execute(&mut **tx)
    .await?;
    let diff = json!({ "name": { "old": old, "new": name } });
    audit::record(tx, actor, "brand.name_updated", "brand", None, &diff).await?;
    changed(tx).await
}

pub async fn set_logo(tx: &mut TenantTx, actor: &str, asset: Option<Uuid>) -> Result<Brand, Error> {
    if let Some(asset) = asset {
        let ready = sqlx::query_scalar!(
            r#"SELECT status = 'ready' AS "ready!" FROM assets WHERE id = $1"#,
            asset
        )
        .fetch_optional(&mut **tx)
        .await?;
        if ready != Some(true) {
            return Err(invalid(
                "invalid_logo",
                "the logo must be a processed image of this shop",
            ));
        }
    }
    let old = load(tx).await?.logo_asset_id;
    let tenant_id = tx.tenant_id();
    sqlx::query!(
        "INSERT INTO email_settings (tenant_id, logo_asset_id, logo_in_shop) VALUES ($1, $2, true)
         ON CONFLICT (tenant_id) DO UPDATE SET logo_asset_id = EXCLUDED.logo_asset_id,
             logo_in_shop = true, updated_at = now()",
        tenant_id,
        asset
    )
    .execute(&mut **tx)
    .await?;
    let diff = json!({ "logo_asset_id": { "old": old, "new": asset } });
    audit::record(tx, actor, "email_branding.update", "brand", None, &diff).await?;
    changed(tx).await
}

async fn changed(tx: &mut TenantTx) -> Result<Brand, Error> {
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    load(tx).await
}
