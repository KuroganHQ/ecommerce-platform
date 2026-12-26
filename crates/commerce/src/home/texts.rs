use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::HomeSection;
use super::sections::HomeSectionKind;
use crate::catalog::I18n;
use crate::storefront::pages::HeroCopy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = HomeTextPart)]
pub enum TextPart {
    /// The title of the first section, the heading of another one.
    Heading,
    Text,
    Button,
}

/// A text for one place of the home page in one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeText {
    /// The id of the section.
    pub section: String,
    pub part: TextPart,
    pub locale: String,
    pub text: String,
}

impl HomeText {
    pub(crate) fn same_place(&self, other: &Self) -> bool {
        (&self.section, self.part, &self.locale) == (&other.section, other.part, &other.locale)
    }
}

impl HomeSection {
    fn texts_at(&mut self, part: TextPart, standard: &HeroCopy) -> Option<&mut I18n> {
        use HomeSectionKind::{Blog, Categories, Hero, Products, TextPicture};
        let built_in = |own: &Option<I18n>, standard: &Option<I18n>| {
            own.clone().or_else(|| standard.clone()).unwrap_or_default()
        };
        Some(match (&mut self.kind, part) {
            (Hero(hero), TextPart::Heading) => {
                hero.title.insert(built_in(&hero.title, &standard.title))
            }
            (Hero(hero), TextPart::Text) => hero
                .subtitle
                .insert(built_in(&hero.subtitle, &standard.subtitle)),
            (Hero(hero), TextPart::Button) => hero.cta.insert(built_in(&hero.cta, &standard.cta)),
            (
                Categories { heading, .. } | Products { heading, .. } | Blog { heading },
                TextPart::Heading,
            ) => heading.get_or_insert_default(),
            (TextPicture { heading, .. }, TextPart::Heading) => heading,
            (TextPicture { text, .. }, TextPart::Text) => text,
            (TextPicture { button, .. }, TextPart::Button) => &mut button.as_mut()?.label,
            _ => return None,
        })
    }

    pub(crate) fn text_places(&self, standard: &HeroCopy) -> Vec<(TextPart, I18n)> {
        [TextPart::Heading, TextPart::Text, TextPart::Button]
            .into_iter()
            .filter_map(|part| Some((part, self.clone().texts_at(part, standard)?.clone())))
            .collect()
    }

    pub(crate) fn with_text(&self, new: &HomeText, standard: &HeroCopy) -> Option<Self> {
        let mut section = self.clone();
        let texts = section.texts_at(new.part, standard)?;
        if texts.get(&new.locale) == Some(&new.text) {
            return Some(self.clone());
        }
        texts.insert(new.locale.clone(), new.text.clone());
        section.kind.check().ok()?;
        Some(section)
    }
}
