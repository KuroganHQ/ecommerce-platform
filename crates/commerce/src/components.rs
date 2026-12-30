//! Components: sections a theme brings itself (`src/sections/custom/<key>.astro` + `<key>.json`).
//! `schema` reads what a component can be set to, `settings` checks what a shop set, `show` turns
//! that into what the theme renders, `limits` fills every setting for the checks of a version.
//! `packages/theme-kit/src/components.ts` holds the rules of the schema for the build;
//! `fixtures/components/schemas.json` tests both.

pub(crate) mod limits;
mod schema;
pub(crate) mod settings;
pub(crate) mod show;

pub use schema::{Category, Component, Setting, SettingKind, SettingOption, parse};
pub(crate) use schema::{is_key, parse_manifest};
pub(crate) use settings::Settings;
