use std::collections::HashMap;
use std::collections::hash_map::Entry;

use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::cards::{self, ProductCard};
use super::content::{self, BlockView, BlogPostSummary};
use super::images::Image;
use super::listing::{self, ListingQuery};
use super::pages::{self, CategoryTile, Hero, HomePage};
use super::{Context, Link, Search, messages};
use crate::catalog::I18n;
use crate::checkout::i18n_text;
use crate::components::show::Records;
use crate::components::{Component, Settings};
use crate::home::HomeSection;
use crate::home::sections::{
    CategoryLayout, HomeSectionKind, ImageSide, MAX_LARGE_CATEGORIES, MAX_PRODUCTS,
    MAX_SMALL_CATEGORIES, ProductLayout, ProductSource, paragraphs, picks_fit,
};
use crate::recommendations::Strategy;

const GRID_PRODUCTS: usize = 5;
pub(super) const BLOG_POSTS: u8 = 6;

/// One section of the home page or a content page, ready to render. Sections without content are left out.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct HomeSectionView {
    /// Unique on the page; stays the same when the section moves.
    pub id: String,
    #[serde(flatten)]
    pub content: HomeSectionContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HomeSectionContent {
    /// Always the first section; the page's only h1.
    Hero(Hero),
    Categories {
        layout: CategoryLayout,
        /// `None` for large cards without a heading of their own.
        title: Option<String>,
        tiles: Vec<CategoryTile>,
        /// Products in the first category; only with large cards.
        product_count: Option<u32>,
    },
    Products {
        layout: ProductLayout,
        title: String,
        products: Vec<ProductCard>,
        /// Where "view all" leads.
        more: Option<Link>,
    },
    /// The place of the personal picks (`/_p/recommendations?context=home`).
    ForYou {},
    Blog {
        title: String,
        posts: Vec<BlogPostSummary>,
        more: Link,
    },
    TextPicture {
        title: String,
        /// Plain text.
        paragraphs: Vec<String>,
        image: Option<Image>,
        image_side: ImageSide,
        button: Option<Link>,
    },
    /// The own text of a content page.
    PageText { blocks: Vec<BlockView> },
    /// Drawn by `src/sections/custom/<component>.astro`.
    Component {
        component: String,
        /// By setting, for this market and language: `ComponentProps` in the theme has its type.
        #[schema(value_type = HashMap<String, serde_json::Value>)]
        settings: Settings,
    },
}

/// Why a section shows nothing. `no_categories`: the shop has no main category, or the chosen ones
/// are gone. `no_products`: nothing to sell in this market now. `collection_closed`: it is gone, has not
/// started or has ended. `picks_too_high`: fewer than two sections stand above the personal picks.
/// `incomplete`: a setting that the component needs is not filled in, or what it names is gone.
/// `no_text`: nobody has written the text of the page yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmptyReason {
    NoCategories,
    NoProducts,
    SoldOut,
    CollectionClosed,
    NoPosts,
    PicksTooHigh,
    Incomplete,
    NoText,
}

pub(super) struct Category {
    pub id: Uuid,
    pub main: bool,
    pub tile: CategoryTile,
}

pub(super) type Filled = Result<HomeSectionContent, EmptyReason>;

struct Offer {
    title: String,
    products: Vec<ProductCard>,
    more: Option<String>,
}

struct Shelf {
    products: Vec<ProductCard>,
    total: u32,
}

pub(super) struct Resolver<'a> {
    pub ctx: &'a Context,
    pub search: Option<Search<'a>>,
    pub categories: &'a [Category],
    components: &'a [Component],
    text: &'a [BlockView],
    shelves: HashMap<Uuid, Shelf>,
    tags: Vec<String>,
}

pub(super) fn page_text(text: &[BlockView]) -> Filled {
    if text.is_empty() {
        return Err(EmptyReason::NoText);
    }
    Ok(HomeSectionContent::PageText {
        blocks: text.to_vec(),
    })
}

