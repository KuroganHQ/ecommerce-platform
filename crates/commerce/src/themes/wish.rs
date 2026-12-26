use std::sync::LazyLock;
use std::time::Duration;

use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::ai_edit::valid_prompt;
use super::look::{self, Live};
use crate::ai::{self, Ai, Call, CallError};
use crate::home::{self, HomeSection, HomeText, Shown, TextPart};
use crate::storefront::pages::standard_hero;

pub const FEATURE: &str = "theme_wish";
const SYSTEM: &str = include_str!("wish.md");
const TASK: &str = "Sort the merchant's wish.";
const MAX_OUTPUT_TOKENS: u32 = 4_000;
const PATIENCE: Duration = Duration::from_secs(30);

static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let list = |fields: Value| {
        let required: Vec<&String> = fields
            .as_object()
            .into_iter()
            .flatten()
            .map(|f| f.0)
            .collect();
        json!({ "type": "array", "items": {
            "type": "object",
            "properties": fields,
            "required": required,
            "additionalProperties": false,
        }})
    };
    let text = json!({ "type": "string" });
    let value = list(json!({ "name": text, "value": text }));
    json!({
        "type": "object",
        "properties": {
            "answer": { "type": "string", "enum": ["changes", "needs_edit"] },
            "colors": value,
            "fonts": value,
            "corners": value,
            "texts": list(json!({
                "section": text,
                "part": { "type": "string", "enum": ["heading", "text", "button"] },
                "language": text,
                "text": text,
            })),
        },
        "required": ["answer", "colors", "fonts", "corners", "texts"],
        "additionalProperties": false,
    })
});

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiThemeNewWish)]
pub struct NewWish {
    /// What the merchant wants changed (1–4000 characters). It is not stored.
    pub wish: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(tag = "answer", rename_all = "snake_case")]
