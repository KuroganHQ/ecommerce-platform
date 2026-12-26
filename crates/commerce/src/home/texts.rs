use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::HomeSection;
use super::sections::HomeSectionKind;
use crate::catalog::I18n;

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
pub struct HomeText {
    /// The id of the section.
    pub section: String,
    pub part: TextPart,
    pub locale: String,
    pub text: String,
}

impl HomeSection {
    fn texts_at(&mut self, part: TextPart) -> Option<&mut I18n> {
        use HomeSectionKind::{Blog, Categories, Hero, Products, TextPicture};
        Some(match (&mut self.kind, part) {
            (Hero(hero), TextPart::Heading) => hero.title.get_or_insert_default(),
            (Hero(hero), TextPart::Text) => hero.subtitle.get_or_insert_default(),
            (Hero(hero), TextPart::Button) => hero.cta.get_or_insert_default(),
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

    pub(crate) fn text_places(&self) -> Vec<(TextPart, I18n)> {
        [TextPart::Heading, TextPart::Text, TextPart::Button]
            .into_iter()
            .filter_map(|part| Some((part, self.clone().texts_at(part)?.clone())))
            .collect()
    }

    pub(crate) fn with_text(&self, new: &HomeText) -> Option<Self> {
        let mut section = self.clone();
        section
            .texts_at(new.part)?
            .insert(new.locale.clone(), new.text.clone());
        section.kind.check().ok()?;
        Some(section)
    }
}
