//! Reading a Shopify shop: over its Admin API with the merchant's own app ([`Connection`]), or
//! from the CSV files its admin exports ([`Files`]).

mod client;
mod connection;
mod files;

pub use client::{API_VERSION, Access, CUSTOMER_DATA};
pub use connection::{Connection, Found, SCOPES};
pub use files::{Files, Settings};

use super::decimal::Decimal;
use super::record::{Note, Picture};

fn note(code: &str, field: Option<&str>, at: impl Into<String>) -> Note {
    Note {
        code: code.into(),
        field: field.map(Into::into),
        at: at.into(),
    }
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