pub(super) fn picked_categories(sections: &[HomeSection], components: &[Component]) -> Vec<Uuid> {
    sections
        .iter()
        .flat_map(|s| match &s.kind {
            HomeSectionKind::Categories { category_ids, .. } => category_ids.clone(),
            HomeSectionKind::Products {
                source: ProductSource::Category { id },
                ..
            } => vec![*id],
            kind => kind
                .component(components)
                .map(|(c, settings)| c.named(settings).categories.into_iter().collect())
                .unwrap_or_default(),
        })
        .collect()
}

impl<'a> Resolver<'a> {
    pub fn new(
        ctx: &'a Context,
        search: Option<Search<'a>>,
        categories: &'a [Category],
        components: &'a [Component],
        text: &'a [BlockView],
    ) -> Self {
        Self {
            ctx,
            search,
            categories,
            components,
            text,
            shelves: HashMap::new(),
            tags: Vec::new(),
        }
    }

    pub async fn fill(
        mut self,
        tx: &mut TenantTx,
        page: &mut HomePage,
        sections: &[HomeSection],
    ) -> Result<Vec<(String, EmptyReason)>, Error> {
        let market = self.ctx.market.id;
        let mut gaps = Vec::new();
        let mut views = Vec::new();
        for (i, section) in sections.iter().enumerate() {
            let not_in_theme = matches!(section.kind, HomeSectionKind::Component { .. })
                && section.kind.component(self.components).is_none();
            if !section.shows_in(market) || not_in_theme {
                continue;
            }
            let id = section.id.clone();
            let content = match section.kind {
                HomeSectionKind::ForYou {} if !picks_fit(&sections[..i], market) => {
                    Err(EmptyReason::PicksTooHigh)
                }
                _ => self.content(tx, page, &section.kind).await?,
            };
            match content {
                Ok(content) => views.push(HomeSectionView { id, content }),
                Err(reason) => gaps.push((id, reason)),
            }
        }
        page.sections = views;
        for tag in self.tags {
            if !page.cache.tags.contains(&tag) {
                page.cache.tags.push(tag);
            }
        }
        Ok(gaps)
    }

    fn t(&self, key: &str) -> String {
        messages::text(&self.ctx.locale, key).to_owned()
    }

    fn view_all(&self, href: String) -> Link {
        Link {
            label: self.t("home.view_all"),
            href,
        }
    }

    fn own(&self, texts: Option<&I18n>) -> Option<String> {
        texts.and_then(|texts| i18n_text(self.ctx, texts))
    }

