//! Pages, menus, coupons, reviews and the old shop's own redirects.

use std::collections::HashSet;

use chrono::Utc;
use platform::Error;
use platform::db::TenantTx;
use serde_json::json;
use uuid::Uuid;

use super::{Done, Mapped, Outcome, Wanted, Writer, cut, cut_opt, exists};
use crate::content::menus::{self, MenuEntry, MenuInput, MenuLink};
use crate::content::{self, Block, PageInput, PageKind, PageStatus, PageTranslation};
use crate::feeds::slugify;
use crate::money::Currency;
use crate::moving::decimal::Decimal;
use crate::moving::html::{OldUrl, words};
use crate::moving::record::{
    self, Benefit, Coupon, Data, Menu, MenuItem, Page, Place, Record, Redirect, Review, Target,
};
use crate::moving::report::PartReport;
use crate::pricing::cart::CouponDiscount;
use crate::promotions::coupons::{self, CouponInput};

impl Writer {
    pub(super) async fn look_at_content(
        &self,
        tx: &mut TenantTx,
        fresh: &[&Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        for record in fresh {
            let out = match &record.data {
                Data::Coupon(c) => match coupons::find_by_code(tx, &c.code).await? {
                    Some(_) => Outcome::of(Done::Adopted),
                    None if coupon_input(c).is_none_or(|i| i.validate().is_err()) => {
                        Outcome::left_out("coupon_rule_unknown", c.code.as_str())
                    }
                    None => Outcome::of(Done::Created),
                },
                Data::Menu(m) => {
                    let handle = handle(m.place);
                    if menus::entries(tx, handle)
                        .await?
                        .is_some_and(|e| !e.is_empty())
                    {
                        Outcome::left_out("menu_kept", handle)
                    } else {
                        Outcome::of(Done::Created)
                    }
                }
                Data::Review(_) => {
                    let mut out = Outcome::of(Done::Created);
                    out.note("reviews_wait", "");
                    out
                }
                _ => Outcome::of(Done::Created),
            };
            out.add_to(part);
        }
        Ok(())
    }

    async fn free_page_slug(
        &self,
        tx: &mut TenantTx,
        locale: &str,
        base: &str,
    ) -> Result<String, Error> {
        let base = if base.is_empty() { "stranka" } else { base };
        let taken: HashSet<String> = sqlx::query_scalar!(
            "SELECT slug FROM page_translations WHERE locale = $1 AND starts_with(slug, $2)",
            locale,
            base
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect();
        Ok(std::iter::once(base.to_owned())
            .chain((2..10_000).map(|n| format!("{base}-{n}")))
            .find(|s| !taken.contains(s))
            .unwrap_or_else(|| format!("{base}-{}", crate::id::new_id().simple())))
    }

    pub(super) async fn page(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        p: &Page,
    ) -> Result<Outcome, Error> {
        let title = super::name(record);
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "page", &record.id).await?
        {
            return Ok(if exists(tx, "page", id).await? {
                Outcome::of(Done::Same)
            } else {
                Outcome::left_out("deleted_here", title)
            });
        }
        let kind = match p.kind {
            record::PageKind::Page => PageKind::Page,
            record::PageKind::BlogPost => PageKind::BlogPost,
        };
        let texts = self.texts(&p.texts, &title);
        let Some((main, _, _)) = texts.first() else {
            return Ok(Outcome::left_out("row_incomplete", title));
        };
        let wanted = slugify(main.slug.as_deref().unwrap_or(&title), 200);
        let here = sqlx::query_scalar!(
            "SELECT p.id FROM pages p JOIN page_translations t ON t.page_id = p.id
             WHERE t.locale = $1 AND t.slug = $2 AND p.kind = $3",
            main.locale,
            wanted,
            kind.as_str()
        )
        .fetch_optional(&mut **tx)
        .await?;
        let mut out = Outcome::of(Done::Created);
        let (id, slug) = match here {
            Some(id) => {
                out.done = Done::Adopted;
                (id, wanted)
            }
            None => {
                let mut translations = Vec::new();
                let mut inside = Vec::new();
                for (text, title, html) in &texts {
                    let wanted = slugify(text.slug.as_deref().unwrap_or(title), 200);
                    let slug = self.free_page_slug(tx, &text.locale, &wanted).await?;
                    if html.cut {
                        out.note("text_shortened", title.as_str());
                    }
                    inside.push((text.locale.clone(), html.pictures.clone()));
                    let has_text = !html.html.trim().is_empty();
                    translations.push(PageTranslation {
                        locale: text.locale.clone(),
                        title: cut(title, 200),
                        slug,
                        excerpt: cut(&text.brief.as_deref().map(words).unwrap_or_default(), 500),
                        blocks: has_text
                            .then(|| Block::RichText {
                                html: html.html.clone(),
                            })
                            .into_iter()
                            .collect(),
                        seo_title: cut_opt(text.seo_title.as_ref(), 200),
                        seo_description: cut_opt(text.seo_description.as_ref(), 500),
                    });
                }
                let input = PageInput {
                    kind,
                    legal_type: None,
                    status: if p.published_at.is_some() {
                        PageStatus::Published
                    } else {
                        PageStatus::Draft
                    },
                    published_at: p.published_at,
                    image_asset_id: None,
                    translations,
                    still_covers_experiments: false,
                };
                let made = content::create(tx, &self.actor, &input).await?;
                let entity = ("page", made.id);
                out.pictures += self.pictures_in_texts(tx, entity, &inside).await?;
                if let Some(image) = &p.image {
                    let cover = Wanted {
                        place: "cover",
                        url: &image.url,
                        ..Wanted::default()
                    };
                    out.pictures += self.remember_picture(tx, entity, cover).await?;
                }
                let slug = made.translations.into_iter().next().map(|t| t.slug);
                (made.id, slug.unwrap_or_default())
            }
        };
        self.map(tx, "page", &record.id, Some(id), &json!({}))
            .await?;
        self.redirects(tx, &record.old_urls, &kind.path(&slug), &mut out)
            .await?;
        Ok(out)
    }

    async fn menu_entry(
        &self,
        tx: &mut TenantTx,
        item: &MenuItem,
        below: bool,
        out: &mut Outcome,
    ) -> Result<Option<MenuEntry>, Error> {
        let label = item.labels.values().next().cloned().unwrap_or_default();
        let link = match &item.target {
            Target::Home => Some(MenuLink::Url { url: "/".into() }),
            Target::Product(id) => {
                let id = self.target(tx, "product", id).await?;
                id.map(|id| MenuLink::Product { id })
            }
            Target::Category(id) => {
                let id = self.target(tx, "category", id).await?;
                id.map(|id| MenuLink::Category { id })
            }
            Target::Page(id) => {
                let id = self.target(tx, "page", id).await?;
                id.map(|id| MenuLink::Page { id })
            }
            Target::Url(url) => Some(MenuLink::Url {
                url: match self.old.old_url(url) {
                    // The redirect of the moved page answers it.
                    OldUrl::Path(path) => path,
                    OldUrl::Query(at) => at,
                    OldUrl::Foreign => url.clone(),
                },
            }),
        };
        let mut children = Vec::new();
        for child in &item.children {
            if below {
                out.note("menu_too_deep", label.as_str());
                break;
            }
            children.extend(Box::pin(self.menu_entry(tx, child, true, out)).await?);
        }
        let Some(link) = link else {
            out.note("menu_target_missing", label);
            return Ok(None);
        };
        let entry = MenuEntry {
            label_i18n: item
                .labels
                .iter()
                .filter(|(locale, words)| {
                    crate::markets::is_locale(locale) && !words.trim().is_empty()
                })
                .map(|(locale, words)| (locale.clone(), cut(words, 100)))
                .collect(),
            link,
            children,
        };
        let alone = MenuInput {
            items: vec![MenuEntry {
                children: Vec::new(),
                ..entry.clone()
            }],
        };
        if alone.validate().is_err() {
            out.note("menu_target_missing", label);
            return Ok(None);
        }
        Ok(Some(entry))
    }

    pub(super) async fn menu(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        m: &Menu,
    ) -> Result<Outcome, Error> {
        let handle = handle(m.place);
        if self.mapped(tx, "menu", &record.id).await?.is_some() {
            return Ok(Outcome::of(Done::Same));
        }
        if menus::entries(tx, handle)
            .await?
            .is_some_and(|e| !e.is_empty())
        {
            return Ok(Outcome::left_out("menu_kept", handle));
        }
        let mut out = Outcome::of(Done::Created);
        let mut items = Vec::new();
        for item in m.items.iter().take(menus::MAX_ENTRIES) {
            items.extend(self.menu_entry(tx, item, false, &mut out).await?);
        }
        if items.is_empty() {
            out.done = Done::LeftOut;
            return Ok(out);
        }
        let saved = menus::put(tx, &self.actor, handle, &MenuInput { items }).await?;
        self.map(tx, "menu", &record.id, Some(saved.id), &json!({}))
            .await?;
        Ok(out)
    }

    pub(super) async fn coupon(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        c: &Coupon,
    ) -> Result<Outcome, Error> {
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "coupon", &record.id).await?
        {
            return Ok(if exists(tx, "coupon", id).await? {
                Outcome::of(Done::Same)
            } else {
                Outcome::left_out("deleted_here", c.code.as_str())
            });
        }
        let (id, done) = match coupons::find_by_code(tx, &c.code).await? {
            Some(here) => (here.id, Done::Adopted),
            None => {
                let input = coupon_input(c).filter(|i| i.validate().is_ok());
                let Some(input) = input else {
                    return Ok(Outcome::left_out("coupon_rule_unknown", c.code.as_str()));
                };
                let made = coupons::create(tx, &self.actor, &input).await?;
                (made.id, Done::Created)
            }
        };
        self.map(tx, "coupon", &record.id, Some(id), &json!({}))
            .await?;
        Ok(Outcome::of(done))
    }

