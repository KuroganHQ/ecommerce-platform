use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::queue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::catalog::{I18n, check_i18n};
use crate::experiments;
use crate::markets::invalid;
use crate::storefront::pages::{self, HeroCopy};

pub const CHANGED_EVENT: &str = "home.changed";
const CODE: &str = "invalid_home";
const SYSTEM: &str = "system";

/// The first section of the home page. A field without a text in
/// any language shows the built-in one; else a language without one shows another language's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeHero {
    /// At most 80 characters per language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<I18n>,
    /// At most 200 characters per language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<I18n>,
    /// The button text, at most 30 characters per language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cta: Option<I18n>,
    /// Without one the page shows the picture of its first recommended product.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<HomeImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeImage {
    /// A processed image asset of the shop.
    pub asset_id: Uuid,
    /// At most 300 characters per language; empty for a picture that is only decoration.
    #[serde(default)]
    pub alt: I18n,
}

impl HomeHero {
    async fn validate(&self, tx: &mut TenantTx) -> Result<(), Error> {
        for (field, texts, max) in [
            ("hero title", &self.title, 80),
            ("hero subtitle", &self.subtitle, 200),
            ("hero cta", &self.cta, 30),
        ] {
            if let Some(texts) = texts {
                check_i18n(field, CODE, texts, max, true)?;
            }
        }
        let Some(image) = &self.image else {
            return Ok(());
        };
        check_i18n("hero picture description", CODE, &image.alt, 300, false)?;
        let ready = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM assets WHERE id = $1 AND status = 'ready') AS "ready!""#,
            image.asset_id
        )
        .fetch_one(&mut **tx)
        .await?;
        if !ready {
            return Err(invalid(
                "invalid_home_image",
                "the picture must be a processed image of this shop",
            ));
        }
        Ok(())
    }

    pub(crate) fn copy(&self) -> HeroCopy {
        HeroCopy {
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            cta: self.cta.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Section {
    id: String,
    #[serde(flatten)]
    kind: SectionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SectionKind {
    Hero(HomeHero),
}

fn sections(hero: HomeHero) -> Result<Value, Error> {
    serde_json::to_value([Section {
        id: "hero".into(),
        kind: SectionKind::Hero(hero),
    }])
    .map_err(|e| Error::Internal(e.to_string()))
}

fn hero_of(sections: Value) -> Result<HomeHero, Error> {
    let sections: Vec<Section> = serde_json::from_value(sections)
        .map_err(|e| Error::Internal(format!("home_versions.sections: {e}")))?;
    Ok(sections
        .into_iter()
        .map(|s| match s.kind {
            SectionKind::Hero(hero) => hero,
        })
        .next()
        .unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Live,
    DraftOrLive,
}

pub(crate) async fn hero(tx: &mut TenantTx, shown: Shown) -> Result<Option<HomeHero>, Error> {
    sqlx::query_scalar!(
        "SELECT sections FROM home_versions WHERE number IS NOT NULL OR $1
         ORDER BY number DESC NULLS FIRST LIMIT 1",
        shown == Shown::DraftOrLive
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(hero_of)
    .transpose()
}

pub(crate) async fn lock(tx: &mut TenantTx) -> Result<(), Error> {
    let tenant = tx.tenant_id();
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('home:' || $1::uuid::text, 0))",
        tenant
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn begin_version(tx: &mut TenantTx) -> Result<i32, Error> {
    let latest = sqlx::query_scalar!("SELECT max(number) FROM home_versions")
        .fetch_one(&mut **tx)
        .await?;
    if let Some(latest) = latest {
        return Ok(latest + 1);
    }
    insert_version(tx, SYSTEM, 1, HomeHero::default()).await?;
    Ok(2)
}

async fn insert_version(
    tx: &mut TenantTx,
    author: &str,
    number: i32,
    hero: HomeHero,
) -> Result<(), Error> {
    sqlx::query!(
        "INSERT INTO home_versions (tenant_id, number, sections, created_by)
         VALUES ($1, $2, $3, $4)",
        tx.tenant_id(),
        number,
        sections(hero)?,
        author
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The running A/B test that changes the hero, which locks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HeroTest {
    pub id: Uuid,
    pub name: String,
}

/// What the home page editor starts from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HomeEditor {
    /// The live hero.
    pub hero: HomeHero,
    /// The built-in texts in every language of the shop's markets.
    pub standard: HeroCopy,
    pub hero_test: Option<HeroTest>,
    /// When the winner of an A/B test last became the hero, which dropped the draft of then.
    pub winner_since: Option<DateTime<Utc>>,
}

pub async fn editor(tx: &mut TenantTx) -> Result<HomeEditor, Error> {
    let locales: BTreeSet<String> = crate::ai::market_locales(tx).await?.into_iter().collect();
    Ok(HomeEditor {
        hero: hero(tx, Shown::Live).await?.unwrap_or_default(),
        standard: pages::standard_hero(tx, &locales).await?,
        hero_test: experiments::running_hero_test(tx).await?,
        winner_since: experiments::hero_promoted_at(tx).await?,
    })
}

async fn lock_unless_tested(tx: &mut TenantTx) -> Result<(), Error> {
    lock(tx).await?;
    match experiments::running_hero_test(tx).await? {
        Some(test) => Err(Error::Conflict {
            code: "hero_test_running",
            detail: format!("the A/B test {} is running; stop it first", test.name),
        }),
        None => Ok(()),
    }
}

/// A published version; the newest is live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HomeVersion {
    pub id: Uuid,
    pub number: i32,
    pub hero: HomeHero,
    /// Absent for the page before its first change and for people who left the team.
    pub author_email: Option<String>,
    pub published_at: DateTime<Utc>,
}

pub async fn versions(tx: &mut TenantTx) -> Result<Vec<HomeVersion>, Error> {
    sqlx::query!(
        r#"SELECT v.id, v.number AS "number!", v.sections, v.updated_at, s.email AS "email?"
           FROM home_versions v LEFT JOIN staff_members s ON s.user_id = v.created_by
           WHERE v.number IS NOT NULL ORDER BY v.number DESC LIMIT 50"#
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|v| {
        Ok(HomeVersion {
            id: v.id,
            number: v.number,
            hero: hero_of(v.sections)?,
            author_email: v.email,
            published_at: v.updated_at,
        })
    })
    .collect()
}

pub async fn restore(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    lock_unless_tested(tx).await?;
    let number = begin_version(tx).await?;
    let from = sqlx::query_scalar!(
        r#"INSERT INTO home_versions (tenant_id, number, sections, created_by)
           SELECT tenant_id, $2, sections, $3 FROM home_versions
           WHERE id = $1 AND number IS NOT NULL
           RETURNING (SELECT number FROM home_versions WHERE id = $1) AS "from!""#,
        id,
        number,
        actor
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number, "restored": from });
    audit::record(tx, actor, "home.restored", "home_page", None, &diff).await?;
    Ok(())
}

pub async fn save_draft(
    tx: &mut TenantTx,
    actor: &str,
    hero: &HomeHero,
    winner_since: Option<DateTime<Utc>>,
) -> Result<Uuid, Error> {
    lock_unless_tested(tx).await?;
    if experiments::hero_promoted_at(tx).await? > winner_since {
        return Err(Error::Conflict {
            code: "hero_winner_newer",
            detail: "the winner of an A/B test became the hero after the editor read it".into(),
        });
    }
    hero.validate(tx).await?;
    discard_draft(tx).await?;
    Ok(sqlx::query_scalar!(
        "INSERT INTO home_versions (tenant_id, sections, created_by) VALUES ($1, $2, $3)
         RETURNING id",
        tx.tenant_id(),
        sections(hero.clone())?,
        actor
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn publish(tx: &mut TenantTx, actor: &str, draft: Uuid) -> Result<(), Error> {
    lock_unless_tested(tx).await?;
    let number = begin_version(tx).await?;
    let published = sqlx::query!(
        "UPDATE home_versions SET number = $1, created_by = $2, updated_at = now()
         WHERE id = $3 AND number IS NULL",
        number,
        actor,
        draft
    )
    .execute(&mut **tx)
    .await?;
    if published.rows_affected() == 0 {
        return Err(Error::Conflict {
            code: "home_draft_changed",
            detail: "the draft was saved again or dropped; save yours and publish that".into(),
        });
    }
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "home.published", "home_page", None, &diff).await?;
    Ok(())
}

pub(crate) async fn merge_hero(
    tx: &mut TenantTx,
    actor: &str,
    copy: &HeroCopy,
) -> Result<(), Error> {
    let number = begin_version(tx).await?;
    let mut hero = hero(tx, Shown::Live).await?.unwrap_or_default();
    for (field, text) in [
        (&mut hero.title, &copy.title),
        (&mut hero.subtitle, &copy.subtitle),
        (&mut hero.cta, &copy.cta),
    ] {
        if text.is_some() {
            field.clone_from(text);
        }
    }
    insert_version(tx, actor, number, hero).await?;
    discard_draft(tx).await
}

async fn discard_draft(tx: &mut TenantTx) -> Result<(), Error> {
    sqlx::query!("DELETE FROM home_versions WHERE number IS NULL")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
