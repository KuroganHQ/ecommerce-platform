use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{Done, Mapped, Outcome, Wanted, Writer, cut, cut_opt, distinct, exists, key};
use crate::catalog::categories::{self, CategoryTranslation, NewCategory};
use crate::catalog::parameters::{self, ParameterInput, ParameterKind};
use crate::catalog::products::{
    self, MAX_OPTIONS, MAX_VARIANTS, OptionValue, ParameterValue, ProductInput, ProductOption,
    ProductStatus, ProductTranslation, VariantInput,
};
use crate::catalog::{I18n, ean_valid, tax};
use crate::feeds::import::{free_slug, sku_ok};
use crate::feeds::slugify;
use crate::inventory::{self, Adjustment, LevelSettings, MAX_QUANTITY};
use crate::moving::decimal::Decimal;
use crate::moving::html::{Cleaned, words};
use crate::moving::internal;
use crate::moving::record::{
    Category, CategoryRef, Data, Product, Record, Stock, Text, Tracking, Vat, Visibility,
};
use crate::moving::report::PartReport;
use crate::plans::{self, Limit};
use crate::pricing::cart::MAX_AMOUNT;
use crate::pricing::{self, PriceItem, PriceUpsert};

const MAX_PARAMETERS: usize = 100;
const MAX_CATEGORIES: usize = 50;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Wrote {
    #[serde(default)]
    prices: BTreeMap<Uuid, i64>,
    #[serde(default)]
    stock: Option<i32>,
}

struct PlannedVariant {
    id: String,
    sku: Option<String>,
    ean: Option<String>,
    values: Vec<String>,
    grams: Option<i32>,
    prices: BTreeMap<Uuid, i64>,
    stock: Option<i32>,
    settings: LevelSettings,
    picture: Option<usize>,
}

struct Planned {
    variants: Vec<PlannedVariant>,
    vat: Option<String>,
    publish: bool,
    out: Outcome,
}

enum Whose {
    New,
    Known(Uuid),
    Ours(Uuid),
    Nobodys(&'static str),
}

#[derive(Default)]
struct Shelf {
    variants: HashMap<Uuid, (Uuid, String)>,
    wrote: HashMap<String, (Uuid, Wrote)>,
    prices: HashMap<(Uuid, Uuid), (i64, Option<i64>)>,
    stock: HashMap<Uuid, (i32, i32)>,
}

#[derive(Default)]
struct Changes {
    prices: BTreeMap<Uuid, Vec<PriceItem>>,
    stock: Vec<(Uuid, i32)>,
    wrote: Vec<(String, Uuid, Wrote)>,
    missing: Vec<usize>,
    wider: Option<ProductInput>,
    notes: Vec<(&'static str, String)>,
}

impl Changes {
    fn touch_numbers(&self) -> bool {
        !self.prices.is_empty() || !self.stock.is_empty()
    }

    fn outcome(&mut self, done: Done) -> Outcome {
        let changed = self.touch_numbers() || self.wider.is_some();
        Outcome {
            done: if changed && done == Done::Same {
                Done::Updated
            } else {
                done
            },
            notes: std::mem::take(&mut self.notes),
            ..Outcome::default()
        }
    }
}

fn code(text: &str, fallback: &str) -> String {
    let c = slugify(text, 60);
    if c.is_empty() { fallback.to_owned() } else { c }
}

fn i18n(locale: &str, text: &str, max: usize) -> I18n {
    I18n::from([(locale.to_owned(), cut(text, max))])
}

fn free_code(base: String, taken: &[&str]) -> String {
    std::iter::once(base.clone())
        .chain((2..1000).map(|n| format!("{base}-{n}")))
        .find(|c| !taken.contains(&c.as_str()))
        .unwrap_or(base)
}

fn options(
    locale: &str,
    names: &[String],
    variants: &[PlannedVariant],
    skus: &[String],
) -> (Vec<ProductOption>, Vec<BTreeMap<String, String>>, bool) {
    if variants.len() < 2 && names.is_empty() {
        return (Vec::new(), vec![BTreeMap::new(); variants.len()], false);
    }
    let combinations: HashSet<Vec<String>> = variants
        .iter()
        .map(|v| v.values.iter().map(|x| x.to_lowercase()).collect())
        .collect();
    let clear = !names.is_empty()
        && names.len() <= MAX_OPTIONS
        && combinations.len() == variants.len()
        && variants.iter().all(|v| {
            v.values.len() == names.len() && v.values.iter().all(|x| !x.trim().is_empty())
        });
    let (names, rows): (Vec<String>, Vec<Vec<String>>) = if clear {
        let rows = variants.iter().map(|v| v.values.clone()).collect();
        (names.to_vec(), rows)
    } else {
        let name = if locale == "cs" {
            "Varianta"
        } else {
            "Variant"
        };
        let label = |(v, sku): (&PlannedVariant, &String)| {
            let values: Vec<&str> = v
                .values
                .iter()
                .map(|x| x.trim())
                .filter(|x| !x.is_empty())
                .collect();
            let own = values.join(" / ");
            let same = variants.iter().filter(|o| o.values == v.values).count();
            if own.is_empty() || same > 1 {
                vec![format!("{own} {sku}").trim().to_owned()]
            } else {
                vec![own]
            }
        };
        (
            vec![name.to_owned()],
            variants.iter().zip(skus).map(label).collect(),
        )
    };
    let mut all: Vec<ProductOption> = Vec::new();
    let mut chosen = vec![BTreeMap::new(); rows.len()];
    for (n, name) in names.iter().enumerate() {
        let taken: Vec<&str> = all.iter().map(|o| o.code.as_str()).collect();
        let mut option = ProductOption {
            code: free_code(code(name, "option"), &taken),
            name_i18n: i18n(locale, name, 100),
            values: Vec::new(),
        };
        for (row, chosen) in rows.iter().zip(&mut chosen) {
            let value = value_code(&mut option, locale, &row[n]);
            chosen.insert(option.code.clone(), value);
        }
        all.push(option);
    }
    (all, chosen, !clear)
}

fn value_code(option: &mut ProductOption, locale: &str, name: &str) -> String {
    let name = cut(name, 100);
    let known = option.values.iter().find(|v| {
        let named = v.name_i18n.get(locale).or(v.name_i18n.values().next());
        named.is_some_and(|n| n.to_lowercase() == name.to_lowercase())
    });
    if let Some(v) = known {
        return v.code.clone();
    }
    let taken: Vec<&str> = option.values.iter().map(|v| v.code.as_str()).collect();
    let code = free_code(code(&name, "value"), &taken);
    option.values.push(OptionValue {
        code: code.clone(),
        name_i18n: i18n(locale, &name, 100),
        swatch: None,
    });
    code
}

impl Writer {
    async fn status_on_arrival(
        &self,
        tx: &mut TenantTx,
        publish: bool,
    ) -> Result<ProductStatus, Error> {
        Ok(if publish && plans::has_room(tx, Limit::Products).await? {
            ProductStatus::Active
        } else {
            ProductStatus::Draft
        })
    }

