//! The fullest home page a shop can publish. Every new theme version is checked with it, because
//! publishing a home page runs no check of its own.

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
use crate::home::HERO_LIMITS;
use crate::home::sections::{
    CategoryLayout, ImageSide, MAX_BUTTON, MAX_HEADING, MAX_LARGE_CATEGORIES, MAX_PARAGRAPHS,
    MAX_PRODUCTS, MAX_SMALL_CATEGORIES, MAX_TEXT, ProductLayout,
};

/// Close to [`super::images::MAX_PICTURE_BYTES`].
const PICTURE: &[u8] = include_bytes!("home_limits.avif");
const PICTURE_WIDTH: u32 = 1280;
const PICTURE_HEIGHT: u32 = 960;

const WORDS: &str = "Příliš žluťoučký kůň úpěl ďábelské ódy, šťastná vôňa zrelých jahôd láka \
                     všetkých zákazníkov a slow shoppers read every single word of it ";
const LINK: &str = "/search";

fn picture_path(tenant: Uuid) -> String {
    format!("media/{tenant}/home-limits.avif")
}

/// The edge serves a shop only files from its own folder, so each shop gets its copy.
pub(crate) async fn store_picture(storage: &Storage, tenant: Uuid) -> Result<(), Error> {
    let attributes = Attributes::from_iter([(Attribute::ContentType, "image/avif")]);
    storage
        .public
        .put_opts(
            &Path::from(picture_path(tenant)),
            PutPayload::from_static(PICTURE),
            PutOptions {
                attributes,
                ..Default::default()
            },
        )
        .await?;
    Ok(())
}

/// A text of a section that the page of every theme has to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SectionText {
    /// The type of the section.
    pub section: String,
    pub text: String,
    /// The text of a button, which has to be a link.
    pub button: bool,
}

/// Counts the texts, so none is a part of another, and the pictures, so each one is loaded.
struct Filler {
    tenant: Uuid,
    texts: usize,
    pictures: usize,
}

impl Filler {
    fn new(tenant: Uuid) -> Self {
        Self {
            tenant,
            texts: 0,
            pictures: 0,
        }
    }

    fn text(&mut self, chars: usize) -> String {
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

    fn picture(&mut self) -> Image {
        self.pictures += 1;
        let src = format!("/{}?{}", picture_path(self.tenant), self.pictures);
        let candidate = format!("{src} {PICTURE_WIDTH}w");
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

    fn button(&mut self, chars: usize) -> Link {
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
        HomeSectionContent::Categories {
            layout,
            title: Some(self.text(MAX_HEADING)),
            tiles: tiles.iter().cycle().take(most).cloned().collect(),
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

    /// Pictures come right after the hero, where they compete with it for the network.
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

pub(super) async fn fill(
    tx: &mut TenantTx,
    ctx: &Context,
    page: &mut HomePage,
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
    page.sections = filler.sections(&products, &tiles, &posts);
    if let Some(HomeSectionContent::Hero(hero)) = page.sections.first().map(|s| &s.content) {
        page.hero = hero.clone();
    }
    page.featured.truncate(MAX_PRODUCTS);
    Ok(())
}

/// The texts of the fullest page that a theme with files for `supported` sections has to show.
pub(crate) fn texts(supported: &[String]) -> Vec<SectionText> {
    let mut found = Vec::new();
    for view in Filler::new(Uuid::nil()).sections(&[], &[], &[]) {
        let (section, texts, button) = match view.content {
            HomeSectionContent::Hero(h) => ("hero", vec![h.title, h.subtitle], Some(h.cta)),
            HomeSectionContent::Categories { title, .. } => {
                ("categories", title.into_iter().collect(), None)
            }
            HomeSectionContent::Products { title, .. } => ("products", vec![title], None),
            HomeSectionContent::ForYou {} => continue,
            HomeSectionContent::Blog { title, .. } => ("blog", vec![title], None),
            HomeSectionContent::TextPicture {
                title,
                mut paragraphs,
                button,
                ..
            } => {
                paragraphs.insert(0, title);
                ("text_picture", paragraphs, button)
            }
        };
        if !supported.iter().any(|s| s == section) {
            continue;
        }
        let of = |text, button| SectionText {
            section: section.to_owned(),
            text,
            button,
        };
        found.extend(texts.into_iter().map(|text| of(text, false)));
        found.extend(button.map(|b| of(b.label, true)));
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
        let texts = texts(&all);
        assert_eq!(texts.len(), 3 + 2 + 3 + 1 + 4 * 6);
        assert_eq!(texts.iter().filter(|t| t.button).count(), 5);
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
