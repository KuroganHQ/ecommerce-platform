use std::collections::BTreeMap;

use object_store::path::Path;
use object_store::{Attribute, Attributes, PutOptions, PutPayload};
use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::cards::{PriceView, ProductCard, StockState};
use super::content::{self, BlogPostSummary};
use super::home_sections::{BLOG_POSTS, HomeSectionContent, HomeSectionView};
use super::images::Image;
use super::pages::{CategoryTile, Hero, HomePage};
use super::{Context, Link};
use crate::components::Component;
use crate::components::limits::Samples;
use crate::home::HERO_LIMITS;
use crate::home::sections::{
    CategoryLayout, ImageSide, MAX_BUTTON, MAX_HEADING, MAX_LARGE_CATEGORIES, MAX_PARAGRAPHS,
    MAX_PRODUCTS, MAX_SECTIONS, MAX_SMALL_CATEGORIES, MAX_TEXT, ProductLayout,
};
use crate::themes::Shows;

const PICTURE: &[u8] = include_bytes!("home_limits.avif");
const SMALL_PICTURE: &[u8] = include_bytes!("home_limits_small.avif");
const SMALL_PICTURE_WIDTH: u32 = 320;
const PICTURE_WIDTH: u32 = 1280;
const PICTURE_HEIGHT: u32 = 960;

const WORDS: &str = "Příliš žluťoučký kůň úpěl ďábelské ódy, šťastná vôňa zrelých jahôd láka \
                     všetkých zákazníkov a slow shoppers read every single word of it ";
const LINK: &str = "/search";

fn picture_path(tenant: Uuid) -> String {
    format!("media/{tenant}/home-limits.avif")
}

fn small_picture_path(tenant: Uuid) -> String {
    format!("media/{tenant}/home-limits-small.avif")
}