    fn price(
        &self,
        price: &crate::moving::record::Price,
    ) -> (Option<i64>, Option<Decimal>, &'static str) {
        let standard = self.rates.get(tax::STANDARD).copied();
        match price.vat {
            Vat::Included => (price.amount.minor(2), None, ""),
            Vat::IncludedAt(rate) => (price.amount.minor(2), Some(rate), ""),
            Vat::Excluded(Some(rate)) => (
                price.amount.minor_with_vat(rate, 2),
                Some(rate),
                "vat_added",
            ),
            Vat::Excluded(None) if !self.pays_vat => (price.amount.minor(2), None, ""),
            Vat::Excluded(None) => match standard {
                Some(rate) => (
                    price.amount.minor_with_vat(rate, 2),
                    None,
                    "vat_added_standard",
                ),
                None => (None, None, "price_unreadable"),
            },
        }
    }

    fn plan(&self, record: &Record, product: &Product) -> Planned {
        let title = super::name(record);
        let mut out = Outcome::default();
        let mut codes: BTreeSet<&'static str> = BTreeSet::new();
        let mut currencies: BTreeSet<&str> = BTreeSet::new();
        let mut rate = None;
        let mut seen = HashSet::new();
        let mut variants = Vec::new();
        for v in &product.variants {
            let at = v.sku.clone().unwrap_or_else(|| title.clone());
            let mut prices = BTreeMap::new();
            for price in &v.prices {
                let lists: Vec<&super::PriceList> = self
                    .lists
                    .iter()
                    .filter(|l| l.currency == price.currency)
                    .collect();
                if lists.is_empty() {
                    currencies.insert(&price.currency);
                    continue;
                }
                let (amount, percent, note) = self.price(price);
                rate = rate.or(percent);
                match amount.filter(|a| (0..=MAX_AMOUNT).contains(a)) {
                    None => {
                        codes.insert("price_unreadable");
                    }
                    Some(0) => {
                        codes.insert("price_zero");
                    }
                    Some(amount) => {
                        if !note.is_empty() {
                            codes.insert(note);
                        }
                        if price.regular.is_some() {
                            codes.insert("sale_price");
                        }
                        for list in lists {
                            prices.entry(list.id).or_insert(amount);
                        }
                    }
                }
            }
            let (stock, settings) = stock(v.stock.as_ref(), &mut codes);
            let sku = v
                .sku
                .as_ref()
                .map(|s| s.trim().to_owned())
                .filter(|s| sku_ok(s) && seen.insert(s.clone()));
            if sku.is_none() {
                codes.insert("sku_made");
            }
            let ean = v.ean.as_ref().map(|e| e.trim().to_owned());
            let valid = ean.clone().filter(|e| ean_valid(e));
            if ean.is_some() && valid.is_none() {
                out.note("ean_invalid", at);
            }
            variants.push(PlannedVariant {
                id: v.id.clone(),
                sku,
                ean: valid,
                values: v.values.clone(),
                grams: v
                    .grams
                    .and_then(|g| g.minor(0))
                    .and_then(|g| i32::try_from(g).ok())
                    .filter(|g| (0..=10_000_000).contains(g)),
                prices,
                stock,
                settings,
                picture: v.picture,
            });
        }
        let priced = variants.iter().filter(|v| !v.prices.is_empty()).count();
        match product.visibility {
            Visibility::Public if priced == 0 => {
                let said = ["price_zero", "price_unreadable"];
                if currencies.is_empty() && !said.iter().any(|c| codes.contains(c)) {
                    codes.insert("no_price");
                }
            }
            Visibility::Public if priced < variants.len() => {
                codes.insert("variant_without_price");
            }
            Visibility::Public => {}
            Visibility::Hidden => {
                codes.insert("hidden_as_draft");
            }
            Visibility::Restricted => {
                codes.insert("restricted_as_draft");
            }
        }
        let standard = self.rates.get(tax::STANDARD);
        let same = |a: &Decimal, b: &Decimal| a.minor(4) == b.minor(4);
        let vat = rate
            .filter(|r| self.pays_vat && !standard.is_some_and(|s| same(s, r)))
            .and_then(|r| {
                let known = self.rates.iter().find(|(_, x)| same(x, &r));
                if known.is_none() {
                    codes.insert("vat_rate_unknown");
                }
                known.map(|(code, _)| code.clone())
            });
        for code in codes {
            out.note(code, title.as_str());
        }
        for currency in currencies {
            out.note("currency_without_market", currency);
        }
        Planned {
            publish: product.visibility == Visibility::Public && priced > 0,
            variants,
            vat,
            out,
        }
    }

