use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;
use std::slice::from_ref;

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{CODE, HomeHero, HomeImage};
use crate::catalog::{I18n, check_i18n, check_text};
use crate::components::{self, Component, Settings};
use crate::content::Block;
use crate::content::blocks::{self, href_ok};
use crate::markets::{invalid, is_locale};
use crate::themes;

pub(crate) const MAX_SECTIONS: usize = 12;
pub(crate) const MAX_HEADING: usize = 60;
pub(crate) const MAX_LARGE_CATEGORIES: usize = 3;
pub(crate) const MAX_SMALL_CATEGORIES: usize = 12;
pub(crate) const MAX_PRODUCTS: usize = 8;
pub(crate) const MAX_TEXT: usize = 600;
pub(crate) const MAX_PARAGRAPHS: usize = 4;
pub(crate) const MAX_BUTTON: usize = 30;
const FOR_YOU_AFTER: usize = 2;

/// One section of the home page or of a content page. A hero is always the first one.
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
    /// A section that the theme brings itself.
    Component {
        /// The key of the component.
        component: String,
        /// The values by setting, checked against the component of the live theme. Values it does
        /// not know are kept, but not shown. A picture has the fields of `HomeImage`, a button
        /// those of `HomeButton`, a list holds an object of values per item.
        #[serde(default)]
        #[schema(value_type = std::collections::HashMap<String, serde_json::Value>)]
        settings: Settings,
    },
    /// The text of a content page. At most 1 section, and none on the home page.
    PageText {
        /// By language.
        #[serde(default)]
        #[schema(value_type = BTreeMap<String, Vec<Block>>)]
        blocks: PageBlocks,
    },
}

pub type PageBlocks = BTreeMap<String, Vec<Block>>;

