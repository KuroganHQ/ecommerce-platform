use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::queue::{self, NewJob};
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::claims::{self, ToCheck};
use super::fields::EntityType;
use super::marks::{self, NewMark};
use super::proposals::{ProposalStatus, fail, sanitize_generated};
use super::{Ai, Call, CallError, Outcome, prompts, safe_text};
use crate::audit;
use crate::catalog::products::{self, ProductInput, ProductTranslation, VariantInput};
use crate::catalog::{I18n, check_text};
use crate::feeds::slugify;
use crate::home::sections::HomeSectionKind;
use crate::home::sections::{ImageSide, MAX_BUTTON, MAX_HEADING, MAX_PARAGRAPHS, MAX_TEXT};
use crate::home::{self, HERO_LIMITS, HomeHero, HomeSection};
use crate::markets::invalid;
use crate::themes;
use crate::themes::look::{self, SHIPPED_OR_SYSTEM_FONTS};
use crate::themes::presets::{self, Choices};

pub const JOB: &str = "ai.shop_start";
pub const FEATURE: &str = "shop_start";
pub const MAX_PRODUCTS: usize = 3;
const CODE: &str = "invalid_shop_start";
const MAX_SECTIONS: usize = 3;
const COLORS: [&str; 5] = [
    "identity",
    "identity-ink",
    "identity-wash",
    "buy",
    "buy-hover",
];
const NAME_ATTEMPTS: usize = 20;
const LOST_AFTER_MINUTES: i32 = 15;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewShopStart {
    /// What the shop sells and to whom, 10-1500 characters.
    pub description: String,
    /// Names of real products, at most 3 different ones of 1-200 characters.
    #[serde(default)]
    pub products: Vec<String>,
}

impl NewShopStart {
    fn cleaned(&self) -> Result<Self, Error> {
        let cleaned = Self {
            description: crate::reviews::plain_text(&self.description, true)
                .trim()
                .to_owned(),
            products: self
                .products
                .iter()
                .map(|name| crate::reviews::plain_text(name, false))
                .collect(),
        };
        check_text("description", CODE, &cleaned.description, 10, 1500)
            .map_err(|e| e.in_field("description"))?;
        for name in &cleaned.products {
            check_text("product name", CODE, name, 1, 200).map_err(|e| e.in_field("products"))?;
        }
        let different: BTreeSet<_> = cleaned.products.iter().map(|n| n.to_lowercase()).collect();
        if cleaned.products.len() > MAX_PRODUCTS || different.len() != cleaned.products.len() {
            return Err(
                invalid(CODE, format!("at most {MAX_PRODUCTS} different products"))
                    .in_field("products"),
            );
        }
        Ok(cleaned)
    }
}

