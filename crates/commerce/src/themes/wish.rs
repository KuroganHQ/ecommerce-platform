use std::ops::Range;
use std::sync::LazyLock;
use std::time::Duration;

use platform::Error;
use platform::db::{TenantTx, tenant_snapshot};
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::ai_edit::valid_prompt;
use super::direct::{DirectChange, ShopVersion, shop_changed};
use super::look::{self, Live};
use crate::ai::{self, Ai, Call, CallError};
use crate::home::{self, HomeSection, HomeText, Shown, TextPart};
use crate::storefront::pages::{HeroCopy, standard_hero};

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
    /// The change that still waits for the merchant; the wish goes on from it.
    pub waiting: Option<DirectChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(tag = "answer", rename_all = "snake_case")]
#[schema(as = AiThemeWishAnswer)]
pub enum WishAnswer {
    /// Publish it with `POST /themes/direct-changes`; it holds what was waiting too. Nothing is
    /// changed yet. A pair of colours can still be too hard to read, which publishing refuses.
    Changes(DirectChange),
    /// It looks like that already, in what waits or else in the shop.
    NoChange {},
    /// The wish takes back all that was waiting: the shop looks like that today.
    AsToday {},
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
    version: ShopVersion,
    live: Live,
    sections: Vec<HomeSection>,
    standard: HeroCopy,
    languages: Vec<String>,
    waiting: DirectChange,
}

impl Shop {
    async fn load(tx: &mut TenantTx, waiting: Option<&DirectChange>) -> Result<Self, Error> {
        let live = look::live_look(tx).await?;
        let version = ShopVersion::of(tx, &live).await?;
        if waiting.is_some_and(|w| w.made_for != version) {
            return Err(shop_changed());
        }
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
        let waiting = waiting.cloned().unwrap_or(DirectChange {
            made_for: version,
            tokens: json!({}),
            texts: Vec::new(),
        });
        Ok(Self {
            version,
            standard: standard_hero(tx, &languages.iter().cloned().collect()).await?,
            live,
            sections,
            languages,
            waiting,
        })
    }

    fn section_with(&self, id: &str, texts: &[HomeText]) -> Option<HomeSection> {
        let section = self.sections.iter().find(|s| s.id == id)?.clone();
        texts
            .iter()
            .filter(|text| text.section == id)
            .try_fold(section, |s, text| s.with_text(text, &self.standard))
    }

    fn describe(&self, wish: &str) -> Value {
        let places: Vec<Value> = self
            .sections
            .iter()
            .filter_map(|s| self.section_with(&s.id, &self.waiting.texts))
            .flat_map(|section| {
                let places = section.text_places(&self.standard).into_iter();
                places
                    .map(|(part, now)| {
                        json!({
                            "section": section.id,
                            "type": section.kind.name(),
                            "part": part,
                            "now": now,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let look = self.live.with(&self.waiting.tokens);
        json!({
            "wish": wish,
            "colors": look["colors"],
            "fonts": look["fonts"],
            "font_choices": self.live.fonts(),
            "corners": look["radius"],
            "places": places,
            "languages": self.languages,
        })
    }

    fn take(&self, wish: &str, said: Said) -> Option<DirectChange> {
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
            let mut all = self.waiting.tokens[group]
                .as_object()
                .cloned()
                .unwrap_or_default();
            all.extend(new);
            wanted.insert(group.into(), Value::Object(all));
        }

        let mut texts = self.waiting.texts.clone();
        for said in said.texts {
            let new = HomeText {
                section: said.section,
                part: said.part,
                locale: said.language,
                text: as_written(wish, said.text.trim())?.to_owned(),
            };
            if !self.languages.contains(&new.locale) {
                return None;
            }
            let section = new.section.clone();
            match texts.iter_mut().find(|text| text.same_place(&new)) {
                Some(text) => *text = new,
                None => texts.push(new),
            }
            self.section_with(&section, &texts)?;
        }
        texts.retain(|text| {
            let live = self.section_with(&text.section, &[]);
            self.section_with(&text.section, std::slice::from_ref(text)) != live
        });
        Some(DirectChange {
            made_for: self.version,
            tokens: self.live.changed(&Value::Object(wanted)).ok()?,
            texts,
        })
    }
}

impl DirectChange {
    fn is_empty(&self) -> bool {
        self.tokens == json!({}) && self.texts.is_empty()
    }
}

type Letter = (char, Range<usize>);

fn letters(text: &str) -> Vec<Letter> {
    let mut letters: Vec<Letter> = Vec::new();
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        match letters.last_mut() {
            Some((' ', gap)) if c.is_whitespace() => gap.end = end,
            _ if c.is_whitespace() => letters.push((' ', at..end)),
            _ => letters.extend(c.to_lowercase().map(|c| (c, at..end))),
        }
    }
    letters
}

fn in_quotes(wish: &str) -> impl Iterator<Item = &str> {
    let double = wish.split(['"', '„', '“', '”', '«', '»']);
    let single = wish.split(['\'', '‚', '‘', '’']);
    let quoted = double.skip(1).chain(single.skip(1));
    quoted.map(str::trim).filter(|text| !text.is_empty())
}

fn as_written<'a>(wish: &'a str, said: &str) -> Option<&'a str> {
    let read = |text: &str| letters(text).into_iter().map(|l| l.0).collect::<String>();
    if said.is_empty() {
        return None;
    }
    let exact = wish.find(said).and_then(|at| wish.get(at..at + said.len()));
    if in_quotes(wish).any(|text| text == said) {
        return exact;
    }
    let quoted = in_quotes(wish).find(|text| read(text) == read(said));
    match (quoted, exact) {
        (Some(_), Some(_)) => return None,
        (Some(text), None) | (None, Some(text)) => return Some(text),
        (None, None) => {}
    }
    let (all, asked) = (letters(wish), letters(said));
    let found = all
        .windows(asked.len())
        .find(|part| part.iter().zip(&asked).all(|(a, b)| a.0 == b.0))?;
    wish.get(found.first()?.1.start..found.last()?.1.end)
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
    let mut tx = tenant_snapshot(db, tenant).await?;
    ai::ensure_quota(&mut tx, ai).await?;
    let shop = match Shop::load(&mut tx, input.waiting.as_ref()).await {
        Err(Error::Conflict {
            code: "no_look", ..
        }) => return Ok(WishAnswer::NeedsEdit {}),
        shop => shop?,
    };
    tx.commit().await?;
    let data = shop.describe(wish);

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
        Some(change) if change == shop.waiting => WishAnswer::NoChange {},
        Some(change) if change.is_empty() => WishAnswer::AsToday {},
        Some(change) if shows(storage, &shop.live, &change.tokens).await => {
            WishAnswer::Changes(change)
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