    pub(super) async fn look_at_products(
        &self,
        tx: &mut TenantTx,
        records: &[Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        let products: Vec<(&Record, &Product)> = records
            .iter()
            .filter_map(|r| match &r.data {
                Data::Product(p) => Some((r, p)),
                _ => None,
            })
            .collect();
        let whose = self.whose(tx, &products).await?;
        let known: Vec<Uuid> = whose
            .iter()
            .filter_map(|w| match w {
                Whose::Known(id) | Whose::Ours(id) => Some(*id),
                _ => None,
            })
            .collect();
        let ids = products.iter().flat_map(|(_, p)| &p.variants);
        let ids: Vec<&str> = ids.map(|v| v.id.as_str()).collect();
        let shelf = self.shelf(tx, &known, &ids).await?;
        let room = plans::room_left(tx, Limit::Products).await?;
        for ((record, product), whose) in products.into_iter().zip(whose) {
            let title = super::name(record);
            let planned = self.plan(record, product);
            let out = match whose {
                Whose::Nobodys(why) => Outcome::left_out(why, title),
                Whose::New => {
                    let fits = room.is_none_or(|n| i64::from(part.active) < n);
                    let mut out = Outcome {
                        done: Done::Created,
                        active: planned.publish && fits,
                        pictures: u32::try_from(product.pictures.len()).unwrap_or(0),
                        notes: planned.out.notes,
                    };
                    if planned.publish && !fits {
                        out.note("over_plan_limit", title.as_str());
                    }
                    if product.pictures.is_empty() {
                        out.note("no_picture", title);
                    }
                    out
                }
                Whose::Known(id) | Whose::Ours(id) => {
                    let done = if matches!(whose, Whose::Known(_)) {
                        Done::Same
                    } else {
                        Done::Adopted
                    };
                    let mut changes = self.compare(tx.tenant_id(), &planned, id, &shelf, &title);
                    self.widen(tx, product, &planned, id, &mut changes, &title)
                        .await?;
                    changes.outcome(done)
                }
            };
            out.add_to(part);
        }
        Ok(())
    }

    pub(super) async fn look_at_categories(
        &self,
        tx: &mut TenantTx,
        records: &[&Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        let here: HashSet<String> = sqlx::query_scalar!(
            r#"SELECT lower(name) AS "name!" FROM category_translations WHERE locale = $1"#,
            self.locale
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect();
        for record in records {
            let crate::moving::record::Data::Category(c) = &record.data else {
                continue;
            };
            let name = super::name(record);
            let out = if c.visibility != Visibility::Public {
                Outcome::left_out("category_hidden", name)
            } else if here.contains(&name.to_lowercase()) {
                Outcome::of(Done::Adopted)
            } else {
                Outcome::of(Done::Created)
            };
            out.add_to(part);
        }
        Ok(())
    }

    pub(super) fn texts<'t>(
        &self,
        texts: &'t [Text],
        title: &str,
    ) -> Vec<(&'t Text, String, Cleaned)> {
        let mut seen = HashSet::new();
        texts
            .iter()
            .filter(|t| crate::markets::is_locale(&t.locale) && seen.insert(t.locale.as_str()))
            .take(20)
            .map(|t| {
                let title = t.title.as_deref().unwrap_or(title).to_owned();
                let html = t.html.as_deref().unwrap_or_default();
                (t, title, self.old.clean(html))
            })
            .collect()
    }

    pub(super) async fn pictures_in_texts(
        &self,
        tx: &mut TenantTx,
        entity: (&str, Uuid),
        found: &[(String, Vec<String>)],
    ) -> Result<u32, Error> {
        let mut n = 0;
        for (locale, urls) in found {
            for (position, url) in urls.iter().enumerate() {
                let wanted = Wanted {
                    place: "text",
                    position,
                    url,
                    locale: Some(locale),
                    ..Wanted::default()
                };
                n += self.remember_picture(tx, entity, wanted).await?;
            }
        }
        Ok(n)
    }

    pub(super) async fn category(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        c: &Category,
    ) -> Result<Outcome, Error> {
        let title = super::name(record);
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "category", &record.id).await?
        {
            return Ok(if exists(tx, "category", id).await? {
                Outcome::of(Done::Same)
            } else {
                Outcome::left_out("deleted_here", title)
            });
        }
        let mut out = Outcome::of(Done::Created);
        let (mut parent, mut above, mut hidden) = (None, String::new(), false);
        if let Some(id) = &c.parent {
            match self.mapped(tx, "category", id).await? {
                Some(m) => {
                    above = m.wrote["path"].as_str().unwrap_or_default().to_owned();
                    hidden = m.entity.is_none();
                    parent = m.entity;
                }
                None => out.note("category_parent_missing", title.as_str()),
            }
        }
        if let Some(id) = parent
            && !exists(tx, "category", id).await?
        {
            return Ok(Outcome::left_out("deleted_here", title));
        }
        let path = path_key(&above, &title);
        let wrote = json!({ "path": path });
        if hidden || c.visibility != Visibility::Public {
            self.map(tx, "category", &record.id, None, &wrote).await?;
            self.map(tx, "category_path", &path, None, &json!({}))
                .await?;
            return Ok(Outcome::left_out("category_hidden", title));
        }
        let texts = self.texts(&c.texts, &title);
        let locale = texts
            .first()
            .map_or(self.locale.clone(), |t| t.0.locale.clone());
        let (id, slug) = match self.child(tx, parent, &locale, &title).await? {
            Some(here) => {
                out.done = Done::Adopted;
                here
            }
            None => {
                let mut translations = Vec::new();
                let mut inside = Vec::new();
                for (text, title, html) in texts {
                    let wanted = text.slug.as_deref().unwrap_or(&title);
                    let slug = free_slug(tx, true, &text.locale, &slugify(wanted, 200)).await?;
                    if html.cut {
                        out.note("text_shortened", title.as_str());
                    }
                    inside.push((text.locale.clone(), html.pictures));
                    translations.push(CategoryTranslation {
                        locale: text.locale.clone(),
                        name: cut(&title, 200),
                        slug,
                        description_html: html.html,
                        seo_title: cut_opt(text.seo_title.as_ref(), 200),
                        seo_description: cut_opt(text.seo_description.as_ref(), 500),
                    });
                }
                let new = NewCategory {
                    parent_id: parent,
                    translations,
                    ..NewCategory::default()
                };
                let made = categories::create(tx, &self.actor, &new).await?;
                let entity = ("category", made.id);
                out.pictures += self.pictures_in_texts(tx, entity, &inside).await?;
                if let Some(image) = &c.image {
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
        self.map(tx, "category", &record.id, Some(id), &wrote)
            .await?;
        self.map(tx, "category_path", &path, Some(id), &json!({}))
            .await?;
        self.redirects(tx, &record.old_urls, &format!("/c/{slug}"), &mut out)
            .await?;
        Ok(out)
    }

    async fn child(
        &self,
        tx: &mut TenantTx,
        parent: Option<Uuid>,
        locale: &str,
        name: &str,
    ) -> Result<Option<(Uuid, String)>, Error> {
        let row = sqlx::query!(
            "SELECT c.id, t.slug FROM categories c
             JOIN category_translations t ON t.category_id = c.id AND t.locale = $2
             WHERE c.parent_id IS NOT DISTINCT FROM $1 AND lower(t.name) = lower($3)
             ORDER BY c.position LIMIT 1",
            parent,
            locale,
            cut(name, 200)
        )
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row.map(|r| (r.id, r.slug)))
    }

    async fn category_by_path(
        &self,
        tx: &mut TenantTx,
        locale: &str,
        names: &[String],
    ) -> Result<Option<Uuid>, Error> {
        let (mut parent, mut path) = (None, String::new());
        let depth = usize::try_from(categories::MAX_DEPTH).unwrap_or(10);
        for name in names.iter().take(depth) {
            path = path_key(&path, name);
            match self.mapped(tx, "category_path", &path).await? {
                Some(Mapped { entity: None, .. }) => return Ok(None),
                Some(Mapped {
                    entity: Some(id), ..
                }) => {
                    if !exists(tx, "category", id).await? {
                        return Ok(None);
                    }
                    parent = Some(id);
                }
                None => {
                    let id = match self.child(tx, parent, locale, name).await? {
                        Some((id, _)) => id,
                        None => {
                            let slug = free_slug(tx, true, locale, &slugify(name, 200)).await?;
                            let new = NewCategory {
                                parent_id: parent,
                                translations: vec![CategoryTranslation {
                                    locale: locale.to_owned(),
                                    name: cut(name, 200),
                                    slug,
                                    ..CategoryTranslation::default()
                                }],
                                ..NewCategory::default()
                            };
                            categories::create(tx, &self.actor, &new).await?.id
                        }
                    };
                    self.map(tx, "category_path", &path, Some(id), &json!({}))
                        .await?;
                    parent = Some(id);
                }
            }
        }
        Ok(parent)
    }

    async fn parameter(
        &self,
        tx: &mut TenantTx,
        locale: &str,
        name: &str,
    ) -> Result<Option<Uuid>, Error> {
        let key = code(name, "parameter");
        let here = sqlx::query!("SELECT id, kind FROM parameters WHERE key = $1", key)
            .fetch_optional(&mut **tx)
            .await?;
        if let Some(here) = here {
            return Ok((here.kind == "text").then_some(here.id));
        }
        let new = ParameterInput {
            key,
            name_i18n: i18n(locale, name, 200),
            kind: ParameterKind::Text,
            unit: None,
            filterable: false,
        };
        Ok(Some(parameters::create(tx, &self.actor, &new).await?.id))
    }

    async fn made_sku(
        &self,
        tx: &mut TenantTx,
        title: &str,
        taken: &HashSet<String>,
    ) -> Result<String, Error> {
        let base = code(&cut(title, 48), "produkt").to_uppercase();
        let used: HashSet<String> =
            sqlx::query_scalar!("SELECT sku FROM variants WHERE starts_with(sku, $1)", base)
                .fetch_all(&mut **tx)
                .await?
                .into_iter()
                .collect();
        let free = |s: &String| !used.contains(s) && !taken.contains(s);
        Ok(std::iter::once(base.clone())
            .chain((2..10_000).map(|n| format!("{base}-{n}")))
            .find(free)
            .unwrap_or_else(|| format!("M-{}", crate::id::new_id().simple())))
    }

    async fn whose(
        &self,
        tx: &mut TenantTx,
        products: &[(&Record, &Product)],
    ) -> Result<Vec<Whose>, Error> {
        let tenant = tx.tenant_id();
        let ids: Vec<String> = products.iter().map(|(r, _)| key(tenant, &r.id)).collect();
        let came: HashMap<String, Option<Uuid>> = sqlx::query!(
            r#"SELECT m.external_id, p.id AS "here?" FROM move_mappings m
               LEFT JOIN products p ON p.id = m.entity_id
               WHERE m.source_id = $1 AND m.kind = 'product' AND m.external_id = ANY($2)
                 AND m.entity_id IS NOT NULL"#,
            self.source_id,
            &ids
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.external_id, r.here))
        .collect();
        let variants = || products.iter().flat_map(|(_, p)| &p.variants);
        let of_variants: HashMap<String, Uuid> = sqlx::query!(
            "SELECT m.external_id, v.product_id FROM move_mappings m
             JOIN variants v ON v.id = m.entity_id
             WHERE m.source_id = $1 AND m.kind = 'variant' AND m.external_id = ANY($2)",
            self.source_id,
            &variants().map(|v| key(tenant, &v.id)).collect::<Vec<_>>()
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.external_id, r.product_id))
        .collect();
        let owners: HashMap<String, (Uuid, bool)> = sqlx::query!(
            r#"SELECT v.sku, v.product_id,
                      EXISTS (SELECT 1 FROM move_mappings m
                              WHERE m.kind = 'product' AND m.entity_id = v.product_id) AS "moved!"
               FROM variants v WHERE v.sku = ANY($1)"#,
            &variants().filter_map(|v| v.sku.clone()).collect::<Vec<_>>()
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.sku, (r.product_id, r.moved)))
        .collect();
        let whose = |(id, (_, product)): (&String, &(&Record, &Product))| {
            if let Some(here) = came.get(id) {
                return here.map_or(Whose::Nobodys("deleted_here"), Whose::Known);
            }
            if product.variants.is_empty() || product.variants.len() > MAX_VARIANTS {
                return Whose::Nobodys(variants_note(product));
            }
            let all = || product.variants.iter();
            let known: BTreeSet<Uuid> = all()
                .filter_map(|v| of_variants.get(&key(tenant, &v.id)).copied())
                .collect();
            let same: BTreeMap<Uuid, bool> = all()
                .filter_map(|v| owners.get(v.sku.as_ref()?).copied())
                .collect();
            match (
                known.first(),
                known.len(),
                same.first_key_value(),
                same.len(),
            ) {
                (Some(id), 1, _, _) => Whose::Known(*id),
                (None, _, None, _) => Whose::New,
                (None, _, Some((_, true)), 1) => Whose::Nobodys("sku_taken"),
                (None, _, Some((id, false)), 1) => Whose::Ours(*id),
                _ => Whose::Nobodys("sku_of_several"),
            }
        };
        Ok(ids.iter().zip(products).map(whose).collect())
    }