    fn category(&self, id: Uuid) -> Option<&'a Category> {
        self.categories.iter().find(|c| c.id == id)
    }

    async fn content(
        &mut self,
        tx: &mut TenantTx,
        page: &HomePage,
        kind: &HomeSectionKind,
    ) -> Result<Filled, Error> {
        match kind {
            HomeSectionKind::Hero(_) => Ok(Ok(HomeSectionContent::Hero(page.hero.clone()))),
            HomeSectionKind::Categories {
                layout,
                heading,
                category_ids,
            } => {
                self.category_tiles(tx, *layout, self.own(heading.as_ref()), category_ids)
                    .await
            }
            HomeSectionKind::Products {
                layout,
                heading,
                source,
            } => {
                let offer = match self.products(tx, page, *layout, source).await? {
                    Ok(offer) if offer.products.is_empty() => {
                        return Ok(Err(EmptyReason::NoProducts));
                    }
                    Ok(offer) => offer,
                    Err(reason) => return Ok(Err(reason)),
                };
                self.tags
                    .extend(offer.products.iter().map(|p| format!("product:{}", p.id)));
                Ok(Ok(HomeSectionContent::Products {
                    layout: *layout,
                    title: self.own(heading.as_ref()).unwrap_or(offer.title),
                    products: offer.products,
                    more: offer.more.map(|href| self.view_all(href)),
                }))
            }
            HomeSectionKind::ForYou {} => Ok(Ok(HomeSectionContent::ForYou {})),
            HomeSectionKind::PageText { .. } => Ok(page_text(self.text)),
            HomeSectionKind::Blog { heading } => {
                self.tags.push("blog".into());
                let posts = content::newest_posts(tx, self.ctx, BLOG_POSTS.into()).await?;
                if posts.is_empty() {
                    return Ok(Err(EmptyReason::NoPosts));
                }
                Ok(Ok(HomeSectionContent::Blog {
                    title: self
                        .own(heading.as_ref())
                        .unwrap_or_else(|| self.t("home.blog")),
                    posts,
                    more: self.view_all(self.ctx.path("/blog")),
                }))
            }
            HomeSectionKind::Component { component, .. } => {
                let Some((known, settings)) = kind.component(self.components) else {
                    return Ok(Err(EmptyReason::Incomplete));
                };
                let named = known.named(settings);
                let mut records = Records::load(tx, self.ctx, &named).await?;
                for id in named.categories {
                    self.tags.push(format!("category:{id}"));
                    if let Some(category) = self.category(id) {
                        records.categories.insert(id, category.tile.clone());
                    }
                }
                let products = named.products.iter().map(|id| format!("product:{id}"));
                self.tags.extend(products);
                let shown = known.show(self.ctx, settings, &records);
                Ok(shown.map(|settings| HomeSectionContent::Component {
                    component: component.clone(),
                    settings,
                }))
            }
            HomeSectionKind::TextPicture {
                heading,
                text,
                image,
                image_side,
                button,
            } => {
                let image = match image {
                    Some(own) => {
                        let alt = self.own(Some(&own.alt)).unwrap_or_default();
                        pages::asset_image(tx, own.asset_id, &alt).await?
                    }
                    None => None,
                };
                let text = self.own(Some(text)).unwrap_or_default();
                Ok(Ok(HomeSectionContent::TextPicture {
                    title: self.own(Some(heading)).unwrap_or_default(),
                    paragraphs: paragraphs(&text).map(str::to_owned).collect(),
                    image,
                    image_side: *image_side,
                    button: button.as_ref().and_then(|b| {
                        Some(Link {
                            label: self.own(Some(&b.label))?,
                            href: if b.href.starts_with('/') {
                                self.ctx.path(&b.href)
                            } else {
                                b.href.clone()
                            },
                        })
                    }),
                }))
            }
        }
    }

    async fn category_tiles(
        &mut self,
        tx: &mut TenantTx,
        layout: CategoryLayout,
        heading: Option<String>,
        picked: &[Uuid],
    ) -> Result<Filled, Error> {
        let most = match layout {
            CategoryLayout::Large => MAX_LARGE_CATEGORIES,
            CategoryLayout::Small => MAX_SMALL_CATEGORIES,
        };
        let shown: Vec<&Category> = if picked.is_empty() {
            self.categories
                .iter()
                .filter(|c| c.main)
                .take(most)
                .collect()
        } else {
            picked.iter().filter_map(|id| self.category(*id)).collect()
        };
        let Some(first) = shown.first() else {
            return Ok(Err(EmptyReason::NoCategories));
        };
        let (title, product_count) = match layout {
            CategoryLayout::Large => (heading, Some(self.shelf(tx, first.id).await?.total)),
            CategoryLayout::Small => (
                Some(heading.unwrap_or_else(|| self.t("home.shop_by_category"))),
                None,
            ),
        };
        Ok(Ok(HomeSectionContent::Categories {
            layout,
            title,
            tiles: shown.into_iter().map(|c| c.tile.clone()).collect(),
            product_count,
        }))
    }

    async fn products(
        &mut self,
        tx: &mut TenantTx,
        page: &HomePage,
        layout: ProductLayout,
        source: &ProductSource,
    ) -> Result<Result<Offer, EmptyReason>, Error> {
        let most = match layout {
            ProductLayout::Row => MAX_PRODUCTS,
            ProductLayout::Grid => GRID_PRODUCTS,
        };
        let category = match source {
            ProductSource::Automatic {} => {
                let title = page.featured_title.clone().unwrap_or_else(|| {
                    self.t(match page.featured_strategy {
                        Some(Strategy::Bestsellers) => "home.bestsellers",
                        Some(Strategy::Seasonal) => "home.seasonal",
                        Some(Strategy::Newest) => "home.newest",
                        _ => "home.featured",
                    })
                });
                let products = page.featured.iter().take(most).cloned().collect();
                return Ok(Ok(Offer {
                    title,
                    products,
                    more: Some(page.hero.cta.href.clone()),
                }));
            }
            ProductSource::Picked { product_ids } => {
                self.tags
                    .extend(product_ids.iter().map(|id| format!("product:{id}")));
                let products = match sold(tx, self.ctx, product_ids, MAX_PRODUCTS).await? {
                    Ok(products) => products,
                    Err(reason) => return Ok(Err(reason)),
                };
                let title = self.t("home.featured");
                return Ok(Ok(Offer {
                    title,
                    products,
                    more: None,
                }));
            }
            ProductSource::Collection { id } => {
                let Some(row) = sqlx::query!(
                    "SELECT name, title_i18n, product_ids FROM collections
                     WHERE id = $1 AND (starts_at IS NULL OR starts_at <= $2)
                       AND (ends_at IS NULL OR ends_at > $2)",
                    id,
                    self.ctx.now
                )
                .fetch_optional(&mut **tx)
                .await?
                else {
                    return Ok(Err(EmptyReason::CollectionClosed));
                };
                let title = self.ctx.text(&row.title_i18n).unwrap_or(row.name);
                let products = match sold(tx, self.ctx, &row.product_ids, most).await? {
                    Ok(products) => products,
                    Err(reason) => return Ok(Err(reason)),
                };
                return Ok(Ok(Offer {
                    title,
                    products,
                    more: None,
                }));
            }
            ProductSource::FirstCategory {} => self.categories.iter().find(|c| c.main),
            ProductSource::Category { id } => self.category(*id),
        };
        let Some(category) = category else {
            return Ok(Err(EmptyReason::NoCategories));
        };
        let title = messages::format(
            &self.ctx.locale,
            "home.spotlight",
            &[("category", &category.tile.label)],
        );
        let shelf = self.shelf(tx, category.id).await?;
        let products = shelf.products.iter().take(most).cloned().collect();
        Ok(Ok(Offer {
            title,
            products,
            more: Some(category.tile.href.clone()),
        }))
    }

    async fn shelf(&mut self, tx: &mut TenantTx, category: Uuid) -> Result<&Shelf, Error> {
        let slot = match self.shelves.entry(category) {
            Entry::Occupied(known) => return Ok(known.into_mut()),
            Entry::Vacant(slot) => slot,
        };
        let query = ListingQuery {
            category_id: Some(category),
            search: None,
            filters: Default::default(),
            sort: Default::default(),
            page: 1,
            per_page: listing::PER_PAGE,
        };
        let mut found = listing::find(tx, self.ctx, self.search, &query).await?;
        self.tags
            .extend(found.product_ids.iter().map(|id| format!("product:{id}")));
        found.product_ids.truncate(MAX_PRODUCTS);
        let products = cards::cards(tx, self.ctx, &found.product_ids).await?;
        self.tags.push(format!("category:{category}"));
        Ok(slot.insert(Shelf {
            products,
            total: found.total,
        }))
    }
}

async fn sold(
    tx: &mut TenantTx,
    ctx: &Context,
    ids: &[Uuid],
    most: usize,
) -> Result<Result<Vec<ProductCard>, EmptyReason>, Error> {
    let cards = cards::cards(tx, ctx, ids).await?;
    if !cards.is_empty() && !cards.iter().any(|c| c.stock.purchasable()) {
        return Ok(Err(EmptyReason::SoldOut));
    }
    Ok(Ok(cards
        .into_iter()
        .filter(|c| c.stock.purchasable())
        .take(most)
        .collect()))
}
