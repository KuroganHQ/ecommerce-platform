pub(crate) mod limits;
mod schema;
pub(crate) mod settings;
pub(crate) mod show;

#[cfg(test)]
pub(crate) use schema::MAX_COMPONENTS;
pub use schema::{Category, Component, Setting, SettingKind, SettingOption, parse};
pub(crate) use schema::{is_key, parse_manifest};
pub(crate) use settings::Settings;
