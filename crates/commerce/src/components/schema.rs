use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use crate::catalog::I18n;
use crate::markets::is_locale;

pub(crate) const MAX_COMPONENTS: usize = 40;
const MAX_SETTINGS: usize = 24;
const MAX_ITEM_SETTINGS: usize = 8;
const MAX_OPTIONS: usize = 12;
const MAX_NUMBER: i64 = 1_000_000;

const CATEGORIES: &str = "banner, text, media, products, trust, contact, other";
const TYPES: &str = "text, multiline, rich_text, image, url, button, select, toggle, number, products, category, list";

/// What a component is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ComponentCategory)]
pub enum Category {
    Banner,
    Text,
    Media,
    Products,
    Trust,
    Contact,
    Other,
}

/// A section that the theme brings itself, and what a shop can set in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Component {
    /// Its file name in the theme.
    pub key: String,
    /// By language; `en` is always there and stands in for a missing one. So with every label.
    pub name: I18n,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<I18n>,
    pub category: Category,
    pub settings: Vec<Setting>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ComponentSetting)]
pub struct Setting {
    pub id: String,
    pub label: I18n,
    /// Without it the section, or the item of a list, does not show.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(flatten)]
    pub kind: SettingKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schema(as = ComponentSettingKind)]
pub enum SettingKind {
    /// One line per language.
    Text {
        max: usize,
    },
    /// Plain text per language; each line is a paragraph, at most 20.
    Multiline {
        max: usize,
    },
    /// Formatted text per language, at most 5000 characters with its HTML.
    RichText {},
    Image {},
    /// A shop path or an `https:`, `mailto:` or `tel:` URL.
    Url {},
    Button {},
    Select {
        options: Vec<SettingOption>,
        default: String,
    },
    Toggle {
        default: bool,
    },
    /// A whole number.
    Number {
        min: i64,
        max: i64,
        default: i64,
    },
    Products {
        max: usize,
    },
    Category {},
    List {
        max: usize,
        /// The settings of one item; never a list.
        #[schema(no_recursion)]
        item: Vec<Setting>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ComponentSettingOption)]
pub struct SettingOption {
    pub value: String,
    pub label: I18n,
}

type Read<T> = Result<T, String>;

fn refuse<T>(at: &str, why: impl std::fmt::Display) -> Read<T> {
    Err(format!("{at}: {why}"))
}

fn object<'a>(input: &'a Value, at: &str) -> Read<&'a Map<String, Value>> {
    input
        .as_object()
        .ok_or_else(|| format!("{at}: expected an object"))
}

fn only(input: &Map<String, Value>, at: &str, known: &[&str]) -> Read<()> {
    match input.keys().find(|k| !known.contains(&k.as_str())) {
        Some(extra) => refuse(at, format!("unknown field {extra:?}")),
        None => Ok(()),
    }
}

fn texts(input: Option<&Value>, at: &str, max: usize) -> Read<I18n> {
    let Some(input) = input.and_then(Value::as_object) else {
        return refuse(
            at,
            r#"expected a text per language, such as {"en": "Heading"}"#,
        );
    };
    let mut read = I18n::new();
    for (locale, text) in input {
        if !is_locale(locale) {
            return refuse(at, format!("{locale:?} is not a language"));
        }
        let text = text
            .as_str()
            .filter(|t| !t.trim().is_empty() && t.chars().count() <= max);
        let Some(text) = text else {
            return refuse(
                &format!("{at}.{locale}"),
                format!("expected a text of 1 to {max} characters"),
            );
        };
        read.insert(locale.clone(), text.to_owned());
    }
    if !read.contains_key("en") {
        return refuse(&format!("{at}.en"), "the English text is missing");
    }
    Ok(read)
}

fn whole(input: Option<&Value>, at: &str, min: i64, max: i64) -> Read<i64> {
    match input.and_then(Value::as_i64) {
        Some(n) if (min..=max).contains(&n) => Ok(n),
        _ => refuse(at, format!("expected a whole number from {min} to {max}")),
    }
}

fn flag(input: Option<&Value>, at: &str) -> Read<bool> {
    match input {
        None => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => refuse(at, "expected true or false"),
    }
}

fn letter(b: u8) -> bool {
    b.is_ascii_lowercase()
}

