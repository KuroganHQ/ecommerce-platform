use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::http::SafeClient;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::html::OldShop;
use super::reader::{Batch, Cursor, Part, Platform, ReadError, Reader};
use super::shoptet;
use super::tabular::{Column, MoveFile};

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
        Platform::Shopify | Platform::Woocommerce => &[],
    }
}

pub fn keys(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Shoptet | Platform::Shopify | Platform::Woocommerce => &[],
    }
}

/// Questions about the files with "yes" for an answer, kept like the links to them.
pub fn answers(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Woocommerce => &["prices_without_vat"],
        Platform::Shoptet | Platform::Shopify => &[],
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
        _ => Err(ReadError::Blocked("unknown platform".into())),
    }
}

impl Reader for Source {
    fn parts(&self) -> Vec<Part> {
        match self {
            Self::Shoptet(r) => r.parts(),
        }
    }

    async fn read(&self, cursor: &Cursor) -> Result<Batch, ReadError> {
        match self {
            Self::Shoptet(r) => r.read(cursor).await,
        }
    }
}