    /// Waits for approval and never counts as verified: nobody here saw the order behind it.
    pub(super) async fn review(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        r: &Review,
    ) -> Result<Outcome, Error> {
        if let Some(Mapped {
            entity: Some(_), ..
        }) = self.mapped(tx, "review", &record.id).await?
        {
            return Ok(Outcome::of(Done::Same));
        }
        let Some(product) = self.target(tx, "product", &r.product).await? else {
            return Ok(Outcome::left_out("review_without_product", ""));
        };
        let body = cut(&words(&r.body), 4000);
        let author = cut(&crate::reviews::plain_text(&r.author, false), 60);
        if body.is_empty() || author.is_empty() || !(1..=5).contains(&r.rating) {
            return Ok(Outcome::left_out("review_incomplete", ""));
        }
        let title = r.title.as_deref().map(words).unwrap_or_default();
        let locale = r.locale.clone().filter(|l| crate::markets::is_locale(l));
        let id: Uuid = sqlx::query_scalar!(
            "INSERT INTO reviews (tenant_id, product_id, customer_name, rating, title, body,
                                  verified, locale, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, false, $7, $8) RETURNING id",
            tx.tenant_id(),
            product,
            author,
            i16::from(r.rating),
            cut(&title.replace('\n', " "), 120),
            body,
            locale.unwrap_or_else(|| self.locale.clone()),
            r.written_at.min(Utc::now())
        )
        .fetch_one(&mut **tx)
        .await?;
        self.map(tx, "review", &record.id, Some(id), &json!({}))
            .await?;
        Ok(Outcome::of(Done::Created))
    }

    /// What this old shop brought under the last word of an address. Some exports name no addresses
    /// of products, and a platform makes them from the same name as we do.
    async fn brought_as(&self, tx: &mut TenantTx, path: &str) -> Result<Option<String>, Error> {
        let slug = path.rsplit('/').next().unwrap_or_default();
        Ok(sqlx::query_scalar!(
            r#"SELECT '/p/' || t.slug AS "path!" FROM product_translations t
               JOIN move_mappings m ON m.entity_id = t.product_id AND m.kind = 'product'
               WHERE t.slug = $1 AND m.source_id = $2
               UNION ALL
               SELECT '/c/' || t.slug FROM category_translations t
               JOIN move_mappings m ON m.entity_id = t.category_id AND m.kind = 'category'
               WHERE t.slug = $1 AND m.source_id = $2
               LIMIT 1"#,
            slug,
            self.source_id
        )
        .fetch_optional(&mut **tx)
        .await?)
    }

    /// Readers hand redirects over with every target before its use, so one look ends a chain.
    pub(super) async fn redirect(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        r: &Redirect,
    ) -> Result<Outcome, Error> {
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "redirect", &record.id).await?
        {
            return Ok(if exists(tx, "redirect", id).await? {
                Outcome::of(Done::Same)
            } else {
                Outcome::left_out("deleted_here", r.from.as_str())
            });
        }
        let from = match self.old.old_url(&r.from) {
            OldUrl::Path(path) => path,
            OldUrl::Query(at) => return Ok(Outcome::left_out("address_with_query", at)),
            OldUrl::Foreign => {
                return Ok(Outcome::left_out("address_foreign", r.from.as_str()));
            }
        };
        let to = match self.old.old_url(&r.to) {
            OldUrl::Path(path) if path == "/" => Some(path),
            OldUrl::Path(path) => {
                let led =
                    sqlx::query_scalar!("SELECT to_path FROM redirects WHERE from_path = $1", path)
                        .fetch_optional(&mut **tx)
                        .await?;
                match led {
                    Some(to) => Some(to),
                    None => self.brought_as(tx, &path).await?,
                }
            }
            OldUrl::Query(_) | OldUrl::Foreign => None,
        };
        let Some(to) = to else {
            return Ok(Outcome::left_out(
                "redirect_target_unknown",
                format!("{} → {}", r.from, r.to),
            ));
        };
        let mut out = Outcome::of(Done::Created);
        if !self.lead(tx, &from, &to, &mut out).await? {
            out.done = if out.notes.is_empty() {
                Done::Same
            } else {
                Done::LeftOut
            };
            return Ok(out);
        }
        let id = sqlx::query_scalar!("SELECT id FROM redirects WHERE from_path = $1", from)
            .fetch_one(&mut **tx)
            .await?;
        self.map(tx, "redirect", &record.id, Some(id), &json!({}))
            .await?;
        Ok(out)
    }
}

