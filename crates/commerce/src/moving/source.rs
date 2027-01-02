use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::http::SafeClient;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::html::OldShop;
use super::reader::{Batch, Cursor, Part, Platform, ReadError, Reader};
use super::tabular::{Column, MoveFile};
use super::{shopify, shoptet, woocommerce};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// A read-only key for the old shop's API.
    Connection,
    /// Files the old shop's admin gives out, or their permanent links.
    Files,
}

impl Way {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connection => "connection",
            Self::Files => "files",
        }
    }

    pub fn parse(s: &str) -> Self {
        if s == "connection" {
            Self::Connection
        } else {
            Self::Files
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FileKind {
    pub name: &'static str,
    pub part: Part,
    pub xml: bool,
    pub columns: &'static [Column],
}

#[derive(Debug, Clone)]
pub struct Defaults {
    pub locale: String,
    pub currency: String,
    pub now: DateTime<Utc>,
}

pub fn files(platform: Platform) -> &'static [FileKind] {
    match platform {
        Platform::Shoptet => shoptet::FILES,
        Platform::Woocommerce => woocommerce::FILES,
        Platform::Shopify => shopify::FILES,
    }
}

pub fn keys(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Woocommerce => woocommerce::KEYS,
        Platform::Shopify => shopify::KEYS,
        Platform::Shoptet => &[],
    }
}

pub fn optional_keys(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Woocommerce => woocommerce::OPTIONAL_KEYS,
        Platform::Shopify => shopify::OPTIONAL_KEYS,
        Platform::Shoptet => &[],
    }
}

pub fn answers(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Woocommerce | Platform::Shopify => &["prices_without_vat"],
        Platform::Shoptet => &[],
    }
}

/// Keys and answers that are no secrets. They stay with the old shop for its next run.
pub fn choices(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Shopify => &["shop", "client_id", "places", "prices_without_vat"],
        Platform::Woocommerce => &["prices_without_vat"],
        Platform::Shoptet => &[],
    }
}

/// The value of a key as it is stored; `None` when it cannot be one.
pub fn accept(platform: Platform, key: &str, value: &str) -> Option<String> {
    match platform {
        Platform::Shopify => shopify::accept(key, value),
        Platform::Shoptet | Platform::Woocommerce => Some(value.to_owned()),
    }
}

/// The code of a [`ReadError::Stop`] for an answer of the API.
pub fn reason(code: &str) -> &'static str {
    let known = shopify::REASONS.iter().find(|r| **r == code);
    known.copied().unwrap_or("shop_blocks_us")
}

/// What a key opens, before anything is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Connected {
    /// The old shop's name.
    pub name: String,
    /// Its own domain.
    pub address: String,
    /// What the key may not read, in the platform's words. `protected_customer_data`: names,
    /// e-mails, phones and addresses are held back.
    pub missing_rights: Vec<String>,
    /// Where the old shop keeps its stock, when it knows more than one place or names it.
    pub places: Vec<StockPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StockPlace {
    pub id: String,
    pub name: String,
    /// Its pieces count for the stock here.
    pub chosen: bool,
}

pub async fn connected(
    platform: Platform,
    fetch: SafeClient,
    shopify_url: &str,
    access: &BTreeMap<String, String>,
) -> Result<Connected, ReadError> {
    match platform {
        Platform::Shopify => shopify::connect(fetch, shopify_url, access)?.check().await,
        Platform::Shoptet | Platform::Woocommerce => {
            Err(ReadError::Blocked("unknown platform".into()))
        }
    }
}

pub fn ways(platform: Platform) -> Vec<Way> {
    let connection = (!keys(platform).is_empty()).then_some(Way::Connection);
    let files = (!files(platform).is_empty()).then_some(Way::Files);
    connection.into_iter().chain(files).collect()
}

pub struct Opening {
    pub storage: Storage,
    pub fetch: SafeClient,
    pub shopify_url: String,
    pub tenant: Uuid,
    pub id: Uuid,
    pub platform: Platform,
    pub way: Way,
    pub files: BTreeMap<String, MoveFile>,
    pub access: BTreeMap<String, String>,
    pub shop: OldShop,
    pub defaults: Defaults,
}

pub enum Source {
    Shoptet(shoptet::Files),
    WooCommerce(woocommerce::Connection),
    WooCommerceFiles(woocommerce::Files),
    Shopify(Box<shopify::Connection>),
    ShopifyFiles(shopify::Files),
}

pub fn open(o: Opening) -> Result<Source, ReadError> {
    match (o.platform, o.way) {
        (Platform::Shoptet, Way::Files) => Ok(Source::Shoptet(shoptet::Files {
            storage: o.storage,
            tenant: o.tenant,
            id: o.id,
            files: o.files,
            shop: o.shop,
            defaults: o.defaults,
        })),
        (Platform::Woocommerce, Way::Connection) => {
            Ok(Source::WooCommerce(woocommerce::Connection {
                fetch: o.fetch,
                shop: o.shop,
                access: o.access,
                defaults: o.defaults,
                public_pages_only: Default::default(),
            }))
        }
        (Platform::Woocommerce, Way::Files) => Ok(Source::WooCommerceFiles(woocommerce::Files {
            storage: o.storage,
            tenant: o.tenant,
            id: o.id,
            files: o.files,
            prices_without_vat: o.access.contains_key("prices_without_vat"),
            defaults: o.defaults,
        })),
        (Platform::Shopify, Way::Connection) => {
            let shop = shopify::connect(o.fetch, &o.shopify_url, &o.access)?;
            Ok(Source::Shopify(Box::new(shop)))
        }
        (Platform::Shopify, Way::Files) => Ok(Source::ShopifyFiles(shopify::Files {
            storage: o.storage,
            tenant: o.tenant,
            id: o.id,
            files: o.files,
            prices_without_vat: o.access.contains_key("prices_without_vat"),
            defaults: o.defaults,
        })),
        _ => Err(ReadError::Blocked("unknown platform".into())),
    }
}

impl Reader for Source {
    fn parts(&self) -> Vec<Part> {
        match self {
            Self::Shoptet(r) => r.parts(),
            Self::WooCommerce(r) => r.parts(),
            Self::WooCommerceFiles(r) => r.parts(),
            Self::Shopify(r) => r.parts(),
            Self::ShopifyFiles(r) => r.parts(),
        }
    }

    fn sees_all(&self, part: Part) -> bool {
        match self {
            Self::Shoptet(r) => r.sees_all(part),
            Self::WooCommerce(r) => r.sees_all(part),
            Self::WooCommerceFiles(r) => r.sees_all(part),
            Self::Shopify(r) => r.sees_all(part),
            Self::ShopifyFiles(r) => r.sees_all(part),
        }
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        match self {
            Self::Shoptet(r) => r.read(cursor).await,
            Self::WooCommerce(r) => r.read(cursor).await,
            Self::WooCommerceFiles(r) => r.read(cursor).await,
            Self::Shopify(r) => r.read(cursor).await,
            Self::ShopifyFiles(r) => r.read(cursor).await,
        }
    }
}
