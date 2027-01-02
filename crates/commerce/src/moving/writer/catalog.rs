//! Categories and products with their prices and stock.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{Done, Mapped, Outcome, Wanted, Writer, cut, cut_opt, distinct, exists};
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
    Category, CategoryRef, Product, Record, Stock, Text, Tracking, Vat, Visibility,
};
use crate::moving::report::PartReport;
use crate::pricing::cart::MAX_AMOUNT;
use crate::pricing::{self, PriceItem, PriceUpsert};

const MAX_PARAMETERS: usize = 100;
const MAX_CATEGORIES: usize = 50;

/// What the move last wrote to a variant, to tell it from what the merchant changed.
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
    stock: i32,
    settings: LevelSettings,
    picture: Option<usize>,
}

struct Planned {
    variants: Vec<PlannedVariant>,
    /// VAT category in the market's country when it is not the standard one.
    vat: Option<String>,
    publish: bool,
    out: Outcome,
}

fn code(text: &str, fallback: &str) -> String {
    let c = slugify(text, 60);
    if c.is_empty() { fallback.to_owned() } else { c }
}

fn i18n(locale: &str, text: &str, max: usize) -> I18n {
    I18n::from([(locale.to_owned(), cut(text, max))])
}

/// A code `taken` does not hold yet.
fn free_code(base: String, taken: &[&str]) -> String {
    std::iter::once(base.clone())
        .chain((2..1000).map(|n| format!("{base}-{n}")))
        .find(|c| !taken.contains(&c.as_str()))
        .unwrap_or(base)
}

/// The options of a product and the value codes of each variant. Names and values that do not
/// tell the variants apart become one option with a name for each.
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