/// The page that a list of sections is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Home,
    ContentPage,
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
    pub(crate) fn new(id: &str, kind: HomeSectionKind) -> Self {
        Self {
            id: id.into(),
            hidden: false,
            markets: Vec::new(),
            kind,
        }
    }

    pub(crate) fn hero(hero: HomeHero) -> Self {
        Self::new("hero", HomeSectionKind::Hero(hero))
    }

    pub(crate) fn page_text(blocks: PageBlocks) -> Self {
        Self::new("page-text", HomeSectionKind::PageText { blocks })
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
            .chain([
                &Self::hero(HomeHero::default()),
                &Self::page_text(PageBlocks::new()),
            ])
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

pub(super) fn standard_with(own: Vec<HomeSection>) -> Vec<HomeSection> {
    let mut sections = standard().to_vec();
    let after = sections.iter().position(|s| s.id == "featured");
    let after = after.map_or(sections.len(), |at| at + 1);
    sections.splice(after..after, own);
    sections
}

fn refuse(detail: impl Into<String>) -> Error {
    invalid(CODE, detail)
}

pub(super) fn check_texts(
    field: &str,
    name: &'static str,
    texts: &I18n,
    max: usize,
) -> Result<(), Error> {
    for (locale, text) in texts {
        check_text(name, CODE, text, 1, max).map_err(|e| e.in_field(locale).in_field(field))?;
    }
    check_i18n(name, CODE, texts, max, true).map_err(|e| e.in_field(field))
}

fn check_heading(heading: &I18n) -> Result<(), Error> {
    check_texts("heading", "section heading", heading, MAX_HEADING)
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
    pub(crate) fn name(&self) -> &'static str {
        self.most().0
    }

    fn most(&self) -> (&'static str, usize) {
        match self {
            Self::Hero(_) => ("hero", 1),
            Self::Categories { .. } => ("categories", 2),
            Self::Products { .. } => ("products", 3),
            Self::ForYou {} => ("for_you", 1),
            Self::Blog { .. } => ("blog", 1),
            Self::TextPicture { .. } => ("text_picture", 4),
            Self::Component { .. } => ("component", MAX_SECTIONS),
            Self::PageText { .. } => ("page_text", 1),
        }
    }

    fn image(&self) -> Option<&HomeImage> {
        match self {
            Self::Hero(HomeHero { image, .. }) | Self::TextPicture { image, .. } => image.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn component<'a>(
        &'a self,
        known: &'a [Component],
    ) -> Option<(&'a Component, &'a Settings)> {
        let Self::Component {
            component,
            settings,
        } = self
        else {
            return None;
        };
        Some((known.iter().find(|c| c.key == *component)?, settings))
    }

    pub(super) fn texts(&self, components: &[Component]) -> Vec<I18n> {
        if let Some((component, settings)) = self.component(components) {
            return component.texts(settings);
        }
        let texts = match self {
            Self::Hero(hero) => vec![
                hero.title.as_ref(),
                hero.subtitle.as_ref(),
                hero.cta.as_ref(),
            ],
            Self::Categories { heading, .. }
            | Self::Products { heading, .. }
            | Self::Blog { heading } => vec![heading.as_ref()],
            Self::ForYou {} | Self::Component { .. } => Vec::new(),
            Self::TextPicture { heading, .. } => vec![Some(heading)],
            Self::PageText { blocks } => {
                let written = blocks.iter().filter(|(_, blocks)| !blocks.is_empty());
                let written: I18n = written.map(|(l, _)| (l.clone(), String::new())).collect();
                return if written.is_empty() {
                    Vec::new()
                } else {
                    vec![written]
                };
            }
        };
        let alt = self.image().map(|i| &i.alt).filter(|alt| !alt.is_empty());
        texts.into_iter().flatten().chain(alt).cloned().collect()
    }

    /// Drops the texts of a page template in languages that the shop does not have.
    pub(crate) fn keep_languages(&mut self, shop: &BTreeSet<&String>) {
        let keep = |texts: &mut I18n| texts.retain(|l, _| shop.contains(l));
        match self {
            Self::Hero(hero) => [&mut hero.title, &mut hero.subtitle, &mut hero.cta]
                .into_iter()
                .flatten()
                .for_each(keep),
            Self::TextPicture { heading, text, .. } => [heading, text].into_iter().for_each(keep),
            Self::PageText { blocks } => blocks.retain(|l, _| shop.contains(l)),
            _ => {}
        }
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        match self {
            Self::Hero(hero) => hero.check_texts()?,
            Self::Categories { heading, .. }
            | Self::Products { heading, .. }
            | Self::Blog { heading } => {
                if let Some(heading) = heading {
                    check_heading(heading)?;
                }
            }
            Self::ForYou {} => {}
            Self::PageText { blocks } => {
                normalized(blocks)?;
            }
            Self::Component { component, .. } => {
                if !components::is_key(component) {
                    return Err(refuse("a component is named like its file in the theme")
                        .in_field("component"));
                }
            }
            Self::TextPicture {
                heading,
                text,
                image,
                button,
                ..
            } => {
                check_heading(heading)?;
                check_texts("text", "section text", text, MAX_TEXT)?;
                if let Some((locale, _)) = text
                    .iter()
                    .find(|(_, t)| paragraphs(t).count() > MAX_PARAGRAPHS)
                {
                    return Err(refuse(format!(
                        "a section text has at most {MAX_PARAGRAPHS} paragraphs"
                    ))
                    .in_field(locale)
                    .in_field("text"));
                }
                if let Some(button) = button {
                    check_texts("label", "section button", &button.label, MAX_BUTTON)?;
                    if !href_ok(&button.href) {
                        return Err(refuse(
                            "a button leads to a shop path (/...) or an https:, mailto: or tel: URL",
                        )
                        .in_field("href"));
                    }
                }
                let alt = image.as_ref().map(|i| &i.alt).filter(|alt| !alt.is_empty());
                let texts = [
                    ("heading", Some(heading)),
                    ("text", Some(text)),
                    ("alt", alt),
                    ("label", button.as_ref().map(|b| &b.label)),
                ];
                let texts = texts.iter().filter_map(|(field, t)| Some((field, (*t)?)));
                let locales: BTreeSet<_> = texts.clone().flat_map(|(_, t)| t.keys()).collect();
                for locale in locales {
                    if let Some((field, _)) = texts.clone().find(|(_, t)| !t.contains_key(locale)) {
                        return Err(refuse("the texts of a section need the same languages")
                            .in_field(locale)
                            .in_field(field));
                    }
                }
            }
        }
        if let Some(image) = self.image() {
            image.check()?;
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
                distinct("categories", category_ids, 0, max).map_err(|e| e.in_field("category_ids"))
            }
            Self::Products {
                source: ProductSource::Picked { product_ids },
                ..
            } => distinct("products", product_ids, 1, MAX_PRODUCTS)
                .map_err(|e| e.in_field("product_ids")),
            _ => Ok(()),
        }
    }
}

