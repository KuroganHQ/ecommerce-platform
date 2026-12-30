use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::settings::{MAX_HTML, MAX_LINES};
use super::show::json_of;
use super::{Component, Setting, SettingKind, Settings};
use crate::home::MAX_ALT;
use crate::home::sections::MAX_BUTTON;
use crate::storefront::cards::ProductCard;
use crate::storefront::home_limits::Filler;
use crate::storefront::pages::CategoryTile;

const NEEDLE: usize = 11;
const NAME: usize = 60;
const STORY: usize = 600;

pub(crate) struct Samples<'a> {
    pub products: &'a [ProductCard],
    pub tiles: &'a [CategoryTile],
}

#[derive(Default)]
pub(crate) struct Filled {
    pub settings: Settings,
    pub texts: BTreeMap<String, String>,
    pub buttons: BTreeMap<String, String>,
}

fn start(text: &str) -> String {
    text.chars().take(NEEDLE).collect()
}

impl Filled {
    fn text(&mut self, place: String, text: String) -> Value {
        self.texts.insert(place, start(&text));
        json!(text)
    }
}

impl Component {
    pub(crate) fn at_limits(&self, filler: &mut Filler, samples: &Samples<'_>) -> Filled {
        let mut filled = Filled::default();
        filled.settings = fill(&self.settings, "", filler, samples, &mut filled);
        filled
    }
}

fn lines(max: usize) -> impl Iterator<Item = usize> {
    let count = MAX_LINES.min((max + 1) / (NEEDLE + 2)).max(1);
    let chars = max + 1 - count;
    (0..count).map(move |i| (chars + i) / count)
}

fn rich_text(filler: &mut Filler) -> (String, [String; 2]) {
    let mut html = format!(
        "<h3>{}</h3><ul><li>{}</li><li><strong>{}</strong></li></ul>",
        filler.text(NAME),
        filler.text(120),
        filler.text(120)
    );
    let mut stories = Vec::new();
    loop {
        let left = MAX_HTML - html.chars().count() - "<p></p>".len();
        let last = left < 2 * STORY;
        let story = filler.text(if last { left } else { STORY });
        html.push_str(&format!("<p>{story}</p>"));
        stories.push(start(&story));
        if last {
            let ends = [stories.swap_remove(0), start(&story)];
            return (html, ends);
        }
    }
}

fn fill(
    settings: &[Setting],
    at: &str,
    filler: &mut Filler,
    samples: &Samples<'_>,
    filled: &mut Filled,
) -> Settings {
    let mut values = Map::new();
    for setting in settings {
        let path = format!("{at}{}", setting.id);
        let value = match &setting.kind {
            SettingKind::Text { max } => Some(filled.text(path, filler.text(*max))),
            SettingKind::Multiline { max } => {
                let lines = lines(*max).enumerate();
                let lines =
                    lines.map(|(i, chars)| filled.text(format!("{path}.{i}"), filler.text(chars)));
                Some(Value::Array(lines.collect()))
            }
            SettingKind::RichText {} => {
                let (html, ends) = rich_text(filler);
                for (i, text) in ends.into_iter().enumerate() {
                    filled.text(format!("{path}.{i}"), text);
                }
                Some(json!({ "content_html": html }))
            }
            SettingKind::Image {} => {
                let mut image = filler.picture();
                image.alt = filler.text(MAX_ALT);
                filled.text(path, image.alt.clone());
                json_of(image)
            }
            SettingKind::Url {} => {
                let href = filler.address();
                filled.texts.insert(path, href.clone());
                Some(json!(href))
            }
            SettingKind::Button {} => {
                let button = filler.button(MAX_BUTTON);
                filled.buttons.insert(path, start(&button.label));
                json_of(button)
            }
            SettingKind::Select { default, .. } => Some(json!(default)),
            SettingKind::Toggle { .. } => Some(json!(true)),
            SettingKind::Number { max, .. } => Some(json!(max)),
            SettingKind::Products { max } => {
                let mut cards = samples.products.iter().cycle();
                let cards = (0..*max).filter_map(|i| {
                    let name = filler.text(NAME);
                    filled.text(format!("{path}.{i}"), name.clone());
                    let card = cards.next()?.clone();
                    json_of(ProductCard { name, ..card })
                });
                Some(Value::Array(cards.collect()))
            }
            SettingKind::Category {} => {
                let label = filler.text(NAME);
                filled.text(path, label.clone());
                let tile = samples.tiles.first().cloned();
                tile.and_then(|tile| json_of(CategoryTile { label, ..tile }))
            }
            SettingKind::List { max, item } => {
                let items = (0..*max).map(|i| {
                    Value::Object(fill(item, &format!("{path}.{i}."), filler, samples, filled))
                });
                Some(Value::Array(items.collect()))
            }
        };
        if let Some(value) = value {
            values.insert(setting.id.clone(), value);
        }
    }
    values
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
                of("photo", "image"), of("more", "button"), of("shelf", "category"),
                { "id": "goods", "type": "products", "label": label, "max": 2 },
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
        let places = |texts: &BTreeMap<String, String>| texts.keys().cloned().collect::<Vec<_>>();
        assert_eq!(places(&filled.buttons), ["more"]);
        let mut lines: Vec<String> = (0..20).map(|i| format!("story.{i}")).collect();
        lines.sort();
        let mut expected = vec![
            "body.0",
            "body.1",
            "goods.0",
            "goods.1",
            "logos.0.image",
            "logos.0.link",
            "logos.1.image",
            "logos.1.link",
            "photo",
            "shelf",
        ];
        expected.extend(lines.iter().map(String::as_str));
        expected.push("title");
        assert_eq!(places(&filled.texts), expected);
        let shown = json!(filled.settings).to_string();
        let texts = || filled.texts.values().chain(filled.buttons.values());
        for (place, text) in &filled.texts {
            let of_the_shop = place.starts_with("goods") || place == "shelf";
            assert!(of_the_shop || shown.contains(text), "{place}");
        }
        let all: BTreeSet<&String> = texts().collect();
        assert_eq!(
            all.len(),
            texts().count(),
            "each can be told from the others"
        );
    }
}