fn word(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

pub(crate) fn is_key(key: &str) -> bool {
    (2..=40).contains(&key.len())
        && key.bytes().next().is_some_and(letter)
        && key.bytes().all(|b| word(b) || b == b'-')
}

fn is_id(id: &str) -> bool {
    id.len() <= 32
        && id.bytes().next().is_some_and(letter)
        && id.bytes().all(|b| word(b) || b == b'_')
}

fn is_option(value: &str) -> bool {
    value.len() <= 32
        && value.bytes().next().is_some_and(word)
        && value.bytes().all(|b| word(b) || b == b'_' || b == b'-')
}

fn options(input: Option<&Value>, at: &str) -> Read<Vec<SettingOption>> {
    let given = input
        .and_then(Value::as_array)
        .filter(|list| (2..=MAX_OPTIONS).contains(&list.len()));
    let Some(given) = given else {
        return refuse(at, format!("expected a list of 2 to {MAX_OPTIONS} options"));
    };
    let mut read: Vec<SettingOption> = Vec::new();
    for (i, raw) in given.iter().enumerate() {
        let at = format!("{at}[{i}]");
        let option = object(raw, &at)?;
        only(option, &at, &["value", "label"])?;
        let here = format!("{at}.value");
        let value = option.get("value").and_then(Value::as_str);
        let Some(value) = value.filter(|v| is_option(v)) else {
            return refuse(&here, "expected 1 to 32 of a-z, 0-9, _ and -");
        };
        if read.iter().any(|o| o.value == value) {
            return refuse(&here, format!("{value:?} is used twice"));
        }
        read.push(SettingOption {
            value: value.to_owned(),
            label: texts(option.get("label"), &format!("{at}.label"), 60)?,
        });
    }
    Ok(read)
}

fn setting(raw: &Value, at: &str, in_list: bool) -> Read<Setting> {
    let given = object(raw, at)?;
    let field = |name: &str| format!("{at}.{name}");
    let text = |name: &str| given.get(name).and_then(Value::as_str);
    let Some(id) = text("id").filter(|id| is_id(id)) else {
        return refuse(
            &field("id"),
            "expected 1 to 32 of a-z, 0-9 and _, starting with a letter",
        );
    };
    if id.len() == 2 {
        return refuse(
            &field("id"),
            "two letters are the short name of a language, use a longer one",
        );
    }
    if id.ends_with("_html") {
        return refuse(&field("id"), "a name must not end with _html");
    }
    let kind = text("type").unwrap_or_default();
    let own: &[&str] = match kind {
        "text" | "multiline" | "products" => &["required", "max"],
        "rich_text" | "image" | "url" | "button" | "category" => &["required"],
        "select" => &["options", "default"],
        "toggle" => &["default"],
        "number" => &["min", "max", "default"],
        "list" if in_list => {
            return refuse(&field("type"), "a list must not hold another list");
        }
        "list" => &["required", "max", "item"],
        _ => return refuse(&field("type"), format!("expected one of {TYPES}")),
    };
    only(given, at, &[&["id", "type", "label"], own].concat())?;
    let label = texts(given.get("label"), &field("label"), 60)?;
    let required = flag(given.get("required"), &field("required"))?;
    let max = |most: usize| match given.get("max") {
        None => Ok(most),
        max => whole(max, &field("max"), 1, i64::try_from(most).unwrap_or(1))
            .map(|n| usize::try_from(n).unwrap_or(most)),
    };
    let kind = match kind {
        "text" => SettingKind::Text { max: max(200)? },
        "multiline" => SettingKind::Multiline { max: max(2000)? },
        "rich_text" => SettingKind::RichText {},
        "image" => SettingKind::Image {},
        "url" => SettingKind::Url {},
        "button" => SettingKind::Button {},
        "select" => {
            let options = options(given.get("options"), &field("options"))?;
            let default = text("default").filter(|d| options.iter().any(|o| o.value == *d));
            let Some(default) = default.map(str::to_owned) else {
                return refuse(
                    &field("default"),
                    "expected the value of one of the options",
                );
            };
            SettingKind::Select { options, default }
        }
        "toggle" => SettingKind::Toggle {
            default: flag(given.get("default"), &field("default"))?,
        },
        "number" => {
            let min = whole(given.get("min"), &field("min"), -MAX_NUMBER, MAX_NUMBER)?;
            let max = whole(given.get("max"), &field("max"), min, MAX_NUMBER)?;
            let default = whole(given.get("default"), &field("default"), min, max)?;
            SettingKind::Number { min, max, default }
        }
        "products" => SettingKind::Products { max: max(8)? },
        "category" => SettingKind::Category {},
        _ => SettingKind::List {
            max: max(12)?,
            item: settings(
                given.get("item"),
                &field("item"),
                1..=MAX_ITEM_SETTINGS,
                true,
            )?,
        },
    };
    Ok(Setting {
        id: id.to_owned(),
        label,
        required,
        kind,
    })
}

fn settings(
    input: Option<&Value>,
    at: &str,
    count: std::ops::RangeInclusive<usize>,
    in_list: bool,
) -> Read<Vec<Setting>> {
    let given = input
        .and_then(Value::as_array)
        .filter(|list| count.contains(&list.len()));
    let Some(given) = given else {
        return refuse(
            at,
            format!(
                "expected a list of {} to {} settings",
                count.start(),
                count.end()
            ),
        );
    };
    let mut read: Vec<Setting> = Vec::new();
    for (i, raw) in given.iter().enumerate() {
        let at = format!("{at}[{i}]");
        let next = setting(raw, &at, in_list)?;
        if read.iter().any(|s| s.id == next.id) {
            return refuse(&format!("{at}.id"), format!("{:?} is used twice", next.id));
        }
        read.push(next);
    }
    Ok(read)
}

pub fn parse(key: &str, input: &Value) -> Result<Component, String> {
    if !is_key(key) {
        return refuse(
            "key",
            "expected 2 to 40 of a-z, 0-9 and -, starting with a letter, as the file name",
        );
    }
    let given = object(input, "component")?;
    only(
        given,
        "component",
        &["name", "description", "category", "settings"],
    )?;
    let name = texts(given.get("name"), "name", 60)?;
    let description = match given.get("description") {
        None => None,
        some => Some(texts(some, "description", 200)?),
    };
    let category = given.get("category").cloned().unwrap_or_default();
    let Ok(category) = serde_json::from_value(category) else {
        return refuse("category", format!("expected one of {CATEGORIES}"));
    };
    Ok(Component {
        key: key.to_owned(),
        name,
        description,
        category,
        settings: settings(given.get("settings"), "settings", 0..=MAX_SETTINGS, false)?,
    })
}

pub(crate) fn parse_manifest(list: Vec<Value>) -> Result<Vec<Component>, String> {
    if list.len() > MAX_COMPONENTS {
        return Err(format!("a theme has at most {MAX_COMPONENTS} components"));
    }
    let mut read: Vec<Component> = Vec::new();
    for mut entry in list {
        let key = entry
            .as_object_mut()
            .and_then(|c| c.remove("key"))
            .and_then(|k| k.as_str().map(str::to_owned))
            .unwrap_or_default();
        let component = parse(&key, &entry).map_err(|e| format!("component {key:?}: {e}"))?;
        if read.iter().any(|c| c.key == key) {
            return Err(format!("component {key:?} is listed twice"));
        }
        read.push(component);
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn fixtures() -> Value {
        serde_json::from_str(include_str!("../../../../fixtures/components/schemas.json")).unwrap()
    }

    #[test]
    fn good_schemas_are_read_with_their_defaults() {
        for case in fixtures()["good"].as_array().unwrap() {
            let key = case["key"].as_str().unwrap();
            let read = parse(key, &case["file"]).unwrap();
            let stored = serde_json::to_value(&read).unwrap();
            assert_eq!(stored, case["stored"], "{key}");
            assert_eq!(parse_manifest(vec![stored]).unwrap(), [read]);
        }
    }

    #[test]
    fn bad_schemas_are_refused_with_the_reason_the_build_gives() {
        let fixtures = fixtures();
        let bad = fixtures["bad"].as_array().unwrap();
        assert!(bad.len() > 25);
        for case in bad {
            let settings = &case["settings"];
            let file = case.get("file").cloned().unwrap_or_else(
                || json!({ "name": { "en": "A" }, "category": "text", "settings": settings }),
            );
            let key = case["key"].as_str().unwrap_or("ab");
            assert_eq!(parse(key, &file).unwrap_err(), case["why"], "{file}");
        }
    }

    #[test]
    fn a_manifest_lists_a_component_once() {
        let entry =
            json!({ "key": "ab", "name": { "en": "A" }, "category": "text", "settings": [] });
        assert!(parse_manifest(vec![entry.clone(), entry.clone()]).is_err());
        let many = (0..41).map(|i| {
            let mut entry = entry.clone();
            entry["key"] = json!(format!("c{i}"));
            entry
        });
        assert!(parse_manifest(many.clone().collect()).is_err());
        assert_eq!(parse_manifest(many.take(40).collect()).unwrap().len(), 40);
    }
}