pub(super) fn normalized(blocks: &PageBlocks) -> Result<PageBlocks, Error> {
    let by_language = blocks.iter().map(|(locale, blocks)| {
        if !is_locale(locale) {
            return Err(refuse(format!("not a language: {locale:?}")).in_field("blocks"));
        }
        if blocks.len() > blocks::MAX_BLOCKS {
            let most = blocks::MAX_BLOCKS;
            let error = refuse(format!("at most {most} blocks"));
            return Err(error.in_field(locale).in_field("blocks"));
        }
        let blocks = blocks.iter().enumerate().map(|(i, block)| {
            let place = |e: Error| e.in_field(locale).in_field(&format!("blocks.{i}"));
            block.normalized().map_err(place)
        });
        Ok((locale.clone(), blocks.collect::<Result<_, Error>>()?))
    });
    by_language.collect()
}

pub(super) async fn validate(
    tx: &mut TenantTx,
    page: Place,
    sections: &[HomeSection],
) -> Result<(), Error> {
    if sections.len() > MAX_SECTIONS {
        return Err(refuse(format!(
            "a page has at most {MAX_SECTIONS} sections"
        )));
    }
    let theme = themes::shows(tx, themes::Version::Live).await?;
    let mut ids = BTreeSet::new();
    let mut used: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, section) in sections.iter().enumerate() {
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
            return Err(refuse(format!("at most {most} {name} on a page")).in_field(&section.id));
        }
        match section.kind {
            HomeSectionKind::Hero(_) if i > 0 || section.id != "hero" => {
                return Err(
                    refuse("the hero is the first section, with the id hero").in_field(&section.id)
                );
            }
            HomeSectionKind::PageText { .. } if page == Place::Home => {
                return Err(refuse("the home page has no text of its own").in_field(&section.id));
            }
            _ => {}
        }
        section.kind.check().map_err(|e| e.in_field(&section.id))?;
        if let Some((component, settings)) = section.kind.component(&theme.components) {
            let checked = component.check_given(settings);
            checked.map_err(|e| e.in_field(&section.id))?;
        }
    }
    check_references(tx, sections, &theme.components).await?;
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
        ))
        .in_field(&sections[at].id));
    }
    Ok(())
}

pub(super) async fn check_publishable(
    tx: &mut TenantTx,
    sections: &[HomeSection],
) -> Result<(), Error> {
    let theme = themes::shows(tx, themes::Version::Live).await?;
    let undescribed = sections.iter().filter(|s| !s.hidden).find_map(|s| {
        let place = match &s.kind {
            HomeSectionKind::TextPicture {
                image: Some(image), ..
            } => (image.alt.is_empty() && !image.decorative).then(|| "alt".to_owned()),
            kind => {
                let (component, settings) = kind.component(&theme.components)?;
                Some(format!("{}.alt", component.undescribed(settings)?))
            }
        };
        Some((s, place?))
    });
    if let Some((section, place)) = undescribed {
        return Err(invalid(
            "home_picture_undescribed",
            format!(
                "the picture of section {} needs a description or decorative: true",
                section.id
            ),
        )
        .in_field(&place)
        .in_field(&section.id));
    }
    check_for_you(tx, sections).await
}

fn unknown_image() -> Error {
    invalid(
        "invalid_home_image",
        "the picture must be a processed image of this shop",
    )
}

fn unknown(what: &str) -> Error {
    invalid(
        "unknown_reference",
        format!("a section names a {what} the shop does not have"),
    )
}