#[schema(as = AiThemeWishAnswer)]
pub enum WishAnswer {
    /// The look and home page forms can do it. Nothing is changed yet.
    Changes {
        /// Only the values that change, in the groups `colors`, `fonts` and `radius`. They can
        /// still make a pair of colours too hard to read, which publishing refuses.
        #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
        tokens: Value,
        texts: Vec<HomeText>,
    },
    /// The shop looks like that already.
    NoChange {},
    /// Only an AI edit of the theme can do it, or the wish is not clear enough.
    NeedsEdit {},
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sorted {
    Changes,
    NeedsEdit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewValue {
    name: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewText {
    section: String,
    part: TextPart,
    language: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    answer: Sorted,
    colors: Vec<NewValue>,
    fonts: Vec<NewValue>,
    corners: Vec<NewValue>,
    texts: Vec<NewText>,
}

struct Shop {
    live: Live,
    sections: Vec<HomeSection>,
    languages: Vec<String>,
}

impl Shop {
    async fn load(tx: &mut TenantTx) -> Result<Self, Error> {
        let live = look::live_look(tx).await?;
        let main =
            sqlx::query_scalar!("SELECT default_locale FROM markets ORDER BY created_at LIMIT 1")
                .fetch_optional(&mut **tx)
                .await?;
        let mut languages = ai::market_locales(tx).await?;
        languages.sort_by_key(|l| Some(l) != main.as_ref());

        let shown = super::supported_sections(tx, None).await?;
        let (hero, below) = home::page(tx, Shown::Live).await?;
        let sections = std::iter::once(HomeSection::hero(hero))
            .chain(below)
            .filter(|s| !s.hidden && shown.iter().any(|name| name == s.kind.name()))
            .collect();
        Ok(Self {
            live,
            sections,
            languages,
        })
    }

    async fn describe(&self, tx: &mut TenantTx, wish: &str) -> Result<Value, Error> {
        let standard = standard_hero(tx, &self.languages.iter().cloned().collect()).await?;
        let places: Vec<Value> = self
            .sections
            .iter()
            .flat_map(|s| s.text_places().into_iter().map(move |place| (s, place)))
            .map(|(section, (part, own))| {
                let built_in = match part {
                    _ if section.id != "hero" => None,
                    TextPart::Heading => standard.title.clone(),
                    TextPart::Text => standard.subtitle.clone(),
                    TextPart::Button => standard.cta.clone(),
                };
                json!({
                    "section": section.id,
                    "type": section.kind.name(),
                    "part": part,
                    "now": if own.is_empty() { built_in.unwrap_or_default() } else { own },
                })
            })
            .collect();
        let look = self.live.look();
        Ok(json!({
            "wish": wish,
            "colors": look["colors"],
            "fonts": look["fonts"],
            "font_choices": self.live.fonts(),
            "corners": look["radius"],
            "places": places,
            "languages": self.languages,
        }))
    }

    fn take(&self, wish: &str, said: Said) -> Option<(Value, Vec<HomeText>)> {
        let mut wanted = Map::new();
        for (group, values) in [
            ("colors", said.colors),
            ("fonts", said.fonts),
            ("radius", said.corners),
        ] {
            let mut new = Map::new();
            for NewValue { name, value } in values {
                if new.insert(name, json!(value.trim())).is_some() {
                    return None;
                }
            }
            wanted.insert(group.into(), Value::Object(new));
        }
        let tokens = self.live.changed(&Value::Object(wanted)).ok()?;

        let mut sections = self.sections.clone();
        let mut texts = Vec::new();
        for said in said.texts {
            let new = HomeText {
                section: said.section,
                part: said.part,
                locale: said.language,
                text: said.text.trim().to_owned(),
            };
            let section = sections.iter_mut().find(|s| s.id == new.section)?;
            if !self.languages.contains(&new.locale)
                || !squashed(wish).contains(&squashed(&new.text))
            {
                return None;
            }
            let changed = section.with_text(&new)?;
            if changed != *section {
                *section = changed;
                texts.push(new);
            }
        }
        Some((tokens, texts))
    }
}

fn squashed(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

async fn shows(storage: &Storage, live: &Live, tokens: &Value) -> bool {
    let Some(artifact) = live.artifact().filter(|_| *tokens != json!({})) else {
        return true;
    };
    match look::look_usage(storage, artifact, live.look()).await {
        Ok(usage) => {
            let changes = |value: &str| {
                value
                    .split_once('.')
                    .is_some_and(|(group, key)| tokens[group].get(key).is_some())
            };
            !usage.unused.iter().any(|value| changes(value))
                && !(usage.fixed_buy_label && changes("colors.buy"))
        }
        Err(error) => {
            tracing::warn!(%error, artifact, "look usage is not known");
            true
        }
    }
}

pub async fn answer(
    db: &PgPool,
    storage: &Storage,
    ai: &Ai,
    tenant: Uuid,
    actor: &str,
    input: &NewWish,
) -> Result<WishAnswer, Error> {
    let wish = valid_prompt(&input.wish)?;
    let mut tx = tenant_tx(db, tenant).await?;
    ai::ensure_quota(&mut tx, ai).await?;
    let shop = match Shop::load(&mut tx).await {
        Err(Error::Conflict {
            code: "no_look", ..
        }) => return Ok(WishAnswer::NeedsEdit {}),
        shop => shop?,
    };
    let data = shop.describe(&mut tx, wish).await?;
    tx.commit().await?;

    let call = Call {
        feature: FEATURE,
        system: SYSTEM,
        task: TASK,
        data: &data,
        schema: &SCHEMA,
        max_tokens: MAX_OUTPUT_TOKENS,
        image: None,
    };
    let said = tokio::time::timeout(PATIENCE, ai::call(db, ai, tenant, actor, &call)).await;
    let said = match said {
        Ok(Ok((output, _))) => ai::parse::<Said>(output),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(CallError::Unavailable("no answer in time".into())),
    };
    let taken = match said {
        Ok(said) if matches!(said.answer, Sorted::NeedsEdit) || said.is_empty() => None,
        Ok(said) => shop.take(wish, said),
        Err(CallError::Quota) => return Err(ai::quota_exceeded()),
        Err(CallError::Platform(e)) => return Err(e),
        Err(error) => {
            tracing::warn!(%tenant, code = error.code(), "a wish was not sorted");
            None
        }
    };
    Ok(match taken {
        Some((tokens, texts)) if tokens == json!({}) && texts.is_empty() => WishAnswer::NoChange {},
        Some((tokens, texts)) if shows(storage, &shop.live, &tokens).await => {
            WishAnswer::Changes { tokens, texts }
        }
        _ => WishAnswer::NeedsEdit {},
    })
}

impl Said {
    fn is_empty(&self) -> bool {
        self.colors.is_empty()
            && self.fonts.is_empty()
            && self.corners.is_empty()
            && self.texts.is_empty()
    }
}