    async fn shelf(
        &self,
        tx: &mut TenantTx,
        products: &[Uuid],
        old_variants: &[&str],
    ) -> Result<Shelf, Error> {
        let mut shelf = Shelf::default();
        let rows = sqlx::query!(
            r#"SELECT v.id, v.product_id, v.sku, l.on_hand AS "on_hand?", l.reserved AS "reserved?"
               FROM variants v LEFT JOIN inventory_levels l ON l.variant_id = v.id
               WHERE v.product_id = ANY($1)"#,
            products
        );
        for r in rows.fetch_all(&mut **tx).await? {
            let level = (r.on_hand.unwrap_or(0), r.reserved.unwrap_or(0));
            shelf.stock.insert(r.id, level);
            shelf.variants.insert(r.id, (r.product_id, r.sku));
        }
        let rows = sqlx::query!(
            "SELECT p.variant_id, p.price_list_id, p.amount_minor, p.compare_at_minor
             FROM variant_prices p JOIN variants v ON v.id = p.variant_id
             WHERE v.product_id = ANY($1)",
            products
        );
        for r in rows.fetch_all(&mut **tx).await? {
            let price = (r.amount_minor, r.compare_at_minor);
            shelf.prices.insert((r.variant_id, r.price_list_id), price);
        }
        let tenant = tx.tenant_id();
        let rows = sqlx::query!(
            r#"SELECT external_id, entity_id AS "entity_id!", wrote FROM move_mappings
               WHERE source_id = $1 AND kind = 'variant' AND external_id = ANY($2)
                 AND entity_id IS NOT NULL"#,
            self.source_id,
            &old_variants
                .iter()
                .map(|id| key(tenant, id))
                .collect::<Vec<_>>()
        );
        for r in rows.fetch_all(&mut **tx).await? {
            let wrote = serde_json::from_value(r.wrote).unwrap_or_default();
            shelf.wrote.insert(r.external_id, (r.entity_id, wrote));
        }
        Ok(shelf)
    }

