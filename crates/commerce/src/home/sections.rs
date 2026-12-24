use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{CODE, HomeHero, HomeImage};
use crate::catalog::{I18n, check_i18n};
use crate::content::blocks::href_ok;
use crate::markets::invalid;

const MAX_SECTIONS: usize = 12;
pub(crate) const MAX_HEADING: usize = 60;
pub(crate) const MAX_LARGE_CATEGORIES: usize = 3;
pub(crate) const MAX_SMALL_CATEGORIES: usize = 12;
pub(crate) const MAX_PRODUCTS: usize = 8;
pub(crate) const MAX_TEXT: usize = 600;
pub(crate) const MAX_PARAGRAPHS: usize = 4;
pub(crate) const MAX_BUTTON: usize = 30;
const FOR_YOU_AFTER: usize = 2;

/// One section of the home page. The hero is always the first one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HomeSection {
    /// Names the section across edits and is its address on the page: the id of the standard
    /// section of the same type (`featured`), or `s-` and 1 to 62 of a-z and 0-9.
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// The markets that show it; empty = every market.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markets: Vec<Uuid>,
    #[serde(flatten)]
    pub kind: HomeSectionKind,
}

/// A heading that is left out is the built-in one. At most 60 characters per language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HomeSectionKind {
    Hero(HomeHero),
    /// At most 2 sections.
    Categories {
        layout: CategoryLayout,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<I18n>,
        /// At most 3 large or 12 small ones; empty = the shop's first main categories.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        category_ids: Vec<Uuid>,
    },
    /// At most 3 sections.
    Products {
        layout: ProductLayout,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<I18n>,
        source: ProductSource,
    },
    /// Shows only to visitors who allowed personalisation. At most 1, after two other sections.
    ForYou {},
    /// The newest posts. At most 1 section.
    Blog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<I18n>,
    },
    /// At most 4 sections. Its texts need the same languages.
    TextPicture {
        heading: I18n,
        /// Plain text, at most 600 characters per language; each line is a paragraph, at most 4.
        text: I18n,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<HomeImage>,
        #[serde(default)]
        image_side: ImageSide,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        button: Option<HomeButton>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CategoryLayout {
    Large,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProductLayout {
    Row,
    Grid,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageSide {
    Left,
    #[default]
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProductSource {
    /// An open seasonal collection, else the best sellers, else the newest products.
    Automatic {},
    /// The shop's first main category.
    FirstCategory {},
    Category {
        id: Uuid,
    },
    Collection {
        id: Uuid,
    },
    Picked {
        /// 1 to 8 products.
        product_ids: Vec<Uuid>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeButton {
    /// At most 30 characters per language.
    pub label: I18n,
    /// A shop path (`/c/tricka`) or an `https:`, `mailto:` or `tel:` URL.
    pub href: String,
}

pub(crate) fn paragraphs(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty())
}

impl HomeSection {
    pub(super) fn new(id: &str, kind: HomeSectionKind) -> Self {
        Self {
            id: id.into(),
            hidden: false,
            markets: Vec::new(),
            kind,
        }
    }

    pub(super) fn hero(hero: HomeHero) -> Self {
        Self::new("hero", HomeSectionKind::Hero(hero))
    }

    fn id_allowed(&self) -> bool {
        if let Some(own) = self.id.strip_prefix("s-") {
            return (1..=62).contains(&own.len())
                && own
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        }
        standard()
            .iter()
            .chain([&Self::hero(HomeHero::default())])
            .any(|s| s.id == self.id && discriminant(&s.kind) == discriminant(&self.kind))
    }

    pub(crate) fn shows_in(&self, market: Uuid) -> bool {
        !self.hidden && (self.markets.is_empty() || self.markets.contains(&market))
    }
}

pub(super) fn standard() -> [HomeSection; 6] {
    use HomeSectionKind::{Blog, Categories, ForYou, Products};
    let categories = |layout| Categories {
        layout,
        heading: None,
        category_ids: Vec::new(),
    };
    let products = |layout, source| Products {
        layout,
        heading: None,
        source,
    };
    [
        HomeSection::new("categories", categories(CategoryLayout::Large)),
        HomeSection::new("by-category", categories(CategoryLayout::Small)),
        HomeSection::new(
            "featured",
            products(ProductLayout::Row, ProductSource::Automatic {}),
        ),
        HomeSection::new("for-you", ForYou {}),
        HomeSection::new(
            "spotlight",
            products(ProductLayout::Grid, ProductSource::FirstCategory {}),
        ),
        HomeSection::new("home-blog", Blog { heading: None }),
    ]
}

fn refuse(detail: impl Into<String>) -> Error {
    invalid(CODE, detail)
}

fn distinct(what: &str, ids: &[Uuid], min: usize, max: usize) -> Result<(), Error> {
    if ids.len() < min || ids.len() > max || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
    {
        return Err(refuse(format!(
            "the section lists {min}-{max} different {what}"
        )));
    }
    Ok(())
}

impl HomeSectionKind {
    fn most(&self) -> (&'static str, usize) {
        match self {
            Self::Hero(_) => ("hero", 1),
            Self::Categories { .. } => ("categories", 2),
            Self::Products { .. } => ("products", 3),
            Self::ForYou {} => ("for_you", 1),
            Self::Blog { .. } => ("blog", 1),
            Self::TextPicture { .. } => ("text_picture", 4),
        }
    }

    fn image(&self) -> Option<&HomeImage> {
        match self {
            Self::Hero(HomeHero { image, .. }) | Self::TextPicture { image, .. } => image.as_ref(),
            _ => None,
        }
    }

    pub(super) fn texts(&self) -> Vec<&I18n> {
        let texts = match self {
            Self::Hero(hero) => vec![
                hero.title.as_ref(),
                hero.subtitle.as_ref(),
                hero.cta.as_ref(),
            ],
            Self::Categories { heading, .. }
            | Self::Products { heading, .. }
            | Self::Blog { heading } => vec![heading.as_ref()],
            Self::ForYou {} => Vec::new(),
            Self::TextPicture { heading, .. } => vec![Some(heading)],
        };
        let alt = self.image().map(|i| &i.alt).filter(|alt| !alt.is_empty());
        texts.into_iter().flatten().chain(alt).collect()
    }

    fn check(&self) -> Result<(), Error> {
        match self {
            Self::Hero(hero) => hero.check_texts()?,
            Self::Categories { heading, .. }
            | Self::Products { heading, .. }
            | Self::Blog { heading } => {
                if let Some(heading) = heading {
                    check_i18n("section heading", CODE, heading, MAX_HEADING, true)?;
                }
            }
            Self::ForYou {} => {}
            Self::TextPicture {
                heading,
                text,
                image,
                button,
                ..
            } => {
                check_i18n("section heading", CODE, heading, MAX_HEADING, true)?;
                check_i18n("section text", CODE, text, MAX_TEXT, true)?;
                if text
                    .values()
                    .any(|t| paragraphs(t).count() > MAX_PARAGRAPHS)
                {
                    return Err(refuse(format!(
                        "a section text has at most {MAX_PARAGRAPHS} paragraphs"
                    )));
                }
                if let Some(button) = button {
                    check_i18n("section button", CODE, &button.label, MAX_BUTTON, true)?;
                    if !href_ok(&button.href) {
                        return Err(refuse(
                            "a button leads to a shop path (/...) or an https:, mailto: or tel: URL",
                        ));
                    }
                }
                let alt = image.as_ref().map(|i| &i.alt).filter(|alt| !alt.is_empty());
                let label = button.as_ref().map(|b| &b.label);
                if [Some(text), label, alt]
                    .into_iter()
                    .flatten()
                    .any(|texts| !texts.keys().eq(heading.keys()))
                {
                    return Err(refuse(
                        "the texts of a section need the same languages as its heading",
                    ));
                }
            }
        }
        if let Some(image) = self.image() {
            check_i18n("picture description", CODE, &image.alt, 300, false)?;
            if image.decorative && !image.alt.is_empty() {
                return Err(refuse(
                    "a picture that is only decoration has no description",
                ));
            }
        }
        match self {
            Self::Categories {
                layout,
                category_ids,
                ..
            } => {
                let max = match layout {
                    CategoryLayout::Large => MAX_LARGE_CATEGORIES,
                    CategoryLayout::Small => MAX_SMALL_CATEGORIES,
                };
                distinct("categories", category_ids, 0, max)
            }
            Self::Products {
                source: ProductSource::Picked { product_ids },
                ..
            } => distinct("products", product_ids, 1, MAX_PRODUCTS),
            _ => Ok(()),
        }
    }
}

pub(super) async fn validate(tx: &mut TenantTx, sections: &[HomeSection]) -> Result<(), Error> {
    if sections.len() > MAX_SECTIONS {
        return Err(refuse(format!(
            "a home page has at most {MAX_SECTIONS} sections"
        )));
    }
    let mut ids = BTreeSet::new();
    let mut used: BTreeMap<&str, usize> = BTreeMap::new();
    for section in sections {
        if !section.id_allowed() || !ids.insert(&section.id) {
            return Err(refuse(format!(
                "every section needs an id of its own, s- and 1 to 62 of a-z and 0-9: {:?}",
                section.id
            )));
        }
        let (name, most) = section.kind.most();
        let n = used.entry(name).or_default();
        *n += 1;
        if *n > most {
            return Err(refuse(format!("at most {most} {name} on a home page")));
        }
        section.kind.check()?;
    }
    check_references(tx, sections).await?;
    check_for_you(tx, sections).await
}

pub(crate) fn picks_fit(above: &[HomeSection], market: Uuid) -> bool {
    above
        .iter()
        .filter(|s| !matches!(s.kind, HomeSectionKind::Hero(_)) && s.shows_in(market))
        .count()
        >= FOR_YOU_AFTER
}

async fn check_for_you(tx: &mut TenantTx, sections: &[HomeSection]) -> Result<(), Error> {
    let Some(at) = sections
        .iter()
        .position(|s| matches!(s.kind, HomeSectionKind::ForYou {}))
    else {
        return Ok(());
    };
    let markets = sqlx::query_scalar!("SELECT id FROM markets")
        .fetch_all(&mut **tx)
        .await?;
    if markets
        .into_iter()
        .any(|market| sections[at].shows_in(market) && !picks_fit(&sections[..at], market))
    {
        return Err(refuse(format!(
            "for_you needs {FOR_YOU_AFTER} sections between it and the hero in every market that shows it"
        )));
    }
    Ok(())
}

/// What can change between saving a draft and publishing it, or may stay open in a draft.
pub(super) async fn check_ready(tx: &mut TenantTx, sections: &[HomeSection]) -> Result<(), Error> {
    let undescribed = sections.iter().filter(|s| !s.hidden).find(|s| {
        matches!(&s.kind, HomeSectionKind::TextPicture { image: Some(image), .. }
            if image.alt.is_empty() && !image.decorative)
    });
    if let Some(section) = undescribed {
        return Err(invalid(
            "home_picture_undescribed",
            format!(
                "the picture of section {} needs a description or decorative: true",
                section.id
            ),
        ));
    }
    check_for_you(tx, sections).await
}

async fn check_references(tx: &mut TenantTx, sections: &[HomeSection]) -> Result<(), Error> {
    let markets: BTreeSet<Uuid> = sections.iter().flat_map(|s| s.markets.clone()).collect();
    let images: BTreeSet<Uuid> = sections
        .iter()
        .filter_map(|s| s.kind.image().map(|i| i.asset_id))
        .collect();
    let mut categories = BTreeSet::new();
    let mut collections = BTreeSet::new();
    let mut products = BTreeSet::new();
    for section in sections {
        match &section.kind {
            HomeSectionKind::Categories { category_ids, .. } => categories.extend(category_ids),
            HomeSectionKind::Products { source, .. } => match source {
                ProductSource::Category { id } => {
                    categories.insert(*id);
                }
                ProductSource::Collection { id } => {
                    collections.insert(*id);
                }
                ProductSource::Picked { product_ids } => products.extend(product_ids),
                ProductSource::Automatic {} | ProductSource::FirstCategory {} => {}
            },
            _ => {}
        }
    }
    let list = |ids: &BTreeSet<Uuid>| ids.iter().copied().collect::<Vec<_>>();
    let known = sqlx::query!(
        r#"SELECT (SELECT count(*) FROM assets WHERE id = ANY($1) AND status = 'ready') AS "images!",
                  (SELECT count(*) FROM markets WHERE id = ANY($2)) AS "markets!",
                  (SELECT count(*) FROM categories WHERE id = ANY($3)) AS "categories!",
                  (SELECT count(*) FROM collections WHERE id = ANY($4)) AS "collections!",
                  (SELECT count(*) FROM products WHERE id = ANY($5)) AS "products!""#,
        &list(&images),
        &list(&markets),
        &list(&categories),
        &list(&collections),
        &list(&products)
    )
    .fetch_one(&mut **tx)
    .await?;
    let missing = |known: i64, asked: &BTreeSet<Uuid>| usize::try_from(known) != Ok(asked.len());
    if missing(known.images, &images) {
        return Err(invalid(
            "invalid_home_image",
            "the picture must be a processed image of this shop",
        ));
    }
    for (what, known, asked) in [
        ("market", known.markets, &markets),
        ("category", known.categories, &categories),
        ("collection", known.collections, &collections),
        ("product", known.products, &products),
    ] {
        if missing(known, asked) {
            return Err(invalid(
                "unknown_reference",
                format!("a section names a {what} the shop does not have"),
            ));
        }
    }
    Ok(())
}
