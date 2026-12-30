use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::show::json_of;
use super::{Component, Setting, SettingKind, Settings};
use crate::home::sections::{MAX_BUTTON, MAX_PARAGRAPHS};
use crate::storefront::cards::ProductCard;
use crate::storefront::home_limits::Filler;
use crate::storefront::pages::CategoryTile;

const ALT: usize = 100;
/// Long enough to be told apart (`1042 Příliš`), short enough for the command line of the checks.
const NEEDLE: usize = 11;

pub(crate) struct Samples<'a> {
    pub products: &'a [ProductCard],
    pub tiles: &'a [CategoryTile],
}

/// A component with every setting at its limit, and what a page that shows it all contains: the
/// start of each text or address, by the place of its setting (`logos.11.image`).
pub(crate) struct Filled {
    pub settings: Settings,
    pub texts: BTreeMap<String, String>,
}

impl Component {
    pub(crate) fn at_limits(&self, filler: &mut Filler, samples: &Samples<'_>) -> Filled {
        let mut texts = BTreeMap::new();
        let settings = fill(&self.settings, "", filler, samples, &mut texts);
        Filled { settings, texts }
    }
}

fn fill(
    settings: &[Setting],
    at: &str,
    filler: &mut Filler,
    samples: &Samples<'_>,
    texts: &mut BTreeMap<String, String>,
) -> Settings {
    let mut filled = Map::new();
    for setting in settings {
        let path = format!("{at}{}", setting.id);
        let mut told = |path: &str, text: &str| {
            texts.insert(path.to_owned(), text.chars().take(NEEDLE).collect());
        };
        let value = match &setting.kind {
            SettingKind::Text { max } => {
                let text = filler.text(*max);
                told(&path, &text);
                Some(json!(text))
            }
            SettingKind::Multiline { max } => {
                let lines = MAX_PARAGRAPHS.min(max.div_ceil(20));
                let lines: Vec<String> = (0..lines)
                    .map(|_| filler.text((max + 1 - lines) / lines))
                    .collect();
                for (i, line) in lines.iter().enumerate() {
                    told(&format!("{path}.{i}"), line);
                }
                Some(json!(lines))
            }
            SettingKind::RichText {} => {
                let mut text = |chars| filler.text(chars);
                let (heading, story, point) = (text(60), text(600), text(120));
                told(&path, &story);
                Some(json!({ "content_html": format!(
                    "<h3>{heading}</h3><p>{story}</p><ul><li>{point}</li><li><strong>{point}</strong></li></ul>"
                ) }))
            }
            SettingKind::Image {} => {
                let mut image = filler.picture();
                image.alt = filler.text(ALT);
                told(&path, &image.alt);
                json_of(image)
            }
            SettingKind::Url {} => {
                let href = filler.address();
                texts.insert(path, href.clone());
                Some(json!(href))
            }
            SettingKind::Button {} => {
                let button = filler.button(MAX_BUTTON);
                told(&path, &button.label);
                json_of(button)
            }
            SettingKind::Select { default, .. } => Some(json!(default)),
            SettingKind::Toggle { .. } => Some(json!(true)),
            SettingKind::Number { max, .. } => Some(json!(max)),
            SettingKind::Products { max } => json_of(
                samples
                    .products
                    .iter()
                    .cycle()
                    .take(*max)
                    .collect::<Vec<_>>(),
            ),
            SettingKind::Category {} => samples.tiles.first().and_then(json_of),
            SettingKind::List { max, item } => {
                let items = (0..*max).map(|i| {
                    Value::Object(fill(item, &format!("{path}.{i}."), filler, samples, texts))
                });
                Some(Value::Array(items.collect()))
            }
        };
        if let Some(value) = value {
            filled.insert(setting.id.clone(), value);
        }
    }
    filled
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn every_text_picture_and_address_has_to_be_on_the_page() {
        let label = json!({ "en": "A" });
        let of = |id: &str, kind: &str| json!({ "id": id, "type": kind, "label": label });
        let component = crate::components::parse(
            "ab",
            &json!({ "name": label, "category": "text", "settings": [
                of("title", "text"), of("story", "multiline"), of("body", "rich_text"),
                of("photo", "image"), of("more", "button"), of("goods", "products"),
                { "id": "logos", "type": "list", "label": label, "max": 2, "item": [
                    of("link", "url"), of("image", "image"),
                ]},
            ]}),
        )
        .unwrap();
        let samples = Samples {
            products: &[],
            tiles: &[],
        };
        let filled = component.at_limits(&mut Filler::new(Uuid::nil()), &samples);
        let places: Vec<&str> = filled.texts.keys().map(String::as_str).collect();
        assert_eq!(
            places,
            [
                "body",
                "logos.0.image",
                "logos.0.link",
                "logos.1.image",
                "logos.1.link",
                "more",
                "photo",
                "story.0",
                "story.1",
                "story.2",
                "story.3",
                "title",
            ]
        );
        let shown = json!(filled.settings).to_string();
        assert!(filled.texts.values().all(|text| shown.contains(text)));
        let all: BTreeSet<&String> = filled.texts.values().collect();
        assert_eq!(
            all.len(),
            filled.texts.len(),
            "each can be told from the others"
        );
    }
}