    fn compare(
        &self,
        tenant: Uuid,
        planned: &Planned,
        product: Uuid,
        shelf: &Shelf,
        title: &str,
    ) -> Changes {
        let mut out = Changes::default();
        let of_product = |id: &Uuid| shelf.variants.get(id).is_some_and(|v| v.0 == product);
        let by_sku: HashMap<&str, Uuid> = shelf
            .variants
            .iter()
            .filter(|(_, (of, _))| *of == product)
            .map(|(id, (_, sku))| (sku.as_str(), *id))
            .collect();
        for (n, v) in planned.variants.iter().enumerate() {
            let at = v.sku.clone().unwrap_or_else(|| title.to_owned());
            let (variant, mut wrote) = match shelf.wrote.get(&key(tenant, &v.id)) {
                Some((id, _)) if !of_product(id) => {
                    out.notes.push(("deleted_here", at));
                    continue;
                }
                Some((id, wrote)) => (*id, wrote.clone()),
                None => match v.sku.as_deref().and_then(|s| by_sku.get(s)) {
                    Some(id) => (*id, Wrote::default()),
                    None => {
                        out.missing.push(n);
                        continue;
                    }
                },
            };
            let (mut changes, mut kept) = (false, false);
            for (list, amount) in &v.prices {
                let now = shelf.prices.get(&(variant, *list));
                let write = match (wrote.prices.get(list), now) {
                    (None, None) => true,
                    (None, Some(_)) => false,
                    (Some(last), _) if last == amount => false,
                    (Some(last), Some((now, crossed)))
                        if now == last && crossed.is_none_or(|c| c > *amount) =>
                    {
                        true
                    }
                    (Some(_), _) => {
                        kept = true;
                        false
                    }
                };
                if write {
                    changes = true;
                    let all = out.prices.entry(*list).or_default();
                    all.push(item(variant, *amount));
                    wrote.prices.insert(*list, *amount);
                }
            }
            if changes {
                out.notes.push(("price_changes", at.clone()));
            }
            if kept {
                out.notes.push(("price_kept", at.clone()));
            }
            if let (Some(last), Some(new)) = (wrote.stock, v.stock)
                && last != new
            {
                if shelf.stock.get(&variant) == Some(&(last, 0)) {
                    out.stock.push((variant, new));
                    wrote.stock = Some(new);
                    out.notes.push(("stock_changes", at));
                } else {
                    out.notes.push(("stock_kept", at));
                }
            }
            out.wrote.push((v.id.clone(), variant, wrote));
        }
        out
    }

