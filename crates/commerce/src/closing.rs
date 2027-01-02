//! What visitors of a closed shop still read (SHOP-312): who the seller is and its legal pages.
//! Whether a shop is closed is [`crate::plans::ensure_open`]'s question.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;

use crate::content::LegalType;
use crate::content::legal::{self, LegalEntity};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ClosedLegalPage {
    pub locale: String,
    /// The page is `/pages/<slug>`.
    pub slug: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ClosedShop {
    pub name: String,
    pub seller: LegalEntity,
    /// Published legal pages in every language, in the order the shop's footer has them.
    pub legal_pages: Vec<ClosedLegalPage>,
}

pub(crate) async fn closed_shop(
    tx: &mut TenantTx,
    name: String,
    now: DateTime<Utc>,
) -> Result<ClosedShop, Error> {
    let mut pages = sqlx::query!(
        r#"SELECT p.legal_type AS "legal_type!", t.locale, t.slug, t.title
           FROM pages p JOIN page_translations t ON t.page_id = p.id
           WHERE p.kind = 'legal' AND p.status = 'published' AND p.published_at <= $1
           ORDER BY t.locale"#,
        now
    )
    .fetch_all(&mut **tx)
    .await?;
    pages.sort_by_key(|p| {
        LegalType::parse(&p.legal_type).and_then(|t| LegalType::ALL.iter().position(|l| *l == t))
    });
    Ok(ClosedShop {
        name,
        seller: legal::entity(tx).await?.entity,
        legal_pages: pages
            .into_iter()
            .map(|p| ClosedLegalPage {
                locale: p.locale,
                slug: p.slug,
                title: p.title,
            })
            .collect(),
    })
}
