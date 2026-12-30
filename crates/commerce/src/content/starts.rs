//! What a new content page starts with.

use std::collections::{BTreeMap, BTreeSet};

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::legal::free_slug;
use super::{Page, PageInput, PageKind, PageStatus, PageTranslation};
use crate::catalog::I18n;
use crate::feeds::slugify;
use crate::home::{self, HomeSection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageTemplate {
    Empty,
    About,
    Contact,
    Landing,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPage {
    pub template: PageTemplate,
    /// In the language of the shop's main market. The other languages of the shop get the title of
    /// the template; an empty page has only this one.
    #[schema(example = "O nás")]
    pub title: String,
}

#[derive(Deserialize)]
struct Start {
    title: I18n,
    sections: Vec<HomeSection>,
}

fn starts() -> Result<BTreeMap<PageTemplate, Start>, Error> {
    serde_json::from_str(include_str!("starts.json"))
        .map_err(|e| Error::Internal(format!("content/starts.json: {e}")))
}

pub async fn create(tx: &mut TenantTx, actor: &str, new: &NewPage) -> Result<Page, Error> {
    let start = starts()?.remove(&new.template).ok_or(Error::NotFound)?;
    let main = sqlx::query_scalar!(
        "SELECT default_locale FROM markets ORDER BY is_default DESC, code LIMIT 1"
    )
    .fetch_one(&mut **tx)
    .await?;
    let shop: BTreeSet<String> = crate::ai::market_locales(tx).await?.into_iter().collect();
    let mut titles = start.title;
    titles.retain(|locale, _| shop.contains(locale));
    titles.insert(main, new.title.trim().to_owned());

    let mut translations = Vec::new();
    for (locale, title) in &titles {
        let slug = match slugify(title, 60) {
            slug if slug.is_empty() => "page".to_owned(),
            slug => slug,
        };
        translations.push(PageTranslation {
            locale: locale.clone(),
            title: title.clone(),
            slug: free_slug(tx, locale, &slug).await?,
            excerpt: String::new(),
            blocks: Vec::new(),
            seo_title: None,
            seo_description: None,
        });
    }
    let input = PageInput {
        kind: PageKind::Page,
        legal_type: None,
        status: PageStatus::Draft,
        published_at: None,
        image_asset_id: None,
        translations,
        still_covers_experiments: false,
    };
    let page = super::create(tx, actor, &input).await?;
    if !start.sections.is_empty() {
        let mut sections = start.sections;
        for section in &mut sections {
            section.kind.keep_languages(&titles.keys().collect());
        }
        home::pages::save_draft(tx, actor, page.id, sections, None).await?;
    }
    Ok(page)
}