    async fn widen(
        &self,
        tx: &mut TenantTx,
        product: &Product,
        planned: &Planned,
        id: Uuid,
        changes: &mut Changes,
        title: &str,
    ) -> Result<(), Error> {
        if changes.missing.is_empty() {
            return Ok(());
        }
        let missing: Vec<&PlannedVariant> = changes
            .missing
            .iter()
            .map(|n| &planned.variants[*n])
            .collect();
        let here = products::get(tx, id).await?;
        changes.wider = self.with_variants(product, &here, &missing);
        if changes.wider.is_none() {
            let at = |v: &&PlannedVariant| v.sku.clone().unwrap_or_else(|| title.to_owned());
            let notes = missing.iter().map(|v| ("variant_not_added", at(v)));
            changes.notes.extend(notes);
        }
        Ok(())
    }

    pub(super) async fn product(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        product: &Product,
    ) -> Result<Outcome, Error> {
        let whose = self.whose(tx, &[(record, product)]).await?.pop();
        let (id, done) = match whose.unwrap_or(Whose::New) {
            Whose::New => return self.new_product(tx, record, product).await,
            Whose::Nobodys(why) => return Ok(Outcome::left_out(why, super::name(record))),
            Whose::Known(id) => (id, Done::Same),
            Whose::Ours(id) => (id, Done::Adopted),
        };
        self.map(tx, "product", &record.id, Some(id), &json!({}))
            .await?;
        self.again(tx, record, product, id, done).await
    }

