use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::sections::{self, HomeSectionKind, PageBlocks, Place};
use super::store::{self, Pick, Stored};
use super::{
    EmptySection, HomeRevision, HomeSection, MissingTranslation, SYSTEM, Shown, draft_changed,
    made_from, missing_translations, refuse_unseen, shown_markets,
};
use crate::catalog::I18n;
use crate::components::Component;
use crate::content::{self, Page};
use crate::storefront::content::page_gaps;
use crate::storefront::pages::{self as storefront_pages, HeroCopy};
use crate::storefront::{self, PublicUrls};
use crate::{audit, themes};

/// The unpublished sections of a content page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PageDraft {
    /// Names this save when it is published.
    pub id: Uuid,
    /// The live page is not the one this draft was made from: it has newer sections, or it went
    /// into the shop, out of it or to another date.
    pub live_changed: bool,
    pub sections: Vec<HomeSection>,
}

/// What the editor of a content page starts from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PageEditor {
    /// The draft with the live page it was made from, else the page as it is now. Send it with
    /// a save and with publishing; after a save, `draft` is the id it returned.
    pub revision: HomeRevision,
    /// The page as it is now. Where it differs from `revision`, the live page changed after the
    /// draft was made: send this one instead once the person has agreed to replace that change.
    pub current: HomeRevision,
    /// The e-mail of who changed the sections last; null before the first change and for people
    /// who left the team.
    pub changed_by: Option<String>,
    /// The live sections. A page that was never edited here has only its text.
    pub sections: Vec<HomeSection>,
    pub draft: Option<PageDraft>,
    /// The section types the live theme shows. Without `page_text` it shows the text of the page
    /// and no other section.
    pub supported_sections: Vec<String>,
    /// The components of the live theme.
    pub components: Vec<Component>,
    /// Of the draft, else of the live sections.
    pub missing_translations: Vec<MissingTranslation>,
    /// Of the draft, else of the live sections, for every market with a domain.
    pub empty_sections: Vec<EmptySection>,
    /// What a hero without texts of its own shows, in every language of the shop's markets.
    pub standard: HeroCopy,
}

/// A published version of the sections of a content page; the newest is live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PageVersion {
    pub id: Uuid,
    pub number: i32,
    pub sections: Vec<HomeSection>,
    /// Absent for the page before its first change and for people who left the team.
    pub author_email: Option<String>,
    pub published_at: DateTime<Utc>,
}