pub(crate) async fn store_picture(storage: &Storage, tenant: Uuid) -> Result<(), Error> {
    let attributes = Attributes::from_iter([(Attribute::ContentType, "image/avif")]);
    for (path, picture) in [
        (picture_path(tenant), PICTURE),
        (small_picture_path(tenant), SMALL_PICTURE),
    ] {
        let options = PutOptions {
            attributes: attributes.clone(),
            ..Default::default()
        };
        let payload = PutPayload::from_static(picture);
        let path = Path::from(path);
        storage.public.put_opts(&path, payload, options).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SectionPart {
    Heading,
    Text,
    Button,
    Links,
}

/// A text of a section that the page of every theme has to show. A button has to be a link; for
/// `links` the text is in the address of a visible one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SectionText {
    /// The type of the section.
    pub section: String,
    pub part: SectionPart,
    pub text: String,
}

pub(crate) struct Filler {
    tenant: Uuid,
    texts: usize,
    pictures: usize,
    small_pictures: bool,
}

impl Filler {
    pub(crate) fn new(tenant: Uuid) -> Self {
        Self {
            tenant,
            texts: 0,
            pictures: 0,
            small_pictures: false,
        }
    }

    pub(crate) fn text(&mut self, chars: usize) -> String {
        self.texts += 1;
        let text: String = format!("{:02} ", self.texts)
            .chars()
            .chain(WORDS.chars().cycle())
            .take(chars)
            .collect();
        match text.strip_suffix(' ') {
            Some(cut) => format!("{cut}."),
            None => text,
        }
    }

    pub(crate) fn picture(&mut self) -> Image {
        self.pictures += 1;
        let src = format!("/{}?{}", picture_path(self.tenant), self.pictures);
        let mut candidate = format!("{src} {PICTURE_WIDTH}w");
        if self.small_pictures {
            let small = small_picture_path(self.tenant);
            candidate = format!(
                "/{small}?{} {SMALL_PICTURE_WIDTH}w, {candidate}",
                self.pictures
            );
        }
        Image {
            alt: String::new(),
            width: PICTURE_WIDTH,
            height: PICTURE_HEIGHT,
            srcset: candidate.clone(),
            srcset_webp: String::new(),
            srcset_fallback: candidate,
            src,
        }
    }

    pub(crate) fn address(&mut self) -> String {
        self.texts += 1;
        format!("{LINK}?limits={}", self.texts)
    }

    pub(crate) fn button(&mut self, chars: usize) -> Link {
        Link {
            label: self.text(chars),
            href: LINK.into(),
        }
    }

    fn hero(&mut self) -> HomeSectionContent {
        HomeSectionContent::Hero(Hero {
            title: self.text(HERO_LIMITS.title),
            subtitle: self.text(HERO_LIMITS.subtitle),
            image: Some(self.picture()),
            cta: self.button(HERO_LIMITS.cta),
        })
    }

    fn text_picture(&mut self, image_side: ImageSide) -> HomeSectionContent {
        let chars = MAX_TEXT - (MAX_PARAGRAPHS - 1);
        HomeSectionContent::TextPicture {
            title: self.text(MAX_HEADING),
            paragraphs: (0..MAX_PARAGRAPHS)
                .map(|i| self.text((chars + i) / MAX_PARAGRAPHS))
                .collect(),
            image: Some(self.picture()),
            image_side,
            button: Some(self.button(MAX_BUTTON)),
        }
    }

    fn categories(&mut self, layout: CategoryLayout, tiles: &[CategoryTile]) -> HomeSectionContent {
        let most = match layout {
            CategoryLayout::Large => MAX_LARGE_CATEGORIES,
            CategoryLayout::Small => MAX_SMALL_CATEGORIES,
        };
        let title = self.text(MAX_HEADING);
        let own_links = format!("?limits={}", self.texts);
        HomeSectionContent::Categories {
            layout,
            title: Some(title),
            tiles: tiles
                .iter()
                .cycle()
                .take(most)
                .map(|tile| CategoryTile {
                    href: format!("{}{own_links}", tile.href),
                    ..tile.clone()
                })
                .collect(),
            product_count: Some(1_234),
        }
    }

    fn products(
        &mut self,
        layout: ProductLayout,
        cards: impl Iterator<Item = ProductCard>,
    ) -> HomeSectionContent {
        HomeSectionContent::Products {
            layout,
            title: self.text(MAX_HEADING),
            products: cards.take(MAX_PRODUCTS).collect(),
            more: Some(view_all()),
        }
    }

    fn sections(
        &mut self,
        products: &[ProductCard],
        tiles: &[CategoryTile],
        posts: &[BlogPostSummary],
    ) -> Vec<HomeSectionView> {
        let mut cards = products.iter().cloned().cycle();
        [
            self.hero(),
            self.text_picture(ImageSide::Right),
            self.text_picture(ImageSide::Left),
            self.text_picture(ImageSide::Right),
            self.text_picture(ImageSide::Left),
            self.categories(CategoryLayout::Large, tiles),
            HomeSectionContent::ForYou {},
            self.products(ProductLayout::Row, cards.by_ref()),
            self.categories(CategoryLayout::Small, tiles),
            self.products(ProductLayout::Grid, cards.by_ref()),
            self.products(ProductLayout::Row, cards.by_ref()),
            HomeSectionContent::Blog {
                title: self.text(MAX_HEADING),
                posts: posts
                    .iter()
                    .cycle()
                    .take(BLOG_POSTS.into())
                    .cloned()
                    .collect(),
                more: view_all(),
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, content)| HomeSectionView {
            id: if i == 0 {
                "hero".into()
            } else {
                format!("s-{i}")
            },
            content,
        })
        .collect()
    }
}

fn view_all() -> Link {
    Link {
        label: "→".into(),
        href: LINK.into(),
    }
}

pub(super) enum Limits<'a> {
    Sections,
    Components { all: &'a [Component], page: u8 },
}

pub(crate) const COMPONENTS_ON_A_PAGE: usize = MAX_SECTIONS - 1;

fn components_page(
    tenant: Uuid,
    components: &[Component],
    samples: &Samples<'_>,
) -> (Vec<HomeSectionView>, Vec<ComponentTexts>) {
    let mut filler = Filler {
        texts: 1000,
        small_pictures: true,
        ..Filler::new(tenant)
    };
    let mut views = vec![HomeSectionView {
        id: "hero".into(),
        content: filler.hero(),
    }];
    let mut texts = Vec::new();
    for component in components {
        let filled = component.at_limits(&mut filler, samples);
        views.push(HomeSectionView {
            id: format!("s-{}", views.len()),
            content: HomeSectionContent::Component {
                component: component.key.clone(),
                settings: filled.settings,
            },
        });
        texts.push(ComponentTexts {
            component: component.key.clone(),
            texts: filled.texts,
            buttons: filled.buttons,
        });
    }
    (views, texts)
}

/// What the page has to contain when it shows a component with everything set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ComponentTexts {
    pub component: String,
    /// The start of a text, a name or a description of a picture, or an address, by the place of its
    /// setting.
    pub texts: BTreeMap<String, String>,
    /// The start of the label of each button; it has to be on a link.
    pub buttons: BTreeMap<String, String>,
}

pub(crate) fn component_texts(theme: &Shows) -> Vec<Vec<ComponentTexts>> {
    let samples = Samples {
        products: &[],
        tiles: &[],
    };
    theme
        .components
        .chunks(COMPONENTS_ON_A_PAGE)
        .map(|page| components_page(Uuid::nil(), page, &samples).1)
        .collect()
}