    async fn new_product(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        product: &Product,
    ) -> Result<Outcome, Error> {
        let title = super::name(record);
        let planned = self.plan(record, product);
        let mut out = Outcome::of(Done::Created);
        let mut taken: HashSet<String> = planned
            .variants
            .iter()
            .filter_map(|v| v.sku.clone())
            .collect();
        let mut skus = Vec::new();
        for v in &planned.variants {
            let sku = match &v.sku {
                Some(sku) => sku.clone(),
                None => self.made_sku(tx, &title, &taken).await?,
            };
            taken.insert(sku.clone());
            skus.push(sku);
        }
        let texts = self.texts(&product.texts, &title);
        let locale = texts
            .first()
            .map_or(self.locale.clone(), |t| t.0.locale.clone());
        let (options, chosen, unclear) =
            options(&locale, &product.options, &planned.variants, &skus);
        if unclear {
            out.note("options_unclear", title.as_str());
        }
        let mut translations = Vec::new();
        let mut inside = Vec::new();
        for (text, title, html) in texts {
            let wanted = text.slug.as_deref().unwrap_or(&title);
            let slug = free_slug(tx, false, &text.locale, &slugify(wanted, 200)).await?;
            let brief = text.brief.as_deref().map(words).unwrap_or_default();
            if html.cut || brief.chars().count() > 1000 {
                out.note("text_shortened", title.as_str());
            }
            inside.push((text.locale.clone(), html.pictures));
            translations.push(ProductTranslation {
                locale: text.locale.clone(),
                name: cut(&title, 300),
                slug,
                description_html: html.html,
                short_description: cut(&brief, 1000),
                seo_title: cut_opt(text.seo_title.as_ref(), 200),
                seo_description: cut_opt(text.seo_description.as_ref(), 500),
            });
        }
        let mut category_ids = Vec::new();
        for c in product.categories.iter().take(MAX_CATEGORIES) {
            let id = match c {
                CategoryRef::Id(id) => self.target(tx, "category", id).await?,
                CategoryRef::Path(names) => self.category_by_path(tx, &locale, names).await?,
            };
            category_ids.extend(id);
        }
        let mut parameters: Vec<ParameterValue> = Vec::new();
        for (name, value) in product.parameters.iter().take(MAX_PARAMETERS) {
            let value = cut(value, 1000);
            if name.trim().is_empty() || value.is_empty() {
                continue;
            }
            if let Some(id) = self.parameter(tx, &locale, name).await?
                && !parameters.iter().any(|p| p.parameter_id == id)
            {
                parameters.push(ParameterValue {
                    parameter_id: id,
                    variant_sku: None,
                    value: json!({ locale.clone(): value }),
                });
            }
        }
        let status = self.status_on_arrival(tx, planned.publish).await?;
        if planned.publish && status != ProductStatus::Active {
            out.note("over_plan_limit", title.as_str());
        }
        out.active = status == ProductStatus::Active;
        let input = ProductInput {
            status,
            brand: cut_opt(product.brand.as_ref(), 200),
            translations,
            options,
            variants: planned
                .variants
                .iter()
                .zip(&skus)
                .zip(chosen)
                .map(|((v, sku), option_values)| VariantInput {
                    id: None,
                    sku: sku.clone(),
                    ean: v.ean.clone(),
                    option_values,
                    weight_g: v.grams,
                    is_default: false,
                })
                .collect(),
            category_ids: distinct(category_ids),
            parameters,
            tax_categories: planned
                .vat
                .iter()
                .map(|code| (self.country.clone(), code.clone()))
                .collect(),
            ..ProductInput::default()
        };
        let saved = products::create(tx, &self.actor, &input).await?;
        self.map(tx, "product", &record.id, Some(saved.id), &json!({}))
            .await?;
        let ids: HashMap<&str, Uuid> = saved
            .variants
            .iter()
            .map(|v| (v.sku.as_str(), v.id))
            .collect();
        let mut prices: BTreeMap<Uuid, Vec<PriceItem>> = BTreeMap::new();
        for (v, sku) in planned.variants.iter().zip(&skus) {
            let id = *ids.get(sku.as_str()).ok_or(Error::NotFound)?;
            for (list, amount) in &v.prices {
                prices.entry(*list).or_default().push(item(id, *amount));
            }
            self.first_stock(tx, id, v).await?;
            self.remember(tx, v, id).await?;
        }
        self.write_prices(tx, prices).await?;
        let entity = ("product", saved.id);
        for (position, picture) in product.pictures.iter().enumerate().take(100) {
            let shown_for = planned
                .variants
                .iter()
                .zip(&skus)
                .filter(|(v, _)| v.picture == Some(position))
                .map(|(_, sku)| sku.as_str());
            let shown_for: Vec<&str> = shown_for.collect();
            let wanted = Wanted {
                place: "gallery",
                position,
                url: &picture.url,
                alt: Some(picture.alt.as_deref().unwrap_or(&title)),
                locale: Some(&locale),
                variant: match shown_for.as_slice() {
                    [one] => ids.get(one).copied(),
                    _ => None,
                },
            };
            out.pictures += self.remember_picture(tx, entity, wanted).await?;
        }
        out.pictures += self.pictures_in_texts(tx, entity, &inside).await?;
        let slug = saved.translations.first().map(|t| t.slug.as_str());
        let to = format!("/p/{}", slug.unwrap_or_default());
        self.redirects(tx, &record.old_urls, &to, &mut out).await?;
        Ok(out)
    }

    async fn first_stock(
        &self,
        tx: &mut TenantTx,
        id: Uuid,
        v: &PlannedVariant,
    ) -> Result<(), Error> {
        if !v.settings.track || v.settings.allow_backorder {
            inventory::update_settings(tx, &self.actor, id, &v.settings).await?;
        }
        if let Some(pieces) = v.stock.filter(|n| *n != 0) {
            self.set_stock(tx, id, pieces).await?;
        }
        Ok(())
    }

    async fn set_stock(&self, tx: &mut TenantTx, id: Uuid, on_hand: i32) -> Result<(), Error> {
        let count = Adjustment {
            delta: None,
            on_hand: Some(on_hand),
            note: None,
        };
        inventory::adjust(tx, &self.actor, id, &self.actor, &count).await?;
        Ok(())
    }

    async fn remember(&self, tx: &mut TenantTx, v: &PlannedVariant, id: Uuid) -> Result<(), Error> {
        let wrote = Wrote {
            prices: v.prices.clone(),
            stock: Some(v.stock.unwrap_or(0)),
        };
        let wrote = serde_json::to_value(wrote).map_err(internal)?;
        self.map(tx, "variant", &v.id, Some(id), &wrote).await
    }

    async fn write_prices(
        &self,
        tx: &mut TenantTx,
        prices: BTreeMap<Uuid, Vec<PriceItem>>,
    ) -> Result<(), Error> {
        for (list, items) in prices {
            let input = PriceUpsert {
                reason: Default::default(),
                imported: true,
                items,
            };
            pricing::upsert_prices(tx, &self.actor, list, &input).await?;
        }
        Ok(())
    }

