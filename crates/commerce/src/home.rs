use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::queue;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::catalog::{I18n, check_i18n};
use crate::components::Component;
use crate::content::PageStatus;
use crate::experiments;
use crate::markets::invalid;
use crate::storefront::home_sections::EmptyReason;
use crate::storefront::pages::{self as storefront_pages, HeroCopy, HomePage};
use crate::storefront::{self, PublicUrls};
use crate::themes;

pub mod pages;
pub(crate) mod sections;
mod store;
mod texts;

pub use sections::HomeSection;
use sections::{HomeSectionKind, Place};
use store::{Pick, Stored};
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

impl From<store::Row> for Content {
    fn from(row: store::Row) -> Self {
        Self::of(row.sections, row.own_sections)
    }
}

impl Content {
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
    let pick = match shown {
        Shown::DraftOrLive => Pick::DraftOrLive,
        _ => Pick::Live,
    };
    let row = store::row(tx, None, pick).await?;
    Ok(row.map(Content::from).unwrap_or_default())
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
    if let Some(latest) = store::latest_number(tx, None).await? {
        return Ok(latest + 1);
    }
    insert(tx, SYSTEM, Stored::Version(1), &Content::default()).await?;
    Ok(2)
}

async fn insert(
    tx: &mut TenantTx,
    author: &str,
    stored: Stored,
    content: &Content,
) -> Result<Uuid, Error> {
    let own = content.own_sections.is_some();
    store::insert(tx, None, author, stored, &content.sections(), own).await
}

/// The running A/B test that changes the hero or the whole home page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HeroTest {
    pub id: Uuid,
    pub name: String,
}

/// A draft and the live page it was made from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeRevision {
    /// The live version; null before the first change of the page.
    pub live: Option<Uuid>,
    /// The `id` of the saved draft; null without one.
    pub draft: Option<Uuid>,
    /// Whether the page is in the shop. Only content pages have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PageStatus>,
    /// When shoppers see the page from. Only content pages have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<DateTime<Utc>>,
}

/// The unpublished home page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StoredDraft {
    /// Names this save when it is published.
    pub id: Uuid,
    /// The live page is not the one this draft was made from; publishing the draft takes that
    /// change back.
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
    /// The draft with the live page it was made from, else the page as it is now. Send it with
    /// a save and with publishing; after a save, `draft` is the id it returned.
    pub revision: HomeRevision,
    /// The page as it is now. Where it differs from `revision`, the live page changed after the
    /// draft was made: send this one instead once the person has agreed to replace that change.
    pub current: HomeRevision,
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

pub(crate) async fn live_version(tx: &mut TenantTx) -> Result<Option<Uuid>, Error> {
    Ok(current(tx).await?.live)
}

async fn current(tx: &mut TenantTx) -> Result<HomeRevision, Error> {
    Ok(store::revisions(tx, None).await?.current)
}

