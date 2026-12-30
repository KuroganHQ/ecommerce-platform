use std::collections::BTreeSet;

use platform::Error;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{Component, Setting, SettingKind};
use crate::catalog::{I18n, check_i18n, check_text};
use crate::content::blocks::href_ok;
use crate::home::sections::{HomeButton, MAX_BUTTON};
use crate::home::{CODE, HomeImage};
use crate::markets::invalid;

/// What a shop set in a component, by setting. Values of settings the theme does not know stay
/// here, so that going back to an older version of the theme loses nothing.
pub(crate) type Settings = Map<String, Value>;

const MAX_HTML: usize = 10_000;

pub(super) enum Given {
    Text(I18n),
    Html(I18n),
    Image(HomeImage),
    Url(String),
    Button(HomeButton),
    Choice(String),
    Toggle(bool),
    Number(i64),
    Products(Vec<Uuid>),
    Category(Uuid),
}

/// The records of the shop that settings name.
#[derive(Default)]
pub(crate) struct Named {
    pub images: BTreeSet<Uuid>,
    pub categories: BTreeSet<Uuid>,
    pub products: BTreeSet<Uuid>,
}

fn refuse(detail: impl Into<String>) -> Error {
    invalid(CODE, detail)
}

fn parsed<T: DeserializeOwned>(value: &Value, what: &str) -> Result<T, Error> {
    serde_json::from_value(value.clone()).map_err(|_| refuse(format!("expected {what}")))
}

/// An editor sends a field that was emptied again as a blank text.
fn filled(texts: I18n) -> I18n {
    let trimmed = texts.into_iter().map(|(l, t)| (l, t.trim().to_owned()));
    trimmed.filter(|(_, t)| !t.is_empty()).collect()
}

fn texts(value: &Value, max: usize) -> Result<Option<I18n>, Error> {
    let texts = filled(parsed(value, "a text per language")?);
    for (locale, text) in &texts {
        check_text("the text", CODE, text, 1, max).map_err(|e| e.in_field(locale))?;
    }
    check_i18n("the text", CODE, &texts, max, false)?;
    Ok((!texts.is_empty()).then_some(texts))
}

/// The value of a setting other than a list; `None` when it says nothing.
pub(super) fn read(setting: &Setting, value: &Value) -> Result<Option<Given>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(match &setting.kind {
        SettingKind::Text { max } | SettingKind::Multiline { max } => {
            return Ok(texts(value, *max)?.map(Given::Text));
        }
        SettingKind::RichText {} => return Ok(texts(value, MAX_HTML)?.map(Given::Html)),
        SettingKind::Image {} => {
            let mut image: HomeImage = parsed(value, "a picture")?;
            image.alt = filled(image.alt);
            image.check()?;
            Given::Image(image)
        }
        SettingKind::Url {} => {
            let href: String = parsed(value, "an address")?;
            let href = href.trim().to_owned();
            check_href(&href)?;
            return Ok((!href.is_empty()).then_some(Given::Url(href)));
        }
        SettingKind::Button {} => {
            let mut button: HomeButton = parsed(value, "a button")?;
            button.label = filled(button.label);
            button.href = button.href.trim().to_owned();
            check_i18n("the button", CODE, &button.label, MAX_BUTTON, false)
                .map_err(|e| e.in_field("label"))?;
            check_href(&button.href).map_err(|e| e.in_field("href"))?;
            Given::Button(button)
        }
        SettingKind::Select { options, .. } => {
            let chosen: String = parsed(value, "one of the options")?;
            if !options.iter().any(|o| o.value == chosen) {
                return Err(refuse("expected one of the options"));
            }
            Given::Choice(chosen)
        }
        SettingKind::Toggle { .. } => Given::Toggle(parsed(value, "true or false")?),
        SettingKind::Number { min, max, .. } => {
            let number: i64 = parsed(value, "a whole number")?;
            if !(*min..=*max).contains(&number) {
                return Err(refuse(format!("expected a number from {min} to {max}")));
            }
            Given::Number(number)
        }
        SettingKind::Products { max } => {
            let ids: Vec<Uuid> = parsed(value, "a list of products")?;
            if ids.len() > *max || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                return Err(refuse(format!("expected at most {max} different products")));
            }
            return Ok((!ids.is_empty()).then_some(Given::Products(ids)));
        }
        SettingKind::Category {} => Given::Category(parsed(value, "a category")?),
        SettingKind::List { .. } => return Err(refuse("expected a list")),
    }))
}

