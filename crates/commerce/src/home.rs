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
use crate::components::Component;
use crate::experiments;
use crate::markets::invalid;
use crate::storefront::home_sections::EmptyReason;
use crate::storefront::pages::{self, HeroCopy, HomePage};
use crate::storefront::{self, PublicUrls};
use crate::themes;

pub(crate) mod sections;
mod texts;

pub use sections::HomeSection;
use sections::HomeSectionKind;
pub use texts::{HomeText, TextPart};

pub const CHANGED_EVENT: &str = "home.changed";
pub(crate) const CODE: &str = "invalid_home";
pub(crate) const MAX_ALT: usize = 300;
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
    /// At most 300 characters per language. The hero's may be empty for a picture that is only
    /// decoration; in another section such a picture has to say `decorative`.
    #[serde(default)]
    pub alt: I18n,
    /// Only decoration, without a description.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decorative: bool,
}

impl HomeImage {
    pub(crate) fn check(&self) -> Result<(), Error> {
        check_i18n("picture description", CODE, &self.alt, MAX_ALT, false)
            .map_err(|e| e.in_field("alt"))?;
        if self.decorative && !self.alt.is_empty() {
            return Err(
                invalid(CODE, "a picture that is only decoration has no description")
                    .in_field("alt"),
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct HeroLimits {
    pub title: usize,
    pub subtitle: usize,
    pub cta: usize,
}

pub(crate) const HERO_LIMITS: HeroLimits = HeroLimits {
    title: 80,
    subtitle: 200,
    cta: 30,
};

impl HomeHero {
    fn check_texts(&self) -> Result<(), Error> {
        for (field, name, texts, max) in [
            ("title", "hero title", &self.title, HERO_LIMITS.title),
            (
                "subtitle",
                "hero subtitle",
                &self.subtitle,
                HERO_LIMITS.subtitle,
            ),
            ("cta", "hero cta", &self.cta, HERO_LIMITS.cta),
        ] {
            if let Some(texts) = texts {
                sections::check_texts(field, name, texts, max)?;
            }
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Content {
    hero: HomeHero,
    own_sections: Option<Vec<HomeSection>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct TestedPage {
    live: Option<Uuid>,
    page: Content,
}

impl TestedPage {
    pub(crate) fn shown(&self) -> (HomeHero, Vec<HomeSection>) {
        self.page.clone().shown()
    }
}

impl Content {
    fn parse(sections: Value, own_sections: bool) -> Result<Self, Error> {
        let sections: Vec<HomeSection> = serde_json::from_value(sections)
            .map_err(|e| Error::Internal(format!("home_versions.sections: {e}")))?;
        Ok(Self::of(sections, own_sections))
    }

    fn of(sections: Vec<HomeSection>, own_sections: bool) -> Self {
        let mut sections = sections.into_iter();
        let hero = match sections.next().map(|s| s.kind) {
            Some(HomeSectionKind::Hero(hero)) => hero,
            _ => HomeHero::default(),
        };
        Self {
            hero,
            own_sections: own_sections.then(|| sections.collect()),
        }
    }

    fn with_texts(self, texts: &[HomeText], standard: &HeroCopy) -> Option<Self> {
        let own_sections = self.own_sections.is_some() || texts.iter().any(|t| t.section != "hero");
        let (hero, below) = self.shown();
        let mut sections = vec![HomeSection::hero(hero)];
        sections.extend(below);
        for text in texts {
            let section = sections.iter_mut().find(|s| s.id == text.section)?;
            *section = section.with_text(text, standard)?;
        }
        Some(Self::of(sections, own_sections))
    }

    fn shown(self) -> (HomeHero, Vec<HomeSection>) {
        let sections = self
            .own_sections
            .unwrap_or_else(|| sections::standard().to_vec());
        (self.hero, sections)
    }

    fn sections(&self) -> Vec<HomeSection> {
        let mut sections = vec![HomeSection::hero(self.hero.clone())];
        sections.extend(self.own_sections.iter().flatten().cloned());
        sections
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Live,
    DraftOrLive,
    Limits,
    Components { page: u8 },
}

async fn stored(tx: &mut TenantTx, shown: Shown) -> Result<Content, Error> {
    sqlx::query!(
        "SELECT sections, own_sections FROM home_versions WHERE number IS NOT NULL OR $1
         ORDER BY number DESC NULLS FIRST LIMIT 1",
        shown == Shown::DraftOrLive
    )
    .fetch_optional(&mut **tx)
    .await?
    .map_or_else(
        || Ok(Content::default()),
        |v| Content::parse(v.sections, v.own_sections),
    )
}

pub(crate) async fn hero(tx: &mut TenantTx, shown: Shown) -> Result<HomeHero, Error> {
    Ok(stored(tx, shown).await?.hero)
}

pub(crate) async fn page(
    tx: &mut TenantTx,
    shown: Shown,
) -> Result<(HomeHero, Vec<HomeSection>), Error> {
    Ok(stored(tx, shown).await?.shown())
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
    insert(tx, SYSTEM, Some(1), &Content::default()).await?;
    Ok(2)
}

async fn insert(
    tx: &mut TenantTx,
    author: &str,
    number: Option<i32>,
    content: &Content,
) -> Result<Uuid, Error> {
    let sections =
        serde_json::to_value(content.sections()).map_err(|e| Error::Internal(e.to_string()))?;
    Ok(sqlx::query_scalar!(
        "INSERT INTO home_versions (tenant_id, number, sections, own_sections, created_by)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
        tx.tenant_id(),
        number,
        sections,
        content.own_sections.is_some(),
        author
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// The running A/B test that changes the hero or the whole home page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HeroTest {
    pub id: Uuid,
    pub name: String,
}

/// The page an editor has read or saved last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeRevision {
    /// The live version; null before the first change of the page.
    pub live: Option<Uuid>,
    /// The `id` of the saved draft; null without one.
    pub draft: Option<Uuid>,
}

/// The unpublished home page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StoredDraft {
    /// Names this save when it is published.
    pub id: Uuid,
    /// The live page was changed after this save; publishing the draft takes that change back.
    pub live_changed: bool,
    pub hero: HomeHero,
    /// The sections under the hero.
    pub sections: Vec<HomeSection>,
}

/// A section without its texts in a language of a market that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MissingTranslation {
    /// The id of the section.
    pub section: String,
    pub locale: String,
}

/// A section that shoppers of a market do not see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EmptySection {
    /// The id of the section.
    pub section: String,
    pub market: Uuid,
    pub reason: EmptyReason,
}

/// What the home page editor starts from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HomeEditor {
    /// Send it with a save; after the save, `draft` is the id it returned.
    pub revision: HomeRevision,
    /// The e-mail of who saved the draft or published the live page last; null before the first
    /// change and for people who left the team. A discarded draft leaves no name.
    pub changed_by: Option<String>,
    /// The live hero.
    pub hero: HomeHero,
    /// The live sections under the hero.
    pub sections: Vec<HomeSection>,
    pub draft: Option<StoredDraft>,
    /// The section types the live theme shows.
    pub supported_sections: Vec<String>,
    /// The components of the live theme.
    pub components: Vec<Component>,
    /// Of the draft, else of the live page; hidden sections are left out. Shoppers see another
    /// language there.
    pub missing_translations: Vec<MissingTranslation>,
    /// Of the draft, else of the live page, for every market with a domain.
    pub empty_sections: Vec<EmptySection>,
    /// The built-in texts in every language of the shop's markets.
    pub standard: HeroCopy,
    /// It locks the hero; the other sections stay open.
    pub hero_test: Option<HeroTest>,
    /// It tests another home page: a draft can be saved, but not published.
    pub home_test: Option<HeroTest>,
    /// When the winner of an A/B test last became the hero, of the live page and of the draft.
    pub winner_since: Option<DateTime<Utc>>,
}

async fn revision(tx: &mut TenantTx) -> Result<HomeRevision, Error> {
    Ok(sqlx::query_as!(
        HomeRevision,
        r#"SELECT (SELECT id FROM home_versions WHERE number IS NOT NULL
                   ORDER BY number DESC LIMIT 1) AS live,
                  (SELECT id FROM home_versions WHERE number IS NULL) AS draft"#
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(crate) async fn live_version(tx: &mut TenantTx) -> Result<Option<Uuid>, Error> {
    Ok(revision(tx).await?.live)
}

async fn changed_by(tx: &mut TenantTx) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT s.email AS "email?" FROM home_versions v
           LEFT JOIN staff_members s ON s.user_id = v.created_by
           ORDER BY v.updated_at DESC, v.number DESC NULLS LAST LIMIT 1"#
    )
    .fetch_optional(&mut **tx)
    .await?
    .flatten())
}

async fn draft(tx: &mut TenantTx) -> Result<Option<StoredDraft>, Error> {
    let Some(row) = sqlx::query!(
        r#"SELECT id, sections, own_sections,
                  EXISTS (SELECT 1 FROM home_versions live
                          WHERE live.number IS NOT NULL AND live.updated_at > d.updated_at)
                  AS "live_changed!"
           FROM home_versions d WHERE number IS NULL"#
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(None);
    };
    let (hero, sections) = Content::parse(row.sections, row.own_sections)?.shown();
    Ok(Some(StoredDraft {
        id: row.id,
        live_changed: row.live_changed,
        hero,
        sections,
    }))
}

async fn missing_translations(
    tx: &mut TenantTx,
    sections: &[HomeSection],
    components: &[Component],
) -> Result<Vec<MissingTranslation>, Error> {
    let markets = sqlx::query!("SELECT id, locales FROM markets")
        .fetch_all(&mut **tx)
        .await?;
    let mut missing = Vec::new();
    for section in sections {
        let shown: BTreeSet<&String> = markets
            .iter()
            .filter(|m| section.shows_in(m.id))
            .flat_map(|m| &m.locales)
            .collect();
        let texts = section.kind.texts(components);
        let lacking = shown
            .into_iter()
            .filter(|locale| texts.iter().any(|t| !t.contains_key(*locale)));
        missing.extend(lacking.map(|locale| MissingTranslation {
            section: section.id.clone(),
            locale: locale.clone(),
        }));
    }
    Ok(missing)
}

async fn by_market(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    shown: Shown,
    every_language: bool,
) -> Result<Vec<(Uuid, HomePage, Vec<(String, EmptyReason)>)>, Error> {
    let markets = sqlx::query!(
        r#"SELECT id, CASE WHEN $1 THEN locales ELSE ARRAY[default_locale] END AS "locales!"
         FROM markets m
         WHERE EXISTS (SELECT 1 FROM platform.domains d
                       WHERE d.market_id = m.id AND d.verified_at IS NOT NULL)
         ORDER BY is_default DESC, code"#,
        every_language
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut pages = Vec::new();
    for market in markets {
        for locale in &market.locales {
            let ctx = storefront::context(tx, urls, market.id, Some(locale), now).await?;
            let (page, left_out) = pages::home_and_gaps(tx, &ctx, None, shown).await?;
            pages.push((market.id, page, left_out));
        }
    }
    Ok(pages)
}

async fn seen_ids(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    shown: Shown,
    every_language: bool,
) -> Result<BTreeSet<String>, Error> {
    let pages = by_market(tx, urls, now, shown, every_language).await?;
    Ok(pages
        .into_iter()
        .flat_map(|(_, page, _)| page.sections)
        .map(|s| s.id)
        .collect())
}

async fn seen_by_somebody(tx: &mut TenantTx, shown: Shown) -> Result<Vec<HomeSection>, Error> {
    let theme = themes::shows(tx, themes::Version::Live).await?;
    let seen = seen_ids(tx, &PublicUrls::default(), Utc::now(), shown, true).await?;
    let (hero, sections) = page(tx, shown).await?;
    Ok([HomeSection::hero(hero)]
        .into_iter()
        .chain(sections)
        .filter(|s| seen.contains(&s.id) && theme.section(&s.kind))
        .collect())
}

async fn empty_sections(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
) -> Result<Vec<EmptySection>, Error> {
    let pages = by_market(tx, urls, now, Shown::DraftOrLive, false).await?;
    Ok(pages
        .into_iter()
        .flat_map(|(market, _, left_out)| {
            left_out
                .into_iter()
                .map(move |(section, reason)| EmptySection {
                    section,
                    market,
                    reason,
                })
        })
        .collect())
}

pub(crate) async fn lost_sections(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    theme: Uuid,
) -> Result<(Vec<HomeSection>, Vec<Component>), Error> {
    let live = themes::shows(tx, themes::Version::Live).await?;
    let new = themes::shows(tx, themes::Version::Revision(theme)).await?;
    let (_, mut lost) = page(tx, Shown::Live).await?;
    lost.retain(|s| live.section(&s.kind) && !new.section(&s.kind));
    if !lost.is_empty() {
        let seen = seen_ids(tx, urls, now, Shown::Live, false).await?;
        lost.retain(|s| seen.contains(&s.id));
    }
    let mut components = live.components;
    components.retain(|c| {
        lost.iter()
            .any(|s| s.kind.component(std::slice::from_ref(c)).is_some())
    });
    Ok((lost, components))
}

pub async fn editor(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
) -> Result<HomeEditor, Error> {
    let revision = revision(tx).await?;
    let locales: BTreeSet<String> = crate::ai::market_locales(tx).await?.into_iter().collect();
    let winner_since = experiments::hero_promoted_at(tx).await?;
    let (hero, sections) = page(tx, Shown::Live).await?;
    let draft = draft(tx).await?;
    let (edited_hero, edited) = draft
        .as_ref()
        .map_or((&hero, &sections), |d| (&d.hero, &d.sections));
    let mut whole = vec![HomeSection::hero(edited_hero.clone())];
    whole.extend(edited.iter().cloned());
    let theme = themes::shows(tx, themes::Version::Live).await?;
    Ok(HomeEditor {
        revision,
        changed_by: changed_by(tx).await?,
        missing_translations: missing_translations(tx, &whole, &theme.components).await?,
        empty_sections: empty_sections(tx, urls, now).await?,
        supported_sections: theme.types(),
        components: theme.components,
        hero,
        sections,
        draft,
        standard: pages::standard_hero(tx, &locales).await?,
        hero_test: experiments::running_hero_test(tx).await?,
        home_test: experiments::running_home_test(tx).await?,
        winner_since,
    })
}

async fn refuse_tested(tx: &mut TenantTx, live: &HomeHero, new: &HomeHero) -> Result<(), Error> {
    if live == new {
        return Ok(());
    }
    match experiments::running_hero_test(tx).await? {
        Some(test) => Err(Error::Conflict {
            code: "hero_test_running",
            detail: format!("the A/B test {} is running; stop it first", test.name),
        }),
        None => Ok(()),
    }
}

async fn refuse_page_tested(tx: &mut TenantTx) -> Result<(), Error> {
    match experiments::running_home_test(tx).await? {
        Some(test) => Err(Error::Conflict {
            code: "home_test_running",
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
    /// The sections under the hero.
    pub sections: Vec<HomeSection>,
    /// Absent for the page before its first change and for people who left the team.
    pub author_email: Option<String>,
    pub published_at: DateTime<Utc>,
}

pub async fn versions(tx: &mut TenantTx) -> Result<Vec<HomeVersion>, Error> {
    sqlx::query!(
        r#"SELECT v.id, v.number AS "number!", v.sections, v.own_sections, v.updated_at,
                  s.email AS "email?"
           FROM home_versions v LEFT JOIN staff_members s ON s.user_id = v.created_by
           WHERE v.number IS NOT NULL ORDER BY v.number DESC LIMIT 50"#
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|v| {
        let (hero, sections) = Content::parse(v.sections, v.own_sections)?.shown();
        Ok(HomeVersion {
            id: v.id,
            number: v.number,
            hero,
            sections,
            author_email: v.email,
            published_at: v.updated_at,
        })
    })
    .collect()
}

pub async fn restore(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    lock(tx).await?;
    refuse_page_tested(tx).await?;
    let from = sqlx::query!(
        r#"SELECT number AS "number!", sections, own_sections FROM home_versions
           WHERE id = $1 AND number IS NOT NULL"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    let restored = Content::parse(from.sections, from.own_sections)?;
    let live = stored(tx, Shown::Live).await?;
    refuse_tested(tx, &live.hero, &restored.hero).await?;
    let number = begin_version(tx).await?;
    insert(tx, actor, Some(number), &restored).await?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number, "restored": from.number });
    audit::record(tx, actor, "home.restored", "home_page", None, &diff).await?;
    Ok(())
}

pub(crate) async fn step_back(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    let before = sqlx::query_scalar!(
        "SELECT id FROM home_versions WHERE number IS NOT NULL
         ORDER BY number DESC OFFSET 1 LIMIT 1"
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    restore(tx, actor, before).await
}

pub(crate) async fn publish_texts(
    tx: &mut TenantTx,
    actor: &str,
    texts: &[HomeText],
) -> Result<Uuid, Error> {
    lock(tx).await?;
    refuse_page_tested(tx).await?;
    let locales = crate::ai::market_locales(tx).await?.into_iter().collect();
    let standard = pages::standard_hero(tx, &locales).await?;
    let live = stored(tx, Shown::Live).await?;
    let hero = live.hero.clone();
    let page = live
        .with_texts(texts, &standard)
        .ok_or_else(|| invalid(CODE, "the home page does not take one of the texts"))?;
    refuse_tested(tx, &hero, &page.hero).await?;
    let number = begin_version(tx).await?;
    let id = insert(tx, actor, Some(number), &page).await?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "home.published", "home_page", None, &diff).await?;
    Ok(id)
}

pub async fn save_draft(
    tx: &mut TenantTx,
    actor: &str,
    hero: HomeHero,
    new_sections: Option<Vec<HomeSection>>,
    winner_since: Option<DateTime<Utc>>,
    read: Option<HomeRevision>,
) -> Result<Uuid, Error> {
    lock(tx).await?;
    let live = stored(tx, Shown::Live).await?;
    refuse_tested(tx, &live.hero, &hero).await?;
    if experiments::hero_promoted_at(tx).await? > winner_since {
        return Err(Error::Conflict {
            code: "hero_winner_newer",
            detail: "the winner of an A/B test became the hero after the editor read it".into(),
        });
    }
    if let Some(read) = read
        && read != revision(tx).await?
    {
        return Err(Error::Conflict {
            code: "home_draft_changed",
            detail: "somebody else changed the home page after the editor read it".into(),
        });
    }
    let draft = if new_sections.is_some() {
        let draft = Content {
            hero,
            own_sections: new_sections,
        };
        sections::validate(tx, &draft.sections()).await?;
        draft
    } else {
        sections::validate(tx, &[HomeSection::hero(hero.clone())]).await?;
        Content { hero, ..live }
    };
    discard_draft(tx).await?;
    insert(tx, actor, None, &draft).await
}

fn draft_changed() -> Error {
    Error::Conflict {
        code: "home_draft_changed",
        detail: "the draft was saved again or dropped; save yours and publish that".into(),
    }
}

pub async fn publish(tx: &mut TenantTx, actor: &str, draft: Uuid) -> Result<(), Error> {
    lock(tx).await?;
    refuse_page_tested(tx).await?;
    let live = stored(tx, Shown::Live).await?;
    let number = begin_version(tx).await?;
    let published = sqlx::query!(
        "UPDATE home_versions SET number = $1, created_by = $2, updated_at = now()
         WHERE id = $3 AND number IS NULL RETURNING sections, own_sections",
        number,
        actor,
        draft
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(draft_changed)?;
    let published = Content::parse(published.sections, published.own_sections)?;
    refuse_tested(tx, &live.hero, &published.hero).await?;
    sections::check_publishable(tx, &published.sections()).await?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "home.published", "home_page", None, &diff).await?;
    Ok(())
}

pub(crate) async fn has_own_page(tx: &mut TenantTx) -> Result<bool, Error> {
    Ok(revision(tx).await?
        != HomeRevision {
            live: None,
            draft: None,
        })
}

pub(crate) async fn publish_first(
    tx: &mut TenantTx,
    actor: &str,
    hero: HomeHero,
    own: Vec<HomeSection>,
) -> Result<(), Error> {
    let winner = experiments::hero_promoted_at(tx).await?;
    let sections = Some(sections::standard_with(own));
    let draft = save_draft(tx, actor, hero, sections, winner, None).await?;
    publish(tx, actor, draft).await
}

pub(crate) async fn page_to_test(tx: &mut TenantTx, draft: Uuid) -> Result<TestedPage, Error> {
    lock(tx).await?;
    let revision = revision(tx).await?;
    if revision.draft != Some(draft) {
        return Err(draft_changed());
    }
    let page = stored(tx, Shown::DraftOrLive).await?;
    sections::check_publishable(tx, &page.sections()).await?;
    if seen_by_somebody(tx, Shown::DraftOrLive).await? == seen_by_somebody(tx, Shown::Live).await? {
        return Err(Error::Conflict {
            code: "nothing_to_test",
            detail: "shoppers would see the same page; change something they see".into(),
        });
    }
    Ok(TestedPage {
        live: revision.live,
        page,
    })
}

pub(crate) async fn live_changed_since(
    tx: &mut TenantTx,
    tested: &TestedPage,
) -> Result<bool, Error> {
    Ok(revision(tx).await?.live != tested.live)
}

pub(crate) async fn check_start(tx: &mut TenantTx, tested: &TestedPage) -> Result<(), Error> {
    if live_changed_since(tx, tested).await? {
        return Err(Error::Conflict {
            code: "home_changed",
            detail: "the live home page changed after the test was made; make the test again"
                .into(),
        });
    }
    sections::check_publishable(tx, &tested.page.sections()).await
}

pub(crate) async fn publish_tested(
    tx: &mut TenantTx,
    actor: &str,
    tested: &TestedPage,
) -> Result<(), Error> {
    refuse_page_tested(tx).await?;
    let live = stored(tx, Shown::Live).await?;
    refuse_tested(tx, &live.hero, &tested.page.hero).await?;
    if stored(tx, Shown::DraftOrLive).await? == tested.page {
        discard_draft(tx).await?;
    }
    let number = begin_version(tx).await?;
    insert(tx, actor, Some(number), &tested.page).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "home.published", "home_page", None, &diff).await?;
    Ok(())
}

impl HomeHero {
    fn take(&mut self, copy: &HeroCopy) {
        for (field, text) in [
            (&mut self.title, &copy.title),
            (&mut self.subtitle, &copy.subtitle),
            (&mut self.cta, &copy.cta),
        ] {
            if text.is_some() {
                field.clone_from(text);
            }
        }
    }
}

pub(crate) async fn merge_hero(
    tx: &mut TenantTx,
    actor: &str,
    copy: &HeroCopy,
) -> Result<(), Error> {
    refuse_page_tested(tx).await?;
    let draft = sqlx::query!(
        r#"DELETE FROM home_versions d WHERE number IS NULL
           RETURNING sections, own_sections, created_by, updated_at,
                     EXISTS (SELECT 1 FROM home_versions live
                             WHERE live.number IS NOT NULL AND live.updated_at > d.updated_at)
                     AS "live_changed!""#
    )
    .fetch_optional(&mut **tx)
    .await?;
    let number = begin_version(tx).await?;
    let mut live = stored(tx, Shown::Live).await?;
    live.hero.take(copy);
    insert(tx, actor, Some(number), &live).await?;
    if let Some(draft) = draft {
        let mut content = Content::parse(draft.sections, draft.own_sections)?;
        content.hero.take(copy);
        let id = insert(tx, &draft.created_by, None, &content).await?;
        if draft.live_changed {
            sqlx::query!(
                "UPDATE home_versions SET updated_at = $1 WHERE id = $2",
                draft.updated_at,
                id
            )
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

pub async fn discard(tx: &mut TenantTx) -> Result<(), Error> {
    lock(tx).await?;
    discard_draft(tx).await
}

async fn discard_draft(tx: &mut TenantTx) -> Result<(), Error> {
    sqlx::query!("DELETE FROM home_versions WHERE number IS NULL")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
