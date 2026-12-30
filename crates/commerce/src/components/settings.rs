use std::borrow::Cow;
use std::collections::BTreeSet;

use platform::Error;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{Component, Setting, SettingKind};
use crate::catalog::{I18n, check_i18n, check_text};
use crate::content::blocks::href_ok;
use crate::home::sections::{HomeButton, MAX_BUTTON, paragraphs};
use crate::home::{CODE, HomeImage};
use crate::markets::invalid;

pub(crate) type Settings = Map<String, Value>;

pub(super) const MAX_HTML: usize = 5_000;
pub(super) const MAX_LINES: usize = 20;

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

pub(super) fn read(setting: &Setting, value: &Value) -> Result<Option<Given>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(match &setting.kind {
        SettingKind::Text { max } => return Ok(texts(value, *max)?.map(Given::Text)),
        SettingKind::Multiline { max } => {
            let texts = texts(value, *max)?;
            let mut each = texts.iter().flatten();
            if let Some((locale, _)) = each.find(|(_, t)| paragraphs(t).count() > MAX_LINES) {
                let why = format!("the text has more than {MAX_LINES} lines");
                return Err(refuse(why).in_field(locale));
            }
            return Ok(texts.map(Given::Text));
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
        SettingKind::Products { .. } => {
            let ids: Vec<Uuid> = parsed(value, "a list of products")?;
            if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                return Err(refuse("a product is listed twice"));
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

/// The items that fit, and why the others do not: a version can take fewer than an older one did.
pub(super) fn fitting<'a>(kind: &SettingKind, value: &'a Value) -> (Cow<'a, Value>, Option<Error>) {
    let (SettingKind::List { max, .. } | SettingKind::Products { max }) = kind else {
        return (Cow::Borrowed(value), None);
    };
    match value.as_array() {
        Some(items) if items.len() > *max => (
            Cow::Owned(Value::Array(items[..*max].to_vec())),
            Some(refuse(format!(
                "at most {max} fit, {} too many",
                items.len() - max
            ))),
        ),
        _ => (Cow::Borrowed(value), None),
    }
}

pub(super) fn groups<'a>(
    settings: &'a [Setting],
    values: &'a Settings,
) -> Vec<(String, &'a [Setting], &'a Settings)> {
    let mut groups = vec![(String::new(), settings, values)];
    for setting in settings {
        let SettingKind::List { max, item } = &setting.kind else {
            continue;
        };
        let items = values.get(&setting.id).and_then(Value::as_array);
        for (i, values) in items.into_iter().flatten().take(*max).enumerate() {
            let values = values.as_object();
            groups.extend(values.map(|v| (format!("{}.{i}.", setting.id), &item[..], v)));
        }
    }
    groups
}

/// The setting of a picture that lacks a description: it is not marked as decoration, or it is
/// all that a link has.
pub(super) fn undescribed<'a>(
    settings: &'a [Setting],
    values: &Settings,
    only_links: bool,
) -> Option<&'a str> {
    let given = |s: &Setting| read(s, values.get(&s.id)?).ok().flatten();
    let any = |fits: fn(&Given) -> bool| settings.iter().filter_map(given).any(|g| fits(&g));
    let link = any(|g| matches!(g, Given::Url(_)))
        && !any(|g| matches!(g, Given::Text(_) | Given::Html(_)));
    settings.iter().find_map(|s| match given(s) {
        Some(Given::Image(i)) if i.alt.is_empty() && (link || !only_links && !i.decorative) => {
            Some(s.id.as_str())
        }
        _ => None,
    })
}

type Found = Vec<(String, Result<Given, Error>)>;

fn walk(settings: &[Setting], values: &Settings, at: &str, found: &mut Found) {
    for setting in settings {
        let Some(value) = values.get(&setting.id) else {
            continue;
        };
        let path = format!("{at}{}", setting.id);
        let (value, too_many) = fitting(&setting.kind, value);
        found.extend(too_many.map(|e| (path.clone(), Err(e))));
        let SettingKind::List { item, .. } = &setting.kind else {
            found.extend(read(setting, &value).transpose().map(|given| (path, given)));
            continue;
        };
        match value.as_ref() {
            Value::Null => {}
            Value::Array(items) => {
                for (i, value) in items.iter().enumerate() {
                    let path = format!("{path}.{i}");
                    match value.as_object() {
                        Some(values) => walk(item, values, &format!("{path}."), found),
                        None => found.push((path, Err(refuse("expected an item with settings")))),
                    }
                }
            }
            _ => found.push((path, Err(refuse("expected a list of items")))),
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

    pub(crate) fn check_given(&self, settings: &Settings) -> Result<(), Error> {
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

    pub(crate) fn undescribed(&self, settings: &Settings) -> Option<String> {
        let groups = groups(&self.settings, settings);
        groups.into_iter().find_map(|(at, settings, values)| {
            Some(format!("{at}{}", undescribed(settings, values, false)?))
        })
    }
}
