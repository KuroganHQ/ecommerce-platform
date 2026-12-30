use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::tenant_tx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{AppRevision, conflict, line, lock_mine, my_app, record, revisions};
use crate::audit::PLATFORM_ACTOR;

#[derive(Debug, Serialize, ToSchema)]
pub struct PlatformApp {
    pub id: Uuid,
    pub slug: String,
    /// The shop that registered the app.
    pub home_shop: String,
    pub waiting: Option<AppRevision>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub listed: Option<AppRevision>,
    /// The newest version, whatever its state.
    pub latest: AppRevision,
    pub suspended: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PlatformAppList {
    /// Apps that wait, are in the catalog or are suspended; the longest waiting first.
    pub items: Vec<PlatformApp>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppDecision {
    /// The version the operator read.
    pub revision_id: Uuid,
    /// Puts it into the catalog; otherwise it goes back with the `reason`.
    pub list: bool,
    #[schema(max_length = 500)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppSuspension {
    /// Why; absent = the app works again.
    #[schema(max_length = 500)]
    pub reason: Option<String>,
}

pub async fn list(db: &PgPool) -> Result<PlatformAppList, Error> {
    let mut conn = db.acquire().await?;
    let apps = sqlx::query!(
        r#"SELECT a.id, a.slug, t.name AS home_shop, a.listed_revision_id, a.suspended_reason,
                  r.id AS "waiting?", r.submitted_at,
                  (SELECT n.id FROM platform.app_revisions n WHERE n.app_id = a.id
                   ORDER BY n.id DESC LIMIT 1) AS "latest!"
           FROM platform.apps a
           JOIN platform.tenants t ON t.id = a.tenant_id
           LEFT JOIN platform.app_revisions r ON r.app_id = a.id AND r.state = 'in_review'
           WHERE r.id IS NOT NULL OR a.listed_revision_id IS NOT NULL OR a.suspended_at IS NOT NULL
           ORDER BY r.submitted_at NULLS LAST, a.id DESC"#
    )
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = apps
        .iter()
        .flat_map(|a| [a.waiting, a.listed_revision_id, Some(a.latest)])
        .flatten()
        .collect();
    let revisions = revisions(&mut conn, &ids).await?;
    let known = |id: Option<Uuid>| id.and_then(|id| revisions.get(&id).cloned());
    let items = apps
        .into_iter()
        .filter_map(|a| {
            Some(PlatformApp {
                id: a.id,
                slug: a.slug,
                home_shop: a.home_shop,
                waiting: known(a.waiting),
                submitted_at: a.submitted_at,
                listed: known(a.listed_revision_id),
                latest: known(Some(a.latest))?,
                suspended: a.suspended_reason,
            })
        })
        .collect();
    Ok(PlatformAppList { items })
}

async fn home(db: &PgPool, app: Uuid) -> Result<Uuid, Error> {
    sqlx::query_scalar!("SELECT tenant_id FROM platform.apps WHERE id = $1", app)
        .fetch_optional(db)
        .await?
        .ok_or(Error::NotFound)
}

pub async fn decide(
    db: &PgPool,
    operator: &str,
    id: Uuid,
    decision: &AppDecision,
) -> Result<(), Error> {
    let mut home = tenant_tx(db, home(db, id).await?).await?;
    let tx = &mut home;
    lock_mine(tx, id).await?;
    let reason = match (decision.list, decision.reason.as_deref()) {
        (true, _) => None,
        (false, reason) => Some(line(reason.unwrap_or_default(), "reason", (1, 500))?),
    };
    let decided = sqlx::query_scalar!(
        "UPDATE platform.app_revisions
         SET state = CASE WHEN $3::text IS NULL THEN 'listed' ELSE 'returned' END, reason = $3,
             decided_by = $4, decided_at = now()
         WHERE id = $1 AND app_id = $2 AND state = 'in_review' RETURNING name",
        decision.revision_id,
        id,
        reason.as_deref(),
        operator
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(name) = decided else {
        return Err(conflict("app_changed", "this version no longer waits"));
    };
    if decision.list {
        sqlx::query!(
            "UPDATE platform.apps SET listed_revision_id = $2 WHERE id = $1",
            id,
            decision.revision_id
        )
        .execute(&mut **tx)
        .await?;
    }
    let change = json!({ "name": name, "reason": reason });
    record(
        tx,
        PLATFORM_ACTOR,
        if decision.list {
            "app.listed"
        } else {
            "app.returned"
        },
        id,
        &change,
    )
    .await?;
    home.commit().await?;
    Ok(())
}

pub async fn suspend(db: &PgPool, id: Uuid, input: &AppSuspension) -> Result<(), Error> {
    let mut home = tenant_tx(db, home(db, id).await?).await?;
    let tx = &mut home;
    lock_mine(tx, id).await?;
    let reason = match input.reason.as_deref() {
        Some(reason) => Some(line(reason, "reason", (1, 500))?),
        None => None,
    };
    sqlx::query!(
        "UPDATE platform.apps
         SET suspended_reason = $2,
             suspended_at = CASE WHEN $2::text IS NULL THEN NULL ELSE coalesce(suspended_at, now()) END
         WHERE id = $1",
        id,
        reason.as_deref()
    )
    .execute(&mut **tx)
    .await?;
    let name = my_app(tx, id).await?.latest.name;
    let change = json!({ "name": name, "reason": reason });
    record(
        tx,
        PLATFORM_ACTOR,
        if reason.is_some() {
            "app.suspended"
        } else {
            "app.allowed_again"
        },
        id,
        &change,
    )
    .await?;
    home.commit().await?;
    Ok(())
}