async fn lock(tx: &mut TenantTx, page: Uuid) -> Result<(), Error> {
    sqlx::query_scalar!(
        "SELECT id FROM pages WHERE id = $1 AND kind = 'page' FOR UPDATE",
        page
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(())
}

fn text_of(sections: &[HomeSection]) -> PageBlocks {
    let text = sections.iter().find_map(|s| match &s.kind {
        HomeSectionKind::PageText { blocks } => Some(blocks.clone()),
        _ => None,
    });
    text.unwrap_or_default()
}

fn only_text(page: &Page) -> Vec<HomeSection> {
    let blocks = page
        .translations
        .iter()
        .map(|t| (t.locale.clone(), t.blocks.clone()));
    vec![HomeSection::page_text(blocks.collect())]
}

pub(crate) async fn sections(
    tx: &mut TenantTx,
    page: Uuid,
    shown: Shown,
) -> Result<Option<Vec<HomeSection>>, Error> {
    let pick = match shown {
        Shown::DraftOrLive => Pick::DraftOrLive,
        _ => Pick::Live,
    };
    Ok(store::row(tx, Some(page), pick).await?.map(|r| r.sections))
}

async fn live(tx: &mut TenantTx, page: &Page) -> Result<Vec<HomeSection>, Error> {
    let own = sections(tx, page.id, Shown::Live).await?;
    Ok(own.unwrap_or_else(|| only_text(page)))
}

async fn begin_version(tx: &mut TenantTx, page: &Page) -> Result<i32, Error> {
    if let Some(latest) = store::latest_number(tx, Some(page.id)).await? {
        return Ok(latest + 1);
    }
    let first = Stored::Version(1);
    store::insert(tx, Some(page.id), SYSTEM, first, &only_text(page), true).await?;
    Ok(2)
}

async fn put_live_text(
    tx: &mut TenantTx,
    page: Uuid,
    sections: &[HomeSection],
) -> Result<(), Error> {
    let blocks =
        serde_json::to_value(text_of(sections)).map_err(|e| Error::Internal(e.to_string()))?;
    sqlx::query!(
        "UPDATE page_translations SET blocks = coalesce($2::jsonb -> locale, '[]')
         WHERE page_id = $1",
        page,
        blocks
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn content_page(tx: &mut TenantTx, id: Uuid) -> Result<Page, Error> {
    let page = content::get(tx, id).await?;
    if page.kind != content::PageKind::Page {
        return Err(Error::NotFound);
    }
    Ok(page)
}

pub async fn editor(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    now: DateTime<Utc>,
    id: Uuid,
) -> Result<PageEditor, Error> {
    let page = content_page(tx, id).await?;
    let sections = live(tx, &page).await?;
    let revisions = store::revisions(tx, Some(id)).await?;
    let draft = store::row(tx, Some(id), Pick::Draft).await?;
    let draft = draft.map(|row| PageDraft {
        id: row.id,
        live_changed: revisions.live_changed(),
        sections: row.sections,
    });
    let edited = draft.as_ref().map_or(&sections, |d| &d.sections);
    let theme = themes::shows(tx, themes::Version::Live).await?;
    let missing_translations = missing_translations(tx, edited, &theme.components).await?;
    let mut empty_sections = Vec::new();
    for market in shown_markets(tx, false).await? {
        let market = market.id;
        let ctx = storefront::context(tx, urls, market, None, now).await?;
        let gaps = page_gaps(tx, &ctx, id).await?;
        empty_sections.extend(gaps.into_iter().map(|(section, reason)| EmptySection {
            section,
            market,
            reason,
        }));
    }
    let locales: BTreeSet<String> = crate::ai::market_locales(tx).await?.into_iter().collect();
    let titles: BTreeMap<_, _> = page
        .translations
        .iter()
        .map(|t| (&t.locale, &t.title))
        .collect();
    let titles: I18n = locales
        .iter()
        .filter_map(|l| {
            let title = titles.get(l).or_else(|| titles.values().next())?;
            Some((l.clone(), (*title).clone()))
        })
        .collect();
    Ok(PageEditor {
        revision: revisions.to_edit,
        current: revisions.current,
        changed_by: store::changed_by(tx, Some(id)).await?,
        missing_translations,
        empty_sections,
        supported_sections: theme.types(),
        components: theme.components,
        standard: HeroCopy {
            title: Some(titles),
            ..storefront_pages::standard_hero(tx, &locales).await?
        },
        sections,
        draft,
    })
}

pub async fn save_draft(
    tx: &mut TenantTx,
    actor: &str,
    page: Uuid,
    mut sections: Vec<HomeSection>,
    read: Option<HomeRevision>,
) -> Result<Uuid, Error> {
    lock(tx, page).await?;
    let made_from = made_from(tx, Some(page), read).await?;
    sections::validate(tx, Place::ContentPage, &sections).await?;
    for section in &mut sections {
        if let HomeSectionKind::PageText { blocks } = &mut section.kind {
            *blocks = sections::normalized(blocks)?;
        }
    }
    store::discard_draft(tx, Some(page), None).await?;
    let draft = Stored::DraftOf(made_from);
    store::insert(tx, Some(page), actor, draft, &sections, true).await
}

pub async fn discard(tx: &mut TenantTx, page: Uuid, draft: Uuid) -> Result<(), Error> {
    lock(tx, page).await?;
    if !store::discard_draft(tx, Some(page), Some(draft)).await? {
        return Err(draft_changed());
    }
    Ok(())
}

/// When shoppers start to see a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishWhen {
    /// Also when the page waits for a date.
    Now,
    From(DateTime<Utc>),
}

pub async fn publish(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
    seen: HomeRevision,
    when: Option<PublishWhen>,
) -> Result<HomeRevision, Error> {
    lock(tx, id).await?;
    refuse_unseen(tx, Some(id), seen).await?;
    let page = content_page(tx, id).await?;
    let mut number = None;
    if let Some(draft) = seen.draft {
        let next = begin_version(tx, &page).await?;
        store::number_draft(tx, Some(id), draft, next, actor).await?;
        let published = live(tx, &page).await?;
        sections::check_publishable(tx, &published).await?;
        put_live_text(tx, id, &published).await?;
        number = Some(next);
    }
    let from = match when {
        Some(PublishWhen::From(from)) => Some(from),
        _ => None,
    };
    sqlx::query!(
        "UPDATE pages SET status = 'published', updated_at = now(),
                published_at = coalesce($2, CASE WHEN status = 'published' AND NOT $3
                                                 THEN published_at
                                                 ELSE least(published_at, now()) END)
         WHERE id = $1",
        id,
        from,
        when == Some(PublishWhen::Now)
    )
    .execute(&mut **tx)
    .await?;
    let diff = json!({ "number": number, "from": from });
    audit::record(
        tx,
        actor,
        "page.published",
        "page",
        Some(&id.to_string()),
        &diff,
    )
    .await?;
    content::changed(tx, id).await?;
    Ok(store::revisions(tx, Some(id)).await?.current)
}

pub async fn take_down(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<HomeRevision, Error> {
    lock(tx, id).await?;
    sqlx::query!(
        "UPDATE pages SET status = 'draft', updated_at = now() WHERE id = $1",
        id
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "page.taken_down",
        "page",
        Some(&id.to_string()),
        &json!({}),
    )
    .await?;
    content::changed(tx, id).await?;
    Ok(store::revisions(tx, Some(id)).await?.current)
}

pub async fn versions(tx: &mut TenantTx, page: Uuid) -> Result<Vec<PageVersion>, Error> {
    content_page(tx, page).await?;
    let rows = store::rows(tx, Some(page), Pick::Versions).await?;
    Ok(rows
        .into_iter()
        .map(|row| PageVersion {
            id: row.id,
            number: row.number.unwrap_or(0),
            sections: row.sections,
            author_email: row.author_email,
            published_at: row.updated_at,
        })
        .collect())
}

pub async fn restore(
    tx: &mut TenantTx,
    actor: &str,
    page: Uuid,
    version: Uuid,
) -> Result<(), Error> {
    lock(tx, page).await?;
    let from = store::row(tx, Some(page), Pick::Version(version)).await?;
    let from = from.ok_or(Error::NotFound)?;
    let latest = store::latest_number(tx, Some(page)).await?;
    let number = latest.unwrap_or(0) + 1;
    let restored = Stored::Version(number);
    store::insert(tx, Some(page), actor, restored, &from.sections, true).await?;
    put_live_text(tx, page, &from.sections).await?;
    let diff = json!({ "number": number, "restored": from.number });
    audit::record(
        tx,
        actor,
        "page.restored",
        "page",
        Some(&page.to_string()),
        &diff,
    )
    .await?;
    content::changed(tx, page).await
}

pub(crate) async fn write_text(
    tx: &mut TenantTx,
    actor: &str,
    page: &Page,
    text: &PageBlocks,
) -> Result<(), Error> {
    let written = |text: &PageBlocks| {
        let mut text = text.clone();
        text.retain(|_, blocks| !blocks.is_empty());
        text
    };
    if written(&text_of(&only_text(page))) == written(text) {
        return Ok(());
    }
    let number = begin_version(tx, page).await?;
    let mut sections = live(tx, page).await?;
    match sections
        .iter_mut()
        .find(|s| matches!(s.kind, HomeSectionKind::PageText { .. }))
    {
        Some(section) => {
            section.kind = HomeSectionKind::PageText {
                blocks: text.clone(),
            }
        }
        None => sections.push(HomeSection::page_text(text.clone())),
    }
    let version = Stored::Version(number);
    store::insert(tx, Some(page.id), actor, version, &sections, true).await?;
    Ok(())
}

pub(crate) async fn all_live(tx: &mut TenantTx) -> Result<Vec<HomeSection>, Error> {
    let live = sqlx::query_scalar!(
        "SELECT DISTINCT ON (v.page_id) v.sections FROM home_versions v
         JOIN pages p ON p.id = v.page_id AND p.kind = 'page' AND p.status = 'published'
         WHERE v.number IS NOT NULL ORDER BY v.page_id, v.number DESC"
    )
    .fetch_all(&mut **tx)
    .await?;
    let parse = |sections| {
        serde_json::from_value::<Vec<HomeSection>>(sections)
            .map_err(|e| Error::Internal(format!("home_versions.sections: {e}")))
    };
    let pages = live.into_iter().map(parse).collect::<Result<Vec<_>, _>>()?;
    Ok(pages.into_iter().flatten().collect())
}