/// A theme of the gallery with colours and fonts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct StartTheme {
    /// `key` of the theme in `GET /admin/v1/themes/presets`.
    pub preset: String,
    /// Colours and fonts that differ from the theme's own, in the groups `colors` and `fonts`.
    #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
    pub look: Value,
    pub approved: Option<ApprovedTheme>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ApprovedTheme {
    /// The theme version that is built and then waits to be published; null when the shop had the
    /// theme already, and the colours and fonts are live.
    pub revision_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StartHome {
    /// A text that is left out is the built-in one.
    pub hero: HomeHero,
    /// The sections the page gets besides the standard ones.
    pub sections: Vec<HomeSection>,
    /// Sentences about something customers rely on, to be read with extra care.
    pub to_check: Vec<ToCheck>,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StartProduct {
    /// As the owner wrote it.
    pub name: String,
    /// Of the texts.
    pub language: String,
    pub short_description: String,
    pub description_html: String,
    /// Sentences about something customers rely on, to be read with extra care.
    pub to_check: Vec<ToCheck>,
    /// The draft made from it.
    pub product_id: Option<Uuid>,
}

impl StartProduct {
    fn has_texts(&self) -> bool {
        !(self.short_description.is_empty() && self.description_html.is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Parts {
    theme: Option<StartTheme>,
    home: Option<StartHome>,
    products: Vec<StartProduct>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ShopStart {
    pub id: Uuid,
    /// `pending`, `ready` or `failed`.
    pub status: ProposalStatus,
    pub input: NewShopStart,
    /// Null when nothing usable was proposed.
    pub theme: Option<StartTheme>,
    /// Null when nothing usable was proposed.
    pub home: Option<StartHome>,
    /// In the order of the names.
    pub products: Vec<StartProduct>,
    /// Sentences with a number the owner did not write were taken out.
    pub numbers_removed: bool,
    /// `ai_quota_exceeded`, `ai_unavailable`, `ai_refused` or `ai_invalid_output`.
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "part", rename_all = "snake_case", deny_unknown_fields)]
#[schema(as = ShopStartPart)]
pub enum Part {
    /// Prepares a version of the theme, or publishes the colours and fonts of the theme the shop
    /// already has.
    Theme {
        /// Take the colours and fonts too.
        with_look: bool,
        /// Take over the colours and fonts the shop has.
        #[serde(default)]
        replace: bool,
    },
    /// Publishes the home page.
    Home {
        /// Take over the home page the shop has, with its draft.
        #[serde(default)]
        replace: bool,
        /// The owner has checked the texts and answers for them.
        #[serde(default)]
        texts_checked: bool,
    },
    /// Creates a draft of the product at this place of `products`, from 0.
    Product {
        number: usize,
        /// The owner has checked the texts and answers for them; not needed without a text.
        #[serde(default)]
        texts_checked: bool,
    },
}

fn internal(e: serde_json::Error) -> Error {
    Error::Internal(e.to_string())
}

fn has_content(what: &str) -> Error {
    Error::Conflict {
        code: "shop_has_content",
        detail: format!("the shop has {what} of its own; send replace to take it over"),
    }
}

fn texts_not_checked() -> Error {
    invalid(
        "texts_not_checked",
        "the owner has to confirm having checked the texts of this part",
    )
}

async fn lock(tx: &mut TenantTx) -> Result<(), Error> {
    let tenant = tx.tenant_id();
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('shop_start:' || $1::uuid::text, 0))",
        tenant
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn create(
    tx: &mut TenantTx,
    ai: &Ai,
    actor: &str,
    input: &NewShopStart,
) -> Result<ShopStart, Error> {
    let input = input.cleaned()?;
    lock(tx).await?;
    if let Some(open) = current(tx).await?
        && (open.status == ProposalStatus::Pending
            || (open.status == ProposalStatus::Ready && open.input == input))
    {
        return Ok(open);
    }
    super::ensure_quota(tx, ai).await?;
    sqlx::query!(
        "UPDATE ai_proposals SET status = 'discarded', updated_at = now()
         WHERE kind = 'shop_start' AND status <> 'discarded'"
    )
    .execute(&mut **tx)
    .await?;
    let id = crate::id::new_id();
    let tenant = tx.tenant_id();
    sqlx::query!(
        "INSERT INTO ai_proposals (id, tenant_id, kind, entity_type, entity_id, params, created_by)
         VALUES ($1, $2, 'shop_start', 'shop', $3, $4, $5)",
        id,
        tenant,
        tenant.to_string(),
        serde_json::to_value(&input).map_err(internal)?,
        actor
    )
    .execute(&mut **tx)
    .await?;
    let mut job = NewJob::new(JOB, json!({ "proposal_id": id }));
    job.queue = super::alt_text::QUEUE;
    job.tenant_id = Some(tenant);
    job.max_attempts = 3;
    job.idempotency_key = Some(format!("{JOB}:{id}"));
    queue::enqueue(&mut **tx, &job).await?;
    current(tx).await?.ok_or(Error::NotFound)
}

pub async fn current(tx: &mut TenantTx) -> Result<Option<ShopStart>, Error> {
    let Some(r) = sqlx::query!(
        r#"SELECT id, params, status, changes, warnings, error, created_at,
                  status = 'pending' AND created_at < now() - make_interval(mins => $1) AS "lost!"
           FROM ai_proposals
           WHERE kind = 'shop_start' AND status <> 'discarded' ORDER BY id DESC LIMIT 1"#,
        LOST_AFTER_MINUTES
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(None);
    };
    let parts = parts_of(r.changes)?;
    Ok(Some(ShopStart {
        id: r.id,
        status: if r.lost {
            ProposalStatus::Failed
        } else {
            ProposalStatus::parse(&r.status)
        },
        input: serde_json::from_value(r.params).map_err(internal)?,
        theme: parts.theme,
        home: parts.home,
        products: parts.products,
        numbers_removed: r.warnings != json!([]),
        error: r.error.or_else(|| r.lost.then(|| "ai_unavailable".into())),
        created_at: r.created_at,
    }))
}

fn parts_of(changes: Value) -> Result<Parts, Error> {
    let stored: Vec<Parts> = serde_json::from_value(changes).map_err(internal)?;
    Ok(stored.into_iter().next().unwrap_or_default())
}

pub async fn approve(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
    id: Uuid,
    part: Part,
) -> Result<ShopStart, Error> {
    let row = sqlx::query!(
        "SELECT status, changes, model FROM ai_proposals
         WHERE id = $1 AND kind = 'shop_start' FOR UPDATE",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    if row.status != "ready" {
        return Err(Error::Conflict {
            code: "proposal_not_ready",
            detail: format!("the proposal is {}", row.status),
        });
    }
    let mut parts = parts_of(row.changes)?;
    let changed = match part {
        Part::Theme { with_look, replace } => {
            let theme = parts.theme.as_mut().ok_or(Error::NotFound)?;
            approve_theme(tx, storage, actor, theme, with_look, replace).await?
        }
        Part::Home {
            replace,
            texts_checked,
        } => {
            let start = parts.home.as_mut().ok_or(Error::NotFound)?;
            if start.approved {
                false
            } else if !texts_checked {
                return Err(texts_not_checked());
            } else {
                home::lock(tx).await?;
                if !replace && home::has_own_page(tx).await? {
                    return Err(has_content("a home page"));
                }
                home::publish_first(tx, actor, start.hero.clone(), start.sections.clone()).await?;
                start.approved = true;
                true
            }
        }
        Part::Product {
            number,
            texts_checked,
        } => {
            let product = parts.products.get_mut(number).ok_or(Error::NotFound)?;
            if product.product_id.is_some() {
                false
            } else if !texts_checked && product.has_texts() {
                return Err(texts_not_checked());
            } else {
                let model = row.model.unwrap_or_default();
                product.product_id = Some(create_draft(tx, actor, id, &model, product).await?);
                true
            }
        }
    };
    if changed {
        sqlx::query!(
            "UPDATE ai_proposals SET changes = $2, updated_at = now() WHERE id = $1",
            id,
            json!([parts])
        )
        .execute(&mut **tx)
        .await?;
        audit::record(
            tx,
            actor,
            "ai.proposal.accepted",
            "ai_proposal",
            Some(&id.to_string()),
            &json!({ "kind": FEATURE, "approved": part }),
        )
        .await?;
    }
    current(tx).await?.ok_or(Error::NotFound)
}

async fn approve_theme(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
    theme: &mut StartTheme,
    with_look: bool,
    replace: bool,
) -> Result<bool, Error> {
    look::lock_active(tx).await?;
    if let Some(approved) = &theme.approved {
        let usable = match approved.revision_id {
            Some(revision) => themes::still_usable(tx, revision).await?,
            None => true,
        };
        if usable {
            return Ok(false);
        }
    }
    let own = if with_look {
        theme.look.clone()
    } else {
        json!({})
    };
    let shown = presets::choices(tx, storage).await?;
    if own != json!({}) && !replace && shown.as_ref().is_some_and(|c| c.own_look) {
        return Err(has_content("colours and fonts"));
    }
    let revision_id = if shown.is_some_and(|c| c.current == theme.preset) {
        if own != json!({}) {
            look::publish_changed(tx, actor, &own).await?;
        }
        None
    } else {
        let made = themes::switch_preset(tx, storage, actor, &theme.preset, &own).await?;
        Some(made.id)
    };
    theme.approved = Some(ApprovedTheme { revision_id });
    Ok(true)
}

async fn main_language(tx: &mut TenantTx) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT default_locale FROM markets ORDER BY is_default DESC, created_at LIMIT 1"
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn create_draft(
    tx: &mut TenantTx,
    actor: &str,
    proposal: Uuid,
    model: &str,
    start: &StartProduct,
) -> Result<Uuid, Error> {
    let locale = start.language.clone();
    let slug = match slugify(&start.name, 190) {
        slug if slug.is_empty() => "product".to_owned(),
        slug => slug,
    };
    let sku = slug.chars().take(20).collect::<String>();
    let sku = sku.trim_end_matches('-').to_uppercase();
    let suffixes = (1..=NAME_ATTEMPTS).map(|n| match n {
        1 => String::new(),
        n => format!("-{n}"),
    });
    let names: Vec<(String, String)> = suffixes
        .map(|suffix| (format!("{slug}{suffix}"), format!("{sku}{suffix}")))
        .collect();
    let (slugs, skus): (Vec<_>, Vec<_>) = names.iter().cloned().unzip();
    let used = sqlx::query_scalar!(
        r#"SELECT slug AS "used!" FROM product_translations WHERE locale = $1 AND slug = ANY($2)
           UNION ALL SELECT sku FROM variants WHERE sku = ANY($3)"#,
        locale,
        &slugs,
        &skus
    )
    .fetch_all(&mut **tx)
    .await?;
    let (slug, sku) = names
        .into_iter()
        .find(|(slug, sku)| !used.contains(slug) && !used.contains(sku))
        .ok_or_else(|| Error::Conflict {
            code: "slug_taken",
            detail: "the shop has too many products of this name".into(),
        })?;
    let input = ProductInput {
        translations: vec![ProductTranslation {
            locale: locale.clone(),
            name: start.name.clone(),
            slug,
            description_html: start.description_html.clone(),
            short_description: start.short_description.clone(),
            ..Default::default()
        }],
        variants: vec![VariantInput {
            sku,
            is_default: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let product = products::create(tx, actor, &input).await?;
    let saved = product.translations.first();
    let texts = saved.map(|t| {
        [
            ("description_html", &t.description_html),
            ("short_description", &t.short_description),
        ]
    });
    for (field, text) in texts.into_iter().flatten().filter(|(_, t)| !t.is_empty()) {
        marks::record(
            tx,
            EntityType::Product,
            &product.id.to_string(),
            &NewMark {
                locale: &locale,
                field,
                value: &json!(text),
                feature: FEATURE,
                model,
                proposal_id: Some(proposal),
                accepted_by: actor,
            },
        )
        .await?;
    }
    Ok(product.id)
}

fn no_market() -> Error {
    Error::Conflict {
        code: "no_market",
        detail: "the shop has no market to write for".into(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    colors: Vec<SaidValue>,
    #[serde(default)]
    fonts: Vec<SaidValue>,
    home: Vec<SaidHome>,
    products: Vec<SaidProduct>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaidValue {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaidHome {
    language: String,
    title: String,
    subtitle: String,
    button: String,
    sections: Vec<SaidSection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaidSection {
    heading: String,
    paragraphs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaidProduct {
    number: usize,
    short_description: String,
    paragraphs: Vec<String>,
    points: Vec<String>,
}

struct Shop {
    input: NewShopStart,
    actor: String,
    name: String,
    languages: Vec<String>,
    main: String,
    themes: Option<Choices>,
}

impl Shop {
    async fn load(
        db: &PgPool,
        storage: &Storage,
        tenant: Uuid,
        id: Uuid,
    ) -> Result<Option<Self>, Error> {
        let mut tx = tenant_tx(db, tenant).await?;
        let row = sqlx::query!(
            "SELECT p.params, p.status, p.created_by, t.name FROM ai_proposals p
             JOIN platform.tenants t ON t.id = p.tenant_id
             WHERE p.id = $1 AND p.kind = 'shop_start'",
            id
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
        if row.status != "pending" {
            return Ok(None);
        }
        let shop = Self {
            input: serde_json::from_value(row.params).map_err(internal)?,
            actor: row.created_by,
            name: row.name,
            languages: super::market_locales(&mut tx).await?,
            main: main_language(&mut tx).await?.ok_or_else(no_market)?,
            themes: presets::choices(&mut tx, storage).await?,
        };
        tx.commit().await?;
        Ok(Some(shop))
    }

    fn described(&self) -> Value {
        let themes: Vec<Value> = self
            .themes
            .iter()
            .flat_map(Choices::list)
            .map(|(key, audience, tokens)| {
                let colors = tokens["colors"].as_object().into_iter().flatten();
                let shown: Map<String, Value> = colors
                    .filter(|(name, _)| *name == "background" || COLORS.contains(&name.as_str()))
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                json!({ "key": key, "for": audience, "colors": shown, "fonts": tokens["fonts"] })
            })
            .collect();
        let named = self.input.products.iter().enumerate();
        json!({
            "description": self.input.description,
            "products": named.map(|(at, name)| json!({ "number": at + 1, "name": name })).collect::<Vec<_>>(),
            "shop_name": self.name,
            "languages": self.languages,
            "main_language": self.main,
            "themes": themes,
            "font_choices": if themes.is_empty() { vec![] } else { self.fonts() },
        })
    }

    fn fonts(&self) -> Vec<&str> {
        let own = self.themes.iter().flat_map(Choices::list);
        let own = own.flat_map(|(_, _, tokens)| tokens["fonts"].as_object().into_iter().flatten());
        let all = own.filter_map(|(_, font)| font.as_str());
        let all: BTreeSet<&str> = all.chain(SHIPPED_OR_SYSTEM_FONTS).collect();
        all.into_iter().collect()
    }

    fn schema(&self) -> Value {
        let keys: Vec<&str> = self
            .themes
            .iter()
            .flat_map(Choices::list)
            .map(|t| t.0)
            .collect();
        let languages: Vec<&str> = self.languages.iter().map(String::as_str).collect();
        prompts::shop_start_schema(&keys, &COLORS, &self.fonts(), &languages)
    }

    fn take(&self, said: Said) -> Result<(Parts, bool), CallError> {
        let own = format!(
            "{}\n{}",
            self.input.description,
            self.input.products.join("\n")
        );
        let mut removed = false;
        let parts = Parts {
            theme: self.theme(&said),
            home: self.home(&own, said.home, &mut removed)?,
            products: self.products(&own, said.products, &mut removed),
        };
        if parts.theme.is_none() && parts.home.is_none() && parts.products.is_empty() {
            return Err(CallError::output("nothing of the proposal can be used"));
        }
        Ok((parts, removed))
    }

    fn theme(&self, said: &Said) -> Option<StartTheme> {
        let preset = said.theme.clone()?;
        let group = |values: &[SaidValue], known: &[&str]| -> Map<String, Value> {
            let known = values.iter().filter(|v| known.contains(&v.name.as_str()));
            known
                .map(|v| (v.name.clone(), json!(v.value.trim())))
                .collect()
        };
        let wanted = json!({
            "colors": group(&said.colors, &COLORS),
            "fonts": group(&said.fonts, &["display", "sans"]),
        });
        let look = self.themes.as_ref()?.fitting(&preset, &wanted)?;
        Some(StartTheme {
            preset,
            look,
            approved: None,
        })
    }

    fn home(
        &self,
        own: &str,
        said: Vec<SaidHome>,
        removed: &mut bool,
    ) -> Result<Option<StartHome>, CallError> {
        let count = said.len();
        let pages: BTreeMap<String, SaidHome> =
            said.into_iter().map(|h| (h.language.clone(), h)).collect();
        if count != pages.len() || !self.languages.iter().eq(pages.keys()) {
            return Err(CallError::output("the home page is not in every language"));
        }
        let mut in_all = |max: usize, text: &dyn Fn(&SaidHome) -> Option<&str>| -> Option<I18n> {
            let texts = pages.iter().map(|(language, page)| {
                let kept = claims::with_own_numbers(own, text(page)?, removed);
                let safe = safe_text(&kept, 1..=max, "a text").ok()?;
                Some((language.clone(), safe))
            });
            texts.collect()
        };
        let hero = HomeHero {
            title: in_all(HERO_LIMITS.title, &|p| Some(&p.title)),
            subtitle: in_all(HERO_LIMITS.subtitle, &|p| Some(&p.subtitle)),
            cta: in_all(HERO_LIMITS.cta.min(MAX_BUTTON), &|p| Some(&p.button)),
            image: None,
        };
        let mut sections = Vec::new();
        for at in 0..MAX_SECTIONS {
            let heading = in_all(MAX_HEADING, &|p| Some(&p.sections.get(at)?.heading));
            let mut text = I18n::new();
            for paragraph in 0..MAX_PARAGRAPHS {
                let said = in_all(MAX_TEXT, &|p| {
                    let section = p.sections.get(at)?;
                    section.paragraphs.get(paragraph).map(String::as_str)
                });
                for (language, more) in said.into_iter().flatten() {
                    let text: &mut String = text.entry(language).or_default();
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&more);
                }
            }
            let Some(heading) = heading.filter(|_| !text.is_empty()) else {
                continue;
            };
            let kind = HomeSectionKind::TextPicture {
                heading,
                text,
                image: None,
                image_side: ImageSide::default(),
                button: None,
            };
            if kind.check().is_ok() {
                sections.push(HomeSection::new(&format!("s-start{}", at + 1), kind));
            }
        }
        let empty = hero == HomeHero::default() && sections.is_empty();
        let below = sections.iter().flat_map(|s: &HomeSection| match &s.kind {
            HomeSectionKind::TextPicture { heading, text, .. } => vec![heading, text],
            _ => vec![],
        });
        let texts = [&hero.title, &hero.subtitle, &hero.cta];
        let to_check = claims::to_check(texts.into_iter().flatten().chain(below).flatten());
        Ok((!empty).then_some(StartHome {
            hero,
            sections,
            to_check,
            approved: false,
        }))
    }

    fn products(&self, own: &str, said: Vec<SaidProduct>, removed: &mut bool) -> Vec<StartProduct> {
        let named = self.input.products.iter().enumerate();
        named
            .map(|(at, name)| {
                let mut texts = Vec::new();
                let mut safe = |text: &str, max: usize| {
                    let kept = claims::with_own_numbers(own, text, removed);
                    let safe = safe_text(&kept, 1..=max, "a text").ok()?;
                    texts.push(safe.clone());
                    Some(safe)
                };
                let said = said.iter().find(|s| s.number == at + 1);
                let short = said.and_then(|s| safe(&s.short_description, 500));
                let mut html = String::new();
                let escaped = |text: String| text.replace('&', "&amp;").replace('>', "&gt;");
                for text in said.iter().flat_map(|s| &s.paragraphs).take(4) {
                    if let Some(text) = safe(text, 1500) {
                        html.push_str(&format!("<p>{}</p>", escaped(text)));
                    }
                }
                let points = said.iter().flat_map(|s| &s.points).take(8);
                let points: String = points
                    .filter_map(|text| safe(text, 200))
                    .map(|text| format!("<li>{}</li>", escaped(text)))
                    .collect();
                if !points.is_empty() {
                    html.push_str(&format!("<ul>{points}</ul>"));
                }
                StartProduct {
                    name: name.clone(),
                    language: self.main.clone(),
                    short_description: short.unwrap_or_default(),
                    description_html: sanitize_generated(&html),
                    to_check: claims::to_check(texts.iter().map(|text| (&self.main, text))),
                    product_id: None,
                }
            })
            .collect()
    }
}

pub async fn run(
    db: &PgPool,
    storage: &Storage,
    ai: &Ai,
    tenant: Uuid,
    id: Uuid,
    last_attempt: bool,
) -> Result<Outcome, Error> {
    let shop = match Shop::load(db, storage, tenant, id).await {
        Ok(Some(shop)) => shop,
        Ok(None) => return Ok(Outcome::Done),
        Err(e) if last_attempt => {
            fail(db, tenant, id, e.code()).await?;
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    match write(db, ai, tenant, &shop).await {
        Ok((parts, removed, model)) => {
            let mut tx = tenant_tx(db, tenant).await?;
            sqlx::query!(
                "UPDATE ai_proposals SET status = 'ready', changes = $2, warnings = $3, model = $4,
                        updated_at = now()
                 WHERE id = $1 AND status = 'pending'",
                id,
                json!([parts]),
                if removed {
                    json!(["numbers_removed"])
                } else {
                    json!([])
                },
                model
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(Outcome::Done)
        }
        Err(e) if e.retryable() && !last_attempt => Ok(Outcome::Retry(e.to_string())),
        Err(e) => {
            tracing::warn!(proposal = %id, code = e.code(), error = %e, "no first version of a shop");
            fail(db, tenant, id, e.code()).await?;
            Ok(Outcome::Done)
        }
    }
}

async fn write(
    db: &PgPool,
    ai: &Ai,
    tenant: Uuid,
    shop: &Shop,
) -> Result<(Parts, bool, String), CallError> {
    let call = Call {
        feature: FEATURE,
        system: prompts::SHOP_START_SYSTEM,
        task: "Prepare the first version of the shop.",
        data: &shop.described(),
        schema: &shop.schema(),
        max_tokens: 12_000,
        image: None,
    };
    let (output, model) = super::call(db, ai, tenant, &shop.actor, &call).await?;
    let (parts, removed) = shop.take(super::parse(output)?)?;
    Ok((parts, removed, model))
}
