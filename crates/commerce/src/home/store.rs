//! The versions and the draft of one page: of the home page (`of` is `None`) or a content page.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::{HomeRevision, HomeSection};

pub(super) struct Row {
    pub id: Uuid,
    pub number: Option<i32>,
    pub sections: Vec<HomeSection>,
    pub own_sections: bool,
    pub created_by: String,
    pub author_email: Option<String>,
    pub updated_at: DateTime<Utc>,
    /// Only a draft: the live page was changed after it was saved.
    pub live_changed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    DraftOrLive,
    Live,
    Draft,
    Versions,
    Version(Uuid),
}

pub(super) async fn rows(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    pick: Pick,
) -> Result<Vec<Row>, Error> {
    let version = match pick {
        Pick::Version(id) => Some(id),
        _ => None,
    };
    sqlx::query!(
        r#"SELECT v.id, v.number, v.sections, v.own_sections, v.created_by, v.updated_at,
                  s.email AS "email?",
                  v.number IS NULL AND EXISTS (
                      SELECT 1 FROM home_versions live
                      WHERE live.page_id IS NOT DISTINCT FROM $1 AND live.number IS NOT NULL
                        AND live.updated_at > v.updated_at) AS "live_changed!"
           FROM home_versions v LEFT JOIN staff_members s ON s.user_id = v.created_by
           WHERE v.page_id IS NOT DISTINCT FROM $1
             AND CASE WHEN v.number IS NULL THEN $2::boolean ELSE $3::boolean END
             AND ($4::uuid IS NULL OR v.id = $4)
           ORDER BY v.number DESC NULLS FIRST LIMIT $5"#,
        of,
        matches!(pick, Pick::DraftOrLive | Pick::Draft),
        pick != Pick::Draft,
        version,
        if pick == Pick::Versions { 50 } else { 1 }
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Row {
            id: r.id,
            number: r.number,
            sections: serde_json::from_value(r.sections)
                .map_err(|e| Error::Internal(format!("home_versions.sections: {e}")))?,
            own_sections: r.own_sections,
            created_by: r.created_by,
            author_email: r.email,
            updated_at: r.updated_at,
            live_changed: r.live_changed,
        })
    })
    .collect()
}

pub(super) async fn row(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    pick: Pick,
) -> Result<Option<Row>, Error> {
    Ok(rows(tx, of, pick).await?.pop())
}

pub(super) async fn latest_number(
    tx: &mut TenantTx,
    of: Option<Uuid>,
) -> Result<Option<i32>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT max(number) FROM home_versions WHERE page_id IS NOT DISTINCT FROM $1",
        of
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn insert(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    author: &str,
    number: Option<i32>,
    sections: &[HomeSection],
    own_sections: bool,
) -> Result<Uuid, Error> {
    let sections = serde_json::to_value(sections).map_err(|e| Error::Internal(e.to_string()))?;
    Ok(sqlx::query_scalar!(
        "INSERT INTO home_versions (tenant_id, page_id, number, sections, own_sections, created_by)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
        tx.tenant_id(),
        of,
        number,
        sections,
        own_sections,
        author
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// Makes the draft version `number`; false if it is no longer the draft of the page.
pub(super) async fn number_draft(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    draft: Uuid,
    number: i32,
    actor: &str,
) -> Result<bool, Error> {
    let numbered = sqlx::query!(
        "UPDATE home_versions SET number = $1, created_by = $2, updated_at = now()
         WHERE id = $3 AND number IS NULL AND page_id IS NOT DISTINCT FROM $4",
        number,
        actor,
        draft,
        of
    )
    .execute(&mut **tx)
    .await?;
    Ok(numbered.rows_affected() == 1)
}

pub(super) async fn discard_draft(tx: &mut TenantTx, of: Option<Uuid>) -> Result<(), Error> {
    sqlx::query!(
        "DELETE FROM home_versions WHERE number IS NULL AND page_id IS NOT DISTINCT FROM $1",
        of
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) async fn revision(tx: &mut TenantTx, of: Option<Uuid>) -> Result<HomeRevision, Error> {
    Ok(sqlx::query_as!(
        HomeRevision,
        r#"SELECT (SELECT id FROM home_versions
                   WHERE number IS NOT NULL AND page_id IS NOT DISTINCT FROM $1
                   ORDER BY number DESC LIMIT 1) AS live,
                  (SELECT id FROM home_versions
                   WHERE number IS NULL AND page_id IS NOT DISTINCT FROM $1) AS draft"#,
        of
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn changed_by(
    tx: &mut TenantTx,
    of: Option<Uuid>,
) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT s.email AS "email?" FROM home_versions v
           LEFT JOIN staff_members s ON s.user_id = v.created_by
           WHERE v.page_id IS NOT DISTINCT FROM $1
           ORDER BY v.updated_at DESC, v.number DESC NULLS LAST LIMIT 1"#,
        of
    )
    .fetch_optional(&mut **tx)
    .await?
    .flatten())
}
