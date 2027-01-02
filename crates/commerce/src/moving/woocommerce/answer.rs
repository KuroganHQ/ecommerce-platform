//! Lenient access to the JSON of WordPress: plugins turn numbers into texts and back.

use chrono::NaiveDateTime;
use serde_json::Value;

use super::filled;
use crate::moving::decimal::Decimal;
use crate::moving::record::{At, Picture, SourceId};

pub(super) fn text(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => filled(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// WordPress answers `{raw, rendered}` for texts of pages.
pub(super) fn rendered(v: &Value, key: &str) -> Option<String> {
    text(v.get(key)?, "rendered")
}

pub(super) fn number(v: &Value, key: &str) -> Option<Decimal> {
    Decimal::parse(&text(v, key)?)
}

/// An id; 0 means none.
pub(super) fn id(v: &Value, key: &str) -> Option<SourceId> {
    text(v, key).filter(|id| id != "0")
}

pub(super) fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(super) fn yes(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "yes" | "true" | "1"),
        _ => false,
    }
}

/// A `*_gmt` field: UTC without saying so.
pub(super) fn time(v: &Value, key: &str) -> Option<At> {
    let s = text(v, key)?;
    let t = NaiveDateTime::parse_from_str(s.trim_end_matches('Z'), "%Y-%m-%dT%H:%M:%S%.f");
    Some(t.ok()?.and_utc())
}

pub(super) fn picture(v: &Value) -> Option<Picture> {
    id(v, "id")?;
    Some(Picture {
        url: text(v, "src")?,
        alt: text(v, "alt"),
    })
}