async fn draft(tx: &mut TenantTx, live_changed: bool) -> Result<Option<StoredDraft>, Error> {
    let Some(row) = store::row(tx, None, Pick::Draft).await? else {
        return Ok(None);
    };
    let id = row.id;
    let (hero, sections) = Content::from(row).shown();
    Ok(Some(StoredDraft {
        id,
        live_changed,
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

struct ShownMarket {
    id: Uuid,
    locales: Vec<String>,
}

async fn shown_markets(tx: &mut TenantTx, every_language: bool) -> Result<Vec<ShownMarket>, Error> {
    Ok(sqlx::query_as!(
        ShownMarket,
        r#"SELECT id, CASE WHEN $1 THEN locales ELSE ARRAY[default_locale] END AS "locales!"
         FROM markets m
         WHERE EXISTS (SELECT 1 FROM platform.domains d
                       WHERE d.market_id = m.id AND d.verified_at IS NOT NULL)
         ORDER BY is_default DESC, code"#,
        every_language
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn by_market(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    shown: Shown,
    every_language: bool,
) -> Result<Vec<(Uuid, HomePage, Vec<(String, EmptyReason)>)>, Error> {
    let mut pages = Vec::new();
    for market in shown_markets(tx, every_language).await? {
        for locale in &market.locales {
            let ctx = storefront::context(tx, urls, market.id, Some(locale), now).await?;
            let (page, left_out) = storefront_pages::home_and_gaps(tx, &ctx, None, shown).await?;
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

#[derive(Default)]
pub(crate) struct Lost {
    pub home: Vec<HomeSection>,
    pub on_pages: Vec<HomeSection>,
    pub components: Vec<Component>,
}

pub(crate) async fn lost_sections(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    theme: Uuid,
) -> Result<Lost, Error> {
    let live = themes::shows(tx, themes::Version::Live).await?;
    let new = themes::shows(tx, themes::Version::Revision(theme)).await?;
    let (_, mut lost) = page(tx, Shown::Live).await?;
    lost.retain(|s| live.section(&s.kind) && !new.section(&s.kind));
    if !lost.is_empty() {
        let seen = seen_ids(tx, urls, now, Shown::Live, false).await?;
        lost.retain(|s| seen.contains(&s.id));
    }
    let mut on_pages = pages::all_live(tx).await?;
    on_pages.retain(|s| {
        let only_text = matches!(s.kind, HomeSectionKind::PageText { .. });
        !s.hidden && !only_text && live.on_page(&s.kind) && !new.on_page(&s.kind)
    });
    let mut components = live.components;
    components.retain(|c| {
        lost.iter()
            .chain(&on_pages)
            .any(|s| s.kind.component(std::slice::from_ref(c)).is_some())
    });
    Ok(Lost {
        home: lost,
        on_pages,
        components,
    })
}

pub async fn editor(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
) -> Result<HomeEditor, Error> {
    let revisions = store::revisions(tx, None).await?;
    let locales: BTreeSet<String> = crate::ai::market_locales(tx).await?.into_iter().collect();
    let winner_since = experiments::hero_promoted_at(tx).await?;
    let (hero, sections) = page(tx, Shown::Live).await?;
    let draft = draft(tx, revisions.live_changed()).await?;
    let (edited_hero, edited) = draft
        .as_ref()
        .map_or((&hero, &sections), |d| (&d.hero, &d.sections));
    let mut whole = vec![HomeSection::hero(edited_hero.clone())];
    whole.extend(edited.iter().cloned());
    let theme = themes::shows(tx, themes::Version::Live).await?;
    Ok(HomeEditor {
        revision: revisions.to_edit,
        current: revisions.current,
        changed_by: store::changed_by(tx, None).await?,
        missing_translations: missing_translations(tx, &whole, &theme.components).await?,
        empty_sections: empty_sections(tx, urls, now).await?,
        supported_sections: theme.types(),
        components: theme.components,
        hero,
        sections,
        draft,
        standard: storefront_pages::standard_hero(tx, &locales).await?,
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
    let rows = store::rows(tx, None, Pick::Versions).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let (id, number, published_at) = (row.id, row.number.unwrap_or(0), row.updated_at);
            let author_email = row.author_email.clone();
            let (hero, sections) = Content::from(row).shown();
            HomeVersion {
                id,
                number,
                hero,
                sections,
                author_email,
                published_at,
            }
        })
        .collect())
}

pub async fn restore(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    lock(tx).await?;
    refuse_page_tested(tx).await?;
    let from = store::row(tx, None, Pick::Version(id)).await?;
    let from = from.ok_or(Error::NotFound)?;
    let from_number = from.number;
    let restored = Content::from(from);
    let live = stored(tx, Shown::Live).await?;
    refuse_tested(tx, &live.hero, &restored.hero).await?;
    let number = begin_version(tx).await?;
    insert(tx, actor, Stored::Version(number), &restored).await?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number, "restored": from_number });
    audit::record(tx, actor, "home.restored", "home_page", None, &diff).await?;
    Ok(())
}

pub(crate) async fn step_back(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    let versions = store::rows(tx, None, Pick::Versions).await?;
    let before = versions.get(1).ok_or(Error::NotFound)?.id;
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
    let standard = storefront_pages::standard_hero(tx, &locales).await?;
    let live = stored(tx, Shown::Live).await?;
    let hero = live.hero.clone();
    let page = live
        .with_texts(texts, &standard)
        .ok_or_else(|| invalid(CODE, "the home page does not take one of the texts"))?;
    refuse_tested(tx, &hero, &page.hero).await?;
    let number = begin_version(tx).await?;
    let id = insert(tx, actor, Stored::Version(number), &page).await?;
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
    let made_from = made_from(tx, None, read).await?;
    let draft = if new_sections.is_some() {
        let draft = Content {
            hero,
            own_sections: new_sections,
        };
        sections::validate(tx, Place::Home, &draft.sections()).await?;
        draft
    } else {
        sections::validate(tx, Place::Home, &[HomeSection::hero(hero.clone())]).await?;
        Content { hero, ..live }
    };
    store::discard_draft(tx, None, None).await?;
    insert(tx, actor, Stored::DraftOf(made_from), &draft).await
}

async fn made_from(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    read: Option<HomeRevision>,
) -> Result<HomeRevision, Error> {
    let revisions = store::revisions(tx, of).await?;
    let Some(read) = read else {
        return Ok(revisions.to_edit);
    };
    let now = revisions.current;
    if read.draft != now.draft || (read.draft.is_none() && read.live != now.live) {
        return Err(Error::Conflict {
            code: "home_draft_changed",
            detail: "somebody else changed the page after the editor read it".into(),
        });
    }
    Ok(read)
}

fn draft_changed() -> Error {
    Error::Conflict {
        code: "home_draft_changed",
        detail: "the draft was saved again or dropped; save yours and publish that".into(),
    }
}

async fn refuse_unseen(
    tx: &mut TenantTx,
    of: Option<Uuid>,
    seen: HomeRevision,
) -> Result<(), Error> {
    let now = store::revisions(tx, of).await?.current;
    if now == seen {
        return Ok(());
    }
    if now.draft != seen.draft || (seen.draft.is_none() && now.live != seen.live) {
        return Err(draft_changed());
    }
    Err(Error::Conflict {
        code: "home_live_changed",
        detail: "the live page is not the one the draft was made from; read the page again, and \
                 publish with its `current` once the person has agreed to replace that change"
            .into(),
    })
}

pub async fn publish(
    tx: &mut TenantTx,
    actor: &str,
    draft: Uuid,
    seen: Option<HomeRevision>,
) -> Result<(), Error> {
    lock(tx).await?;
    refuse_page_tested(tx).await?;
    if let Some(seen) = seen {
        refuse_unseen(tx, None, seen).await?;
    }
    let live = stored(tx, Shown::Live).await?;
    let number = begin_version(tx).await?;
    if !store::number_draft(tx, None, draft, number, actor).await? {
        return Err(draft_changed());
    }
    let published = stored(tx, Shown::Live).await?;
    refuse_tested(tx, &live.hero, &published.hero).await?;
    sections::check_publishable(tx, &published.sections()).await?;
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "home.published", "home_page", None, &diff).await?;
    Ok(())
}

pub(crate) async fn has_own_page(tx: &mut TenantTx) -> Result<bool, Error> {
    Ok(current(tx).await? != HomeRevision::default())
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
    publish(tx, actor, draft, None).await
}

pub(crate) async fn page_to_test(tx: &mut TenantTx, draft: Uuid) -> Result<TestedPage, Error> {
    lock(tx).await?;
    let now = current(tx).await?;
    if now.draft != Some(draft) {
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
        live: now.live,
        page,
    })
}

pub(crate) async fn live_changed_since(
    tx: &mut TenantTx,
    tested: &TestedPage,
) -> Result<bool, Error> {
    Ok(live_version(tx).await? != tested.live)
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
        store::discard_draft(tx, None, None).await?;
    }
    let number = begin_version(tx).await?;
    insert(tx, actor, Stored::Version(number), &tested.page).await?;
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
    let before = store::revisions(tx, None).await?;
    let draft = store::row(tx, None, Pick::Draft).await?;
    store::discard_draft(tx, None, None).await?;
    let number = begin_version(tx).await?;
    let mut live = stored(tx, Shown::Live).await?;
    live.hero.take(copy);
    insert(tx, actor, Stored::Version(number), &live).await?;
    if let Some(draft) = draft {
        let made_from = if before.live_changed() {
            before.to_edit
        } else {
            current(tx).await?
        };
        let author = draft.created_by.clone();
        let mut content = Content::from(draft);
        content.hero.take(copy);
        insert(tx, &author, Stored::DraftOf(made_from), &content).await?;
    }
    Ok(())
}

pub async fn discard(tx: &mut TenantTx, draft: Option<Uuid>) -> Result<(), Error> {
    lock(tx).await?;
    if !store::discard_draft(tx, None, draft).await? && draft.is_some() {
        return Err(draft_changed());
    }
    Ok(())
}
