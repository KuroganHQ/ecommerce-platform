use std::collections::HashMap;

use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::settings::{Given, Named, read};
use super::{Component, Setting, SettingKind, Settings};
use crate::catalog::sanitize_html;
use crate::checkout::i18n_text;
use crate::home::sections::paragraphs;
use crate::storefront::cards::{self, ProductCard};
use crate::storefront::home_sections::EmptyReason;
use crate::storefront::pages::{self, CategoryTile};
use crate::storefront::{Context, Link};

/// The records that the components of a page name.
#[derive(Default)]
pub(crate) struct Records {
    pictures: HashMap<Uuid, Value>,
    products: HashMap<Uuid, ProductCard>,
    pub categories: HashMap<Uuid, CategoryTile>,
}

impl Records {
    pub async fn load(tx: &mut TenantTx, ctx: &Context, named: &Named) -> Result<Self, Error> {
        let images: Vec<Uuid> = named.images.iter().copied().collect();
        let products: Vec<Uuid> = named.products.iter().copied().collect();
        let pictures = sqlx::query!(
            "SELECT id, variants FROM assets WHERE id = ANY($1) AND status = 'ready'",
            &images
        )
        .fetch_all(&mut **tx)
        .await?;
        let cards = cards::cards(tx, ctx, &products).await?;
        Ok(Self {
            pictures: pictures.into_iter().map(|a| (a.id, a.variants)).collect(),
            products: cards.into_iter().map(|c| (c.id, c)).collect(),
            categories: HashMap::new(),
        })
    }
}

pub(super) fn json_of(value: impl Serialize) -> Option<Value> {
    serde_json::to_value(value).ok()
}

struct Shower<'a> {
    ctx: &'a Context,
    records: &'a Records,
}

impl Component {
    /// What the theme gets for `settings` in the market and language of `ctx`. A value that does
    /// not fit this version of the component counts as not set.
    pub(crate) fn show(
        &self,
        ctx: &Context,
        settings: &Settings,
        records: &Records,
    ) -> Result<Settings, EmptyReason> {
        Shower { ctx, records }
            .level(&self.settings, settings)
            .ok_or(EmptyReason::Incomplete)
    }
}

impl Shower<'_> {
    fn level(&self, settings: &[Setting], values: &Settings) -> Option<Settings> {
        let mut shown = Map::new();
        for setting in settings {
            let value = values.get(&setting.id).unwrap_or(&Value::Null);
            let value = match &setting.kind {
                SettingKind::List { max, item } => {
                    let items = value.as_array().into_iter().flatten();
                    let items = items.filter_map(Value::as_object).take(*max);
                    let filled = items.filter(|values| {
                        item.iter().any(|s| {
                            let value = values.get(&s.id);
                            value.is_some_and(|v| matches!(read(s, v), Ok(Some(_))))
                        })
                    });
                    let items = filled.filter_map(|values| self.level(item, values));
                    Some(Value::Array(items.map(Value::Object).collect()))
                }
                _ => self.value(setting, read(setting, value).ok().flatten()),
            };
            let nothing = value
                .as_ref()
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty));
            if setting.required && nothing {
                return None;
            }
            if let Some(value) = value {
                shown.insert(setting.id.clone(), value);
            }
        }
        Some(shown)
    }

    fn href(&self, href: String) -> String {
        if href.starts_with('/') {
            self.ctx.path(&href)
        } else {
            href
        }
    }

    fn value(&self, setting: &Setting, given: Option<Given>) -> Option<Value> {
        match (&setting.kind, given) {
            (SettingKind::Multiline { .. }, given) => {
                let text = match given {
                    Some(Given::Text(texts)) => i18n_text(self.ctx, &texts).unwrap_or_default(),
                    _ => String::new(),
                };
                Some(json!(paragraphs(&text).collect::<Vec<_>>()))
            }
            (SettingKind::Products { .. }, given) => {
                let ids = match given {
                    Some(Given::Products(ids)) => ids,
                    _ => Vec::new(),
                };
                let cards = ids.iter().filter_map(|id| self.records.products.get(id));
                json_of(
                    cards
                        .filter(|c| c.stock.purchasable())
                        .collect::<Vec<&ProductCard>>(),
                )
            }
            (SettingKind::Select { default, .. }, None) => Some(json!(default)),
            (SettingKind::Toggle { default }, None) => Some(json!(default)),
            (SettingKind::Number { default, .. }, None) => Some(json!(default)),
            (_, None) => None,
            (_, Some(given)) => match given {
                Given::Text(texts) => i18n_text(self.ctx, &texts).map(Value::String),
                Given::Html(texts) => {
                    let html = i18n_text(self.ctx, &texts)?;
                    Some(json!({ "content_html": sanitize_html(&html) }))
                }
                Given::Image(image) => {
                    let alt = i18n_text(self.ctx, &image.alt).unwrap_or_default();
                    let variants = self.records.pictures.get(&image.asset_id)?;
                    json_of(pages::home_picture(variants, &alt)?)
                }
                Given::Url(href) => Some(json!(self.href(href))),
                Given::Button(button) if button.href.is_empty() => None,
                Given::Button(button) => json_of(Link {
                    label: i18n_text(self.ctx, &button.label)?,
                    href: self.href(button.href),
                }),
                Given::Choice(chosen) => Some(json!(chosen)),
                Given::Toggle(on) => Some(json!(on)),
                Given::Number(number) => Some(json!(number)),
                Given::Category(id) => json_of(self.records.categories.get(&id)?),
                Given::Products(_) => None,
            },
        }
    }
}