fn handle(place: Place) -> &'static str {
    match place {
        Place::Main => "main",
        Place::Footer => "footer",
    }
}

fn coupon_input(c: &Coupon) -> Option<CouponInput> {
    let currency = c.currency.as_deref().map(Currency::parse);
    if currency == Some(None) {
        return None;
    }
    let minor = |d: Decimal| d.minor(2).filter(|m| *m > 0);
    Some(CouponInput {
        code: c.code.clone(),
        discount: match c.benefit {
            Benefit::Percent(p) => CouponDiscount::Percent {
                basis_points: u32::try_from(p.minor(2)?).ok()?,
            },
            Benefit::Fixed(a) => CouponDiscount::Fixed {
                amount_minor: minor(a)?,
            },
            Benefit::FreeShipping => CouponDiscount::FreeShipping,
        },
        currency: currency.flatten(),
        min_subtotal_minor: match c.minimum.filter(|m| !m.is_zero()) {
            Some(m) => Some(minor(m)?),
            None => None,
        },
        starts_at: c.starts_at,
        ends_at: c.ends_at,
        usage_limit: match c.uses_left {
            Some(n) => Some(i32::try_from(n).ok().filter(|n| *n > 0)?),
            None => None,
        },
        per_customer_limit: None,
        published: false,
    })
}
