use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use super::{HomeRevision, HomeSection};
use crate::content::PageStatus;

pub(super) struct Row {
    pub id: Uuid,
    pub number: Option<i32>,
    pub sections: Vec<HomeSection>,
    pub own_sections: bool,
    pub created_by: String,
    pub author_email: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Copy)]
pub(super) enum Stored {
    Version(i32),
    DraftOf(HomeRevision),
}

pub(super) struct Revisions {
    pub current: HomeRevision,
    pub to_edit: HomeRevision,
}

impl Revisions {
    pub fn live_changed(&self) -> bool {
        self.to_edit != self.current
    }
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
                  s.email AS "email?"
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
    stored: Stored,
    sections: &[HomeSection],
    own_sections: bool,
) -> Result<Uuid, Error> {
    let (number, made_from) = match stored {
        Stored::Version(number) => (Some(number), None),
        Stored::DraftOf(live) => (
            None,
            Some(HomeRevision {
                draft: None,
                ..live
            }),
        ),
    };
    let json = |e: serde_json::Error| Error::Internal(e.to_string());
    let sections = serde_json::to_value(sections).map_err(json)?;
    let made_from = made_from
        .map(serde_json::to_value)
        .transpose()
        .map_err(json)?;
    Ok(sqlx::query_scalar!(
        "INSERT INTO home_versions (tenant_id, page_id, number, sections, own_sections, created_by,
                                    made_from)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        tx.tenant_id(),
        of,
        number,
        sections,
        own_sections,
        author,
        made_from
    )
    .fetch_one(&mut **tx)
    .await?)
}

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

pub(super) async fn discard_draft(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    named: Option<Uuid>,
) -> Result<bool, Error> {
    let discarded = sqlx::query!(
        "DELETE FROM home_versions WHERE number IS NULL AND page_id IS NOT DISTINCT FROM $1
           AND ($2::uuid IS NULL OR id = $2)",
        of,
        named
    )
    .execute(&mut **tx)
    .await?;
    Ok(discarded.rows_affected() == 1)
}

pub(super) async fn revisions(tx: &mut TenantTx, of: Option<Uuid>) -> Result<Revisions, Error> {
    let row = sqlx::query!(
        r#"SELECT (SELECT id FROM home_versions
                   WHERE number IS NOT NULL AND page_id IS NOT DISTINCT FROM $1
                   ORDER BY number DESC LIMIT 1) AS live,
                  draft.id AS "draft?", draft.made_from,
                  p.status AS "status?", p.published_at
           FROM (SELECT $1::uuid AS id) page
           LEFT JOIN home_versions draft
                  ON draft.number IS NULL AND draft.page_id IS NOT DISTINCT FROM page.id
           LEFT JOIN pages p ON p.id = page.id"#,
        of
    )
    .fetch_one(&mut **tx)
    .await?;
    let current = HomeRevision {
        live: row.live,
        draft: row.draft,
        status: row.status.as_deref().map(PageStatus::parse),
        published_at: row.published_at,
    };
    let made_from = row
        .made_from
        .map(serde_json::from_value::<HomeRevision>)
        .transpose()
        .map_err(|e| Error::Internal(format!("home_versions.made_from: {e}")))?;
    let to_edit = match row.draft {
        None => current,
        draft => HomeRevision {
            draft,
            ..made_from.unwrap_or_default()
        },
    };
    Ok(Revisions { current, to_edit })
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
