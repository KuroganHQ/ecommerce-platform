//! Reading a Shopify shop: over its Admin API with the merchant's own app ([`Connection`]), or
//! from the CSV files its admin exports ([`Files`]).

mod client;
mod connection;
mod files;

pub use client::{API_VERSION, Access, CUSTOMER_DATA};
pub use connection::{Connection, SCOPES};
pub use files::{FILES, Files};

use std::collections::BTreeMap;

use platform::http::SafeClient;

use super::decimal::Decimal;
use super::reader::ReadError;
use super::record::Picture;
use super::source::Key;

pub const KEYS: &[Key] = &[
    Key::required("shop"),
    Key::optional("client_id"),
    Key::required("secret"),
    Key::optional("places"),
];
/// Why a shop does not let us in ([`ReadError::Blocked`]), each with its own sentence.
pub const REASONS: &[&str] = &[
    "app_not_installed",
    "shop_not_permitted",
    "no_such_shop",
    "shop_renamed",
    "shop_frozen",
    "shop_locked",
    "not_shopify",
];
/// Where a shop's Admin API is; `SHOP` stands for its name.
pub const ADMIN_URL: &str = "https://SHOP.myshopify.com";

/// `SHOPIFY_ADMIN_URL`, for a stand-in with `SHOP` in it.
pub fn admin_url() -> String {
    let set = std::env::var("SHOPIFY_ADMIN_URL").ok();
    set.and_then(filled).unwrap_or_else(|| ADMIN_URL.into())
}

/// A value as it is stored, or `None` when it cannot be one.
pub fn accept(key: &str, value: &str) -> Option<String> {
    match key {
        "shop" => shop_address(value),
        "places" => value
            .split(',')
            .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .then(|| value.to_owned()),
        _ => Some(value.to_owned()),
    }
}

/// `admin_url` is [`ADMIN_URL`], or a stand-in's.
pub fn connect(
    http: SafeClient,
    admin_url: &str,
    keys: &BTreeMap<String, String>,
) -> Result<Connection, ReadError> {
    let key = |name: &str| keys.get(name).cloned();
    let shop = key("shop").as_deref().and_then(shop_address);
    let (Some(shop), Some(secret)) = (shop, key("secret")) else {
        return Err(ReadError::Credentials);
    };
    let name = shop.trim_end_matches(".myshopify.com");
    let access = match key("client_id") {
        Some(client_id) if !secret.starts_with("shpat_") => Access::App {
            client_id,
            client_secret: secret,
        },
        _ => Access::Token(secret),
    };
    let places = key("places").unwrap_or_default();
    let places = places.split(',').filter_map(filled).collect();
    Ok(Connection::new(
        http,
        admin_url.replace("SHOP", name),
        access,
        places,
    ))
}

fn filled(text: impl AsRef<str>) -> Option<String> {
    let text = text.as_ref().trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The reference price counts only above the price of today.
fn regular(amount: Decimal, compare_at: Option<Decimal>) -> Option<Decimal> {
    compare_at.filter(|c| {
        c.minus(amount)
            .is_some_and(|d| !d.is_zero() && !d.is_negative())
    })
}

/// Shopify sells on below zero; what is left to sell is never negative.
fn sellable(quantity: Decimal) -> Decimal {
    if quantity.is_negative() {
        Decimal::default()
    } else {
        quantity
    }
}

/// Keeps each picture once and says where it is.
fn place(pictures: &mut Vec<Picture>, url: &str, alt: Option<String>) -> usize {
    if let Some(at) = pictures.iter().position(|p| p.url == url) {
        return at;
    }
    pictures.push(Picture {
        url: url.into(),
        alt,
    });
    pictures.len() - 1
}

/// The payment and the delivery in Shopify's words, `partially_refunded` as `partially refunded`.
fn status(words: [Option<&str>; 2], cancelled: bool) -> Option<String> {
    let words = words.into_iter().flatten();
    let words = cancelled.then_some("cancelled").into_iter().chain(words);
    let words: Vec<String> = words
        .map(|w| w.to_ascii_lowercase().replace('_', " "))
        .collect();
    filled(words.join(", "))
}

/// Somebody still waits for goods or for money.
fn unfinished([paid, delivered]: [Option<&str>; 2], cancelled: bool) -> bool {
    let is = |v: Option<&str>, words: &[&str]| {
        v.is_some_and(|v| words.iter().any(|w| v.eq_ignore_ascii_case(w)))
    };
    !cancelled
        && !is(paid, &["refunded", "voided"])
        && (!is(delivered, &["fulfilled", "restocked"])
            || is(paid, &["pending", "authorized", "partially_paid"]))
}

/// The `*.myshopify.com` name in what a merchant types: that name, or the address of their admin.
/// `None` for the shop's own domain, which does not say which Shopify shop it is.
pub fn shop_address(typed: &str) -> Option<String> {
    let typed = typed.trim().to_ascii_lowercase();
    let typed = typed.split_once("://").map_or(typed.as_str(), |(_, r)| r);
    let mut parts = typed.split(['/', '?', '#']);
    let host = parts.next()?;
    let name = match host {
        "admin.shopify.com" => parts.nth(1).filter(|_| typed.contains("/store/"))?,
        _ => host.strip_suffix(".myshopify.com")?,
    };
    let valid = (1..=63).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-');
    valid.then(|| format!("{name}.myshopify.com"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_shopify_name_of_a_shop() {
        for typed in [
            "juniper-kiln.myshopify.com",
            " https://Juniper-Kiln.myshopify.com/admin ",
            "https://admin.shopify.com/store/juniper-kiln/products?x=1",
        ] {
            let name = shop_address(typed);
            assert_eq!(name.as_deref(), Some("juniper-kiln.myshopify.com"));
        }
        for typed in [
            "",
            "juniper.example",
            "https://admin.shopify.com/",
            "https://admin.shopify.com/store/",
            "evil.example/.myshopify.com",
            "a.b.myshopify.com",
            "x@y.myshopify.com",
            ".myshopify.com",
        ] {
            assert_eq!(shop_address(typed), None, "{typed}");
        }
    }
}