    async fn again(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        product: &Product,
        id: Uuid,
        done: Done,
    ) -> Result<Outcome, Error> {
        let status =
            sqlx::query_scalar!("SELECT status FROM products WHERE id = $1 FOR UPDATE", id)
                .fetch_one(&mut **tx)
                .await?;
        let title = super::name(record);
        let tenant = tx.tenant_id();
        let planned = self.plan(record, product);
        let old: Vec<&str> = product.variants.iter().map(|v| v.id.as_str()).collect();
        let shelf = self.shelf(tx, &[id], &old).await?;
        let mut changes = self.compare(tenant, &planned, id, &shelf, &title);
        if changes.touch_numbers() {
            pricing::intervals::lock(tx).await?;
            for variant in shelf.variants.keys().collect::<BTreeSet<_>>() {
                inventory::lock_level(tx, *variant).await?;
            }
            let shelf = self.shelf(tx, &[id], &old).await?;
            changes = self.compare(tenant, &planned, id, &shelf, &title);
        }
        self.widen(tx, product, &planned, id, &mut changes, &title)
            .await?;
        let mut out = changes.outcome(done);
        if product.visibility != Visibility::Public && status == "active" {
            out.note("hidden_there", title.as_str());
        }
        for (variant, pieces) in changes.stock {
            self.set_stock(tx, variant, pieces).await?;
        }
        for (old, variant, wrote) in changes.wrote {
            let wrote = serde_json::to_value(wrote).map_err(internal)?;
            self.map(tx, "variant", &old, Some(variant), &wrote).await?;
        }
        self.write_prices(tx, changes.prices).await?;
        if let Some(input) = changes.wider {
            let missing = changes.missing.iter().map(|n| &planned.variants[*n]);
            self.add_variants(tx, id, &input, &missing.collect::<Vec<_>>())
                .await?;
        }
        if done == Done::Adopted {
            let slug = sqlx::query_scalar!(
                "SELECT slug FROM product_translations WHERE product_id = $1
                 ORDER BY (locale = $2) DESC, locale LIMIT 1",
                id,
                self.locale
            )
            .fetch_one(&mut **tx)
            .await?;
            let to = format!("/p/{slug}");
            self.redirects(tx, &record.old_urls, &to, &mut out).await?;
        }
        Ok(out)
    }

    fn with_variants(
        &self,
        product: &Product,
        here: &products::Product,
        missing: &[&PlannedVariant],
    ) -> Option<ProductInput> {
        let locale = product
            .texts
            .first()
            .map_or(self.locale.as_str(), |t| t.locale.as_str());
        let mut input = products::product_input(here);
        let order: Option<Vec<usize>> = input
            .options
            .iter()
            .map(|o| {
                let name = o.name_i18n.get(locale).map(|n| n.to_lowercase());
                product.options.iter().position(|theirs| {
                    Some(theirs.to_lowercase()) == name || code(theirs, "option") == o.code
                })
            })
            .collect();
        let order = order.filter(|o| !o.is_empty() && o.len() == product.options.len())?;
        for v in missing {
            let sku = v.sku.as_ref()?;
            let mut option_values = BTreeMap::new();
            for (option, theirs) in input.options.iter_mut().zip(&order) {
                let name = v.values.get(*theirs).filter(|n| !n.trim().is_empty())?;
                option_values.insert(option.code.clone(), value_code(option, locale, name));
            }
            let mut there = input.variants.iter();
            if there.any(|x| x.option_values == option_values) {
                return None;
            }
            input.variants.push(VariantInput {
                id: None,
                sku: sku.clone(),
                ean: v.ean.clone(),
                option_values,
                weight_g: v.grams,
                is_default: false,
            });
        }
        input.validate().is_ok().then_some(input)
    }

    async fn add_variants(
        &self,
        tx: &mut TenantTx,
        product: Uuid,
        input: &ProductInput,
        missing: &[&PlannedVariant],
    ) -> Result<(), Error> {
        let saved = products::replace(tx, &self.actor, product, input).await?;
        let mut prices: BTreeMap<Uuid, Vec<PriceItem>> = BTreeMap::new();
        for v in missing {
            let made = saved
                .variants
                .iter()
                .find(|x| Some(&x.sku) == v.sku.as_ref());
            let id = made.ok_or(Error::NotFound)?.id;
            for (list, amount) in &v.prices {
                prices.entry(*list).or_default().push(item(id, *amount));
            }
            self.first_stock(tx, id, v).await?;
            self.remember(tx, v, id).await?;
        }
        self.write_prices(tx, prices).await
    }
}

fn variants_note(product: &Product) -> &'static str {
    if product.variants.is_empty() {
        "nothing_to_sell"
    } else {
        "too_many_variants"
    }
}

fn path_key(above: &str, name: &str) -> String {
    let name = name.trim().to_lowercase();
    if above.is_empty() {
        name
    } else {
        format!("{above} > {name}")
    }
}

fn item(variant_id: Uuid, amount_minor: i64) -> PriceItem {
    PriceItem {
        variant_id,
        amount_minor,
        compare_at_minor: None,
    }
}

fn stock(
    stock: Option<&Stock>,
    codes: &mut BTreeSet<&'static str>,
) -> (Option<i32>, LevelSettings) {
    let settings = |track| LevelSettings {
        track,
        allow_backorder: track && stock.is_some_and(|s| s.sell_when_out),
    };
    let pieces = match stock.map(|s| s.tracking) {
        Some(Tracking::Untracked) => return (None, settings(false)),
        Some(Tracking::Tracked(n)) => {
            if n.whole().is_none() {
                codes.insert("stock_fraction");
            }
            n.whole().or_else(|| {
                let text = n.to_string();
                text.split('.').next()?.parse().ok()
            })
        }
        Some(Tracking::Shared(_)) => {
            codes.insert("stock_shared");
            None
        }
        Some(Tracking::Unknown) | None => {
            codes.insert("stock_unknown");
            None
        }
    };
    let pieces = pieces.map(|n| n.clamp(0, i64::from(MAX_QUANTITY)));
    (pieces.and_then(|n| i32::try_from(n).ok()), settings(true))
}