async fn check_references(
    tx: &mut TenantTx,
    sections: &[HomeSection],
    components: &[Component],
) -> Result<(), Error> {
    let markets: BTreeSet<Uuid> = sections.iter().flat_map(|s| s.markets.clone()).collect();
    let mut images: BTreeSet<Uuid> = sections
        .iter()
        .filter_map(|s| s.kind.image().map(|i| i.asset_id))
        .collect();
    let mut categories = BTreeSet::new();
    let mut collections = BTreeSet::new();
    let mut products = BTreeSet::new();
    for section in sections {
        if let Some((component, settings)) = section.kind.component(components) {
            let named = component.named(settings);
            images.extend(named.images);
            categories.extend(named.categories);
            products.extend(named.products);
        }
        match &section.kind {
            HomeSectionKind::PageText { blocks } => {
                for (assets, shown) in blocks.values().map(|b| blocks::references(b)) {
                    images.extend(assets);
                    products.extend(shown);
                }
            }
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
        r#"SELECT ARRAY(SELECT id FROM assets WHERE id = ANY($1) AND status = 'ready') AS "images!",
                  ARRAY(SELECT id FROM markets WHERE id = ANY($2)) AS "markets!",
                  ARRAY(SELECT id FROM categories WHERE id = ANY($3)) AS "categories!",
                  ARRAY(SELECT id FROM collections WHERE id = ANY($4)) AS "collections!",
                  ARRAY(SELECT id FROM products WHERE id = ANY($5)) AS "products!""#,
        &list(&images),
        &list(&markets),
        &list(&categories),
        &list(&collections),
        &list(&products)
    )
    .fetch_one(&mut **tx)
    .await?;
    for section in sections {
        if let Some((component, settings)) = section.kind.component(components) {
            let place = |id: Option<&Uuid>| component.place_of(settings, *id?);
            let named = component.named(settings);
            let lost = |ids: &BTreeSet<Uuid>, known: &[Uuid]| {
                place(ids.iter().find(|id| !known.contains(id)))
            };
            if let Some(at) = lost(&named.images, &known.images) {
                return Err(unknown_image().in_field(&at).in_field(&section.id));
            }
            let gone = lost(&named.categories, &known.categories)
                .or_else(|| lost(&named.products, &known.products));
            if let Some(at) = gone {
                return Err(unknown("record").in_field(&at).in_field(&section.id));
            }
        }
        if let HomeSectionKind::PageText { blocks } = &section.kind {
            for (locale, blocks) in blocks {
                for (i, block) in blocks.iter().enumerate() {
                    let (assets, shown) = blocks::references(from_ref(block));
                    let error = if assets.iter().any(|id| !known.images.contains(id)) {
                        unknown_image()
                    } else if shown.iter().any(|id| !known.products.contains(id)) {
                        unknown("product")
                    } else {
                        continue;
                    };
                    let place = format!("blocks.{i}");
                    return Err(error
                        .in_field(locale)
                        .in_field(&place)
                        .in_field(&section.id));
                }
            }
        }
        let image = section.kind.image().map(|i| &i.asset_id);
        if image.is_some_and(|id| !known.images.contains(id)) {
            return Err(unknown_image().in_field("image").in_field(&section.id));
        }
        let named: (_, _, &[Uuid], _) = match &section.kind {
            HomeSectionKind::Categories { category_ids, .. } => {
                ("category_ids", "category", category_ids, &known.categories)
            }
            HomeSectionKind::Products { source, .. } => match source {
                ProductSource::Category { id } => {
                    ("source", "category", from_ref(id), &known.categories)
                }
                ProductSource::Collection { id } => {
                    ("source", "collection", from_ref(id), &known.collections)
                }
                ProductSource::Picked { product_ids } => {
                    ("product_ids", "product", product_ids, &known.products)
                }
                ProductSource::Automatic {} | ProductSource::FirstCategory {} => {
                    ("source", "product", &[], &known.products)
                }
            },
            _ => ("source", "product", &[], &known.products),
        };
        for (field, what, ids, known) in [
            ("markets", "market", &section.markets[..], &known.markets),
            named,
        ] {
            if ids.iter().any(|id| !known.contains(id)) {
                return Err(unknown(what).in_field(field).in_field(&section.id));
            }
        }
    }
    Ok(())
}