pub(super) async fn fill(
    tx: &mut TenantTx,
    ctx: &Context,
    page: &mut HomePage,
    limits: Limits<'_>,
) -> Result<(), Error> {
    let mut filler = Filler::new(ctx.tenant_id);
    let mut products = page.featured.clone();
    if products.is_empty() {
        products.push(ProductCard {
            id: Uuid::nil(),
            slug: "x".into(),
            name: WORDS.trim().into(),
            brand: None,
            images: vec![filler.picture()],
            swatches: Vec::new(),
            price: PriceView {
                price: ctx.money(123_400),
                reference_price: None,
                discount_percent: None,
                unit_price: None,
            },
            price_varies: false,
            stock: StockState::InStock,
            badges: Vec::new(),
        });
    }
    let mut tiles = page.categories.clone();
    if tiles.is_empty() {
        tiles.push(CategoryTile {
            label: WORDS.trim().into(),
            href: LINK.into(),
            image: Some(filler.picture()),
        });
    }
    let mut posts = content::newest_posts(tx, ctx, BLOG_POSTS.into()).await?;
    if posts.is_empty() {
        posts.push(BlogPostSummary {
            title: WORDS.trim().into(),
            href: LINK.into(),
            excerpt: WORDS.trim().into(),
            published_at: ctx.now,
            image: Some(filler.picture()),
        });
    }
    page.sections = match limits {
        Limits::Sections => filler.sections(&products, &tiles, &posts),
        Limits::Components { all, page } => {
            let samples = Samples {
                products: &products,
                tiles: &tiles,
            };
            let mut pages = all.chunks(COMPONENTS_ON_A_PAGE);
            let shown = pages.nth(page.into()).unwrap_or_default();
            components_page(ctx.tenant_id, shown, &samples).0
        }
    };
    if let Some(HomeSectionContent::Hero(hero)) = page.sections.first().map(|s| &s.content) {
        page.hero = hero.clone();
    }
    page.featured.truncate(MAX_PRODUCTS);
    Ok(())
}

pub(crate) fn required_texts(supported: &[String]) -> Vec<SectionText> {
    use SectionPart::{Button, Heading, Links, Text};
    let tile = CategoryTile {
        label: String::new(),
        href: String::new(),
        image: None,
    };
    let mut found = Vec::new();
    for view in Filler::new(Uuid::nil()).sections(&[], &[tile], &[]) {
        let (section, texts) = match view.content {
            HomeSectionContent::Hero(h) => (
                "hero",
                vec![
                    (Heading, h.title),
                    (Text, h.subtitle),
                    (Button, h.cta.label),
                ],
            ),
            HomeSectionContent::Categories { title, tiles, .. } => (
                "categories",
                title
                    .into_iter()
                    .map(|title| (Heading, title))
                    .chain(tiles.into_iter().take(1).map(|tile| (Links, tile.href)))
                    .collect(),
            ),
            HomeSectionContent::Products { title, .. } => ("products", vec![(Heading, title)]),
            HomeSectionContent::ForYou {}
            | HomeSectionContent::Component { .. }
            | HomeSectionContent::PageText { .. } => continue,
            HomeSectionContent::Blog { title, .. } => ("blog", vec![(Heading, title)]),
            HomeSectionContent::TextPicture {
                title,
                paragraphs,
                button,
                ..
            } => (
                "text_picture",
                std::iter::once((Heading, title))
                    .chain(paragraphs.into_iter().map(|p| (Text, p)))
                    .chain(button.map(|b| (Button, b.label)))
                    .collect(),
            ),
        };
        if supported.iter().any(|s| s == section) {
            found.extend(texts.into_iter().map(|(part, text)| SectionText {
                section: section.to_owned(),
                part,
                text,
            }));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storefront::images::MAX_PICTURE_BYTES;

    #[test]
    fn the_picture_is_close_to_the_heaviest_one_a_shop_serves() {
        let bytes = u64::try_from(PICTURE.len()).unwrap();
        assert!(
            bytes <= MAX_PICTURE_BYTES && bytes * 20 >= MAX_PICTURE_BYTES * 19,
            "{bytes}"
        );
    }

    #[test]
    fn a_lost_text_cannot_hide_behind_another() {
        let all = ["hero", "categories", "products", "blog", "text_picture"].map(str::to_owned);
        let texts = required_texts(&all);
        assert_eq!(texts.len(), 3 + 2 * 2 + 3 + 1 + 4 * 6);
        let buttons = texts.iter().filter(|t| t.part == SectionPart::Button);
        assert_eq!(buttons.count(), 5);
        for (i, a) in texts.iter().enumerate() {
            for (j, b) in texts.iter().enumerate() {
                assert!(
                    i == j || !a.text.contains(&b.text),
                    "{} in {}",
                    b.text,
                    a.text
                );
            }
        }
    }
}