fn check_href(href: &str) -> Result<(), Error> {
    if href.is_empty() || href_ok(href) {
        return Ok(());
    }
    Err(invalid(
        "invalid_href",
        "a link leads to a shop path (/...) or an https:, mailto: or tel: URL",
    ))
}

type Found = Vec<(String, Result<Given, Error>)>;

fn walk(settings: &[Setting], values: &Settings, at: &str, found: &mut Found) {
    for setting in settings {
        let Some(value) = values.get(&setting.id) else {
            continue;
        };
        let path = format!("{at}{}", setting.id);
        let SettingKind::List { max, item } = &setting.kind else {
            found.extend(read(setting, value).transpose().map(|given| (path, given)));
            continue;
        };
        match value {
            Value::Null => {}
            Value::Array(items) if items.len() <= *max => {
                for (i, value) in items.iter().enumerate() {
                    let path = format!("{path}.{i}");
                    match value.as_object() {
                        Some(values) => walk(item, values, &format!("{path}."), found),
                        None => found.push((path, Err(refuse("expected an item with settings")))),
                    }
                }
            }
            _ => found.push((path, Err(refuse(format!("expected at most {max} items"))))),
        }
    }
}

impl Component {
    fn given(&self, settings: &Settings) -> Found {
        let mut found = Vec::new();
        walk(&self.settings, settings, "", &mut found);
        found
    }

    fn valid(&self, settings: &Settings) -> impl Iterator<Item = (String, Given)> {
        let given = self.given(settings).into_iter();
        given.filter_map(|(path, given)| Some((path, given.ok()?)))
    }

    /// Refuses a value that does not fit its setting; the error names the place, such as
    /// `logos.2.link`. A setting without a value is fine: the section waits for it.
    pub(crate) fn check(&self, settings: &Settings) -> Result<(), Error> {
        for (path, given) in self.given(settings) {
            given.map_err(|e| e.in_field(&path))?;
        }
        Ok(())
    }

    pub(crate) fn named(&self, settings: &Settings) -> Named {
        let mut named = Named::default();
        for (_, given) in self.valid(settings) {
            match given {
                Given::Image(image) => {
                    named.images.insert(image.asset_id);
                }
                Given::Category(id) => {
                    named.categories.insert(id);
                }
                Given::Products(ids) => named.products.extend(ids),
                _ => {}
            }
        }
        named
    }

    /// The place of the setting that names a record of the shop.
    pub(crate) fn place_of(&self, settings: &Settings, id: Uuid) -> Option<String> {
        self.valid(settings).find_map(|(path, given)| {
            let names = match given {
                Given::Image(image) => image.asset_id == id,
                Given::Category(category) => category == id,
                Given::Products(ids) => ids.contains(&id),
                _ => false,
            };
            names.then_some(path)
        })
    }

    pub(crate) fn texts(&self, settings: &Settings) -> Vec<I18n> {
        self.valid(settings)
            .filter_map(|(_, given)| match given {
                Given::Text(texts) | Given::Html(texts) => Some(texts),
                Given::Image(image) => Some(image.alt),
                Given::Button(button) => Some(button.label),
                _ => None,
            })
            .filter(|texts| !texts.is_empty())
            .collect()
    }

    /// The first picture without a description that is not marked as decoration either.
    pub(crate) fn undescribed(&self, settings: &Settings) -> Option<String> {
        self.valid(settings).find_map(|(path, given)| {
            matches!(given, Given::Image(image) if image.alt.is_empty() && !image.decorative)
                .then_some(path)
        })
    }
}
