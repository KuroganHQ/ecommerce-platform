pub mod decimal;
pub mod html;
pub mod reader;
pub mod record;
pub mod redirects;
pub mod report;
pub mod run;
pub mod shopify;
pub mod shoptet;
pub mod source;
mod stage;
pub mod tabular;
pub mod woocommerce;
mod writer;

use hmac::{Hmac, KeyInit, Mac};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

pub const QUEUE: &str = "moving";
pub const MEDIA_QUEUE: &str = "moving_media";
pub const ORIGIN: &str = "move";

pub(crate) async fn mark(tx: &mut TenantTx) -> Result<(), Error> {
    sqlx::query!("SELECT set_config('app.event_origin', $1, true)", ORIGIN)
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn marked(tx: &mut TenantTx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT coalesce(current_setting('app.event_origin', true), '') = $1 AS "moving!""#,
        ORIGIN
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(crate) async fn brought_picture(tx: &mut TenantTx, asset_id: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM import_mappings
                          WHERE source = $1 AND entity_type = 'asset' AND entity_id = $2) AS "x!""#,
        ORIGIN,
        asset_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

fn erased_mark(key: &[u8], email: &str) -> Result<Vec<u8>, Error> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(internal)?;
    mac.update(email.as_bytes());
    Ok(mac.finalize().into_bytes().to_vec())
}

pub(crate) async fn remember_erased(tx: &mut TenantTx, email: &str) -> Result<(), Error> {
    let sources = sqlx::query!("SELECT id, erased_key FROM move_sources")
        .fetch_all(&mut **tx)
        .await?;
    for s in sources {
        sqlx::query!(
            "UPDATE move_sources SET erased = array_append(erased, $2)
             WHERE id = $1 AND $2 <> ALL (erased)",
            s.id,
            erased_mark(&s.erased_key, email)?
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn begin(db: &PgPool, tenant_id: Uuid) -> Result<TenantTx, Error> {
    let mut tx = tenant_tx(db, tenant_id).await?;
    mark(&mut tx).await?;
    Ok(tx)
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}
