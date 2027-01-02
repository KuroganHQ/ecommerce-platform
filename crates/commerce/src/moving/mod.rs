//! Moving a whole shop here from another platform (SHOP-306). A [`reader::Reader`] per platform
//! turns files or API answers into neutral [`record::Record`]s; one [`writer`] puts them into the
//! shop, so the check, identity and safety rules exist once.
//!
//! A [`run`] reads first and writes only when the merchant says so. Both go in short turns on
//! their own queue: a turn commits what it did together with the job of the next one.

pub mod decimal;
pub mod html;
pub mod reader;
pub mod record;
pub mod redirects;
pub mod report;
pub mod run;
pub mod shoptet;
pub mod source;
mod stage;
pub mod tabular;
mod writer;

use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use sqlx::PgPool;
use uuid::Uuid;

/// The jobs of a move and the search and cache jobs its events cause.
pub const QUEUE: &str = "moving";
/// Encoding the pictures a move brought: an ordinary upload does not wait behind them.
pub const MEDIA_QUEUE: &str = "moving_media";
/// `app.event_origin` of a move. The outbox keeps its events from webhooks, flows, mail and AI.
pub const ORIGIN: &str = "move";

/// Events published in this transaction from now on belong to a move.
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

async fn begin(db: &PgPool, tenant_id: Uuid) -> Result<TenantTx, Error> {
    let mut tx = tenant_tx(db, tenant_id).await?;
    mark(&mut tx).await?;
    Ok(tx)
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(e.to_string())
}