/// The code of a value of `option`, which gets the value when it lacks it.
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
    /// Whether a product goes on sale when it arrives. The limit of active products of the plan
    /// (SHOP-307) belongs here and only here: a product that does not fit arrives as a draft.
    async fn status_on_arrival(
        &self,
        _tx: &mut TenantTx,
        publish: bool,
    ) -> Result<ProductStatus, Error> {
        Ok(if publish {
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
        records: &[&Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        let products: Vec<(&Record, &Product)> = records
            .iter()
            .filter_map(|r| match &r.data {
                crate::moving::record::Data::Product(p) => Some((*r, p)),
                _ => None,
            })
            .collect();
        let skus: Vec<String> = products
            .iter()
            .flat_map(|(_, p)| p.variants.iter().filter_map(|v| v.sku.clone()))
            .collect();
        let owners: HashMap<String, Uuid> = sqlx::query!(
            "SELECT sku, product_id FROM variants WHERE sku = ANY($1)",
            &skus
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.sku, r.product_id))
        .collect();
        for (record, product) in products {
            if product.variants.is_empty() || product.variants.len() > MAX_VARIANTS {
                part.left_out += 1;
                part.note(variants_note(product), &super::name(record));
                continue;
            }
            let here: HashSet<Uuid> = product
                .variants
                .iter()
                .filter_map(|v| owners.get(v.sku.as_ref()?).copied())
                .collect();
            let planned = self.plan(record, product);
            let mut out = match here.len() {
                0 => Outcome {
                    done: Done::Created,
                    active: planned.publish,
                    pictures: u32::try_from(product.pictures.len()).unwrap_or(0),
                    notes: planned.out.notes,
                },
                1 => Outcome::of(Done::Adopted),
                _ => Outcome::left_out("sku_of_several", super::name(record)),
            };
            if here.is_empty() && product.pictures.is_empty() {
                out.note("no_picture", super::name(record));
            }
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

    /// Clean texts of an entity; the first is in the shop's main language. Pictures in them are
    /// returned per language.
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

    /// A category with this name directly under `parent`, and its slug.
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

    /// The category products name by its path. Missing levels are created, a hidden one is not.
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

    /// A code for something the old shop sells without one, in capitals from its name.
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

    pub(super) async fn product(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        product: &Product,
    ) -> Result<Outcome, Error> {
        let title = super::name(record);
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "product", &record.id).await?
        {
            return if exists(tx, "product", id).await? {
                self.again(tx, record, product, id, Done::Same).await
            } else {
                Ok(Outcome::left_out("deleted_here", title))
            };
        }
        if product.variants.is_empty() || product.variants.len() > MAX_VARIANTS {
            return Ok(Outcome::left_out(variants_note(product), title));
        }
        // The same things under another id of the product, as another export of the shop has it.
        let mut ours = BTreeSet::new();
        for v in &product.variants {
            if let Some(id) = self.target(tx, "variant", &v.id).await? {
                let product =
                    sqlx::query_scalar!("SELECT product_id FROM variants WHERE id = $1", id);
                ours.insert(product.fetch_one(&mut **tx).await?);
            }
        }
        let skus: Vec<String> = product
            .variants
            .iter()
            .filter_map(|v| v.sku.clone())
            .collect();
        let owners: BTreeSet<Uuid> = sqlx::query_scalar!(
            r#"SELECT DISTINCT product_id AS "id!" FROM variants WHERE sku = ANY($1)"#,
            &skus
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .collect();
        let (known, done) = match (ours.len(), owners.len()) {
            (1, _) => (ours.first().copied(), Done::Same),
            (0, 0) => (None, Done::Created),
            (0, 1) => (owners.first().copied(), Done::Adopted),
            _ => return Ok(Outcome::left_out("sku_of_several", title)),
        };
        let Some(id) = known else {
            return self.new_product(tx, record, product).await;
        };
        if done == Done::Adopted {
            let other = sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT 1 FROM move_mappings
                                  WHERE source_id = $1 AND kind = 'product' AND entity_id = $2)
                   AS "taken!""#,
                self.source_id,
                id
            )
            .fetch_one(&mut **tx)
            .await?;
            if other {
                return Ok(Outcome::left_out("sku_taken", title));
            }
        }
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
        if v.stock != 0 {
            self.set_stock(tx, id, v.stock).await?;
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
            stock: Some(v.stock),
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

    /// A product that is here already: new variants join it; a price or a stock number changes
    /// only when it still is the one the move wrote.
    async fn again(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        product: &Product,
        id: Uuid,
        done: Done,
    ) -> Result<Outcome, Error> {
        sqlx::query!("SELECT id FROM products WHERE id = $1 FOR UPDATE", id)
            .fetch_optional(&mut **tx)
            .await?;
        let title = super::name(record);
        let planned = self.plan(record, product);
        let mut out = Outcome::of(done);
        let here = products::get(tx, id).await?;
        if product.visibility != Visibility::Public && here.status == ProductStatus::Active {
            out.note("hidden_there", title.as_str());
        }
        let by_sku: HashMap<&str, Uuid> = here
            .variants
            .iter()
            .map(|v| (v.sku.as_str(), v.id))
            .collect();
        let mut prices: BTreeMap<Uuid, Vec<PriceItem>> = BTreeMap::new();
        let mut missing = Vec::new();
        for v in &planned.variants {
            let at = v.sku.clone().unwrap_or_else(|| title.clone());
            let known = self.mapped(tx, "variant", &v.id).await?;
            let (variant, mut wrote) = match known {
                Some(Mapped {
                    entity: Some(variant),
                    wrote,
                }) => {
                    if !here.variants.iter().any(|h| h.id == variant) {
                        out.note("deleted_here", at);
                        continue;
                    }
                    (variant, serde_json::from_value(wrote).unwrap_or_default())
                }
                _ => match v.sku.as_deref().and_then(|s| by_sku.get(s)) {
                    Some(variant) => (*variant, Wrote::default()),
                    None => {
                        missing.push(v);
                        continue;
                    }
                },
            };
            let now: HashMap<Uuid, (i64, Option<i64>)> = sqlx::query!(
                "SELECT price_list_id, amount_minor, compare_at_minor FROM variant_prices
                 WHERE variant_id = $1",
                variant
            )
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(|r| (r.price_list_id, (r.amount_minor, r.compare_at_minor)))
            .collect();
            for (list, amount) in &v.prices {
                let (last, now) = (wrote.prices.get(list), now.get(list));
                let write = match (last, now) {
                    (None, None) => true,
                    (None, Some(_)) => false,
                    (Some(last), _) if last == amount => false,
                    (Some(last), Some((now, crossed))) => {
                        now == last && crossed.is_none_or(|c| c > *amount)
                    }
                    (Some(_), None) => false,
                };
                if write {
                    prices
                        .entry(*list)
                        .or_default()
                        .push(item(variant, *amount));
                    wrote.prices.insert(*list, *amount);
                } else if last.is_some_and(|l| l != amount) {
                    out.note("price_kept", at.as_str());
                }
            }
            if let Some(last) = wrote.stock.filter(|last| *last != v.stock) {
                let level = inventory::get(tx, variant).await?;
                if level.on_hand == last && level.reserved == 0 {
                    self.set_stock(tx, variant, v.stock).await?;
                    wrote.stock = Some(v.stock);
                    out.done = Done::Updated;
                } else {
                    out.note("stock_kept", at.as_str());
                }
            }
            let wrote = serde_json::to_value(wrote).map_err(internal)?;
            self.map(tx, "variant", &v.id, Some(variant), &wrote)
                .await?;
        }
        if !prices.is_empty() {
            if done == Done::Same {
                out.done = Done::Updated;
            }
            self.write_prices(tx, prices).await?;
        }
        if !missing.is_empty() && self.add_variants(tx, product, here, &missing).await? {
            if done == Done::Same {
                out.done = Done::Updated;
            }
        } else if !missing.is_empty() {
            for v in &missing {
                let at = v.sku.clone().unwrap_or_else(|| title.clone());
                out.note("variant_not_added", at);
            }
        }
        if done == Done::Adopted {
            out.done = Done::Adopted;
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

    /// Joins variants the old shop has and we do not. `false` when its options are others.
    async fn add_variants(
        &self,
        tx: &mut TenantTx,
        product: &Product,
        here: products::Product,
        missing: &[&PlannedVariant],
    ) -> Result<bool, Error> {
        let locale = product
            .texts
            .first()
            .map_or(self.locale.as_str(), |t| t.locale.as_str());
        let mut input = products::product_input(&here);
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
        let Some(order) = order.filter(|o| !o.is_empty() && o.len() == product.options.len())
        else {
            return Ok(false);
        };
        let mut skus = Vec::new();
        for v in missing {
            let Some(sku) = &v.sku else {
                return Ok(false);
            };
            let mut option_values = BTreeMap::new();
            for (option, theirs) in input.options.iter_mut().zip(&order) {
                let Some(name) = v.values.get(*theirs).filter(|n| !n.trim().is_empty()) else {
                    return Ok(false);
                };
                option_values.insert(option.code.clone(), value_code(option, locale, name));
            }
            if input
                .variants
                .iter()
                .any(|x| x.option_values == option_values)
            {
                return Ok(false);
            }
            input.variants.push(VariantInput {
                id: None,
                sku: sku.clone(),
                ean: v.ean.clone(),
                option_values,
                weight_g: v.grams,
                is_default: false,
            });
            skus.push(sku.clone());
        }
        if input.validate().is_err() {
            return Ok(false);
        }
        let saved = products::replace(tx, &self.actor, here.id, &input).await?;
        let mut prices: BTreeMap<Uuid, Vec<PriceItem>> = BTreeMap::new();
        for (v, sku) in missing.iter().zip(&skus) {
            let id = saved.variants.iter().find(|x| x.sku == *sku).map(|x| x.id);
            let id = id.ok_or(Error::NotFound)?;
            for (list, amount) in &v.prices {
                prices.entry(*list).or_default().push(item(id, *amount));
            }
            self.first_stock(tx, id, v).await?;
            self.remember(tx, v, id).await?;
        }
        self.write_prices(tx, prices).await?;
        Ok(true)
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

/// Pieces on hand and how they are counted. What is not known is never sold as unlimited.
fn stock(stock: Option<&Stock>, codes: &mut BTreeSet<&'static str>) -> (i32, LevelSettings) {
    let settings = |track| LevelSettings {
        track,
        allow_backorder: track && stock.is_some_and(|s| s.sell_when_out),
    };
    let pieces = match stock.map(|s| s.tracking) {
        Some(Tracking::Untracked) => return (0, settings(false)),
        Some(Tracking::Tracked(n)) => {
            if n.whole().is_none() {
                codes.insert("stock_fraction");
            }
            // Down: half a piece cannot be sold.
            let whole = n.whole().or_else(|| {
                let text = n.to_string();
                text.split('.').next()?.parse().ok()
            });
            whole.unwrap_or(0)
        }
        Some(Tracking::Shared(_)) => {
            codes.insert("stock_shared");
            0
        }
        Some(Tracking::Unknown) | None => {
            codes.insert("stock_unknown");
            0
        }
    };
    let pieces = pieces.clamp(0, i64::from(MAX_QUANTITY));
    (i32::try_from(pieces).unwrap_or(0), settings(true))
}
