//! How a platform hands over its records: one part after another, in bounded batches, so that a
//! stopped worker goes on where it was.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::record::{At, Note, Record};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Shoptet,
    Shopify,
    Woocommerce,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shoptet => "shoptet",
            Self::Shopify => "shopify",
            Self::Woocommerce => "woocommerce",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Shoptet, Self::Shopify, Self::Woocommerce]
            .into_iter()
            .find(|p| p.as_str() == s)
    }
}

/// What a merchant can choose to move, in the order it is read and written.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Categories,
    Products,
    Customers,
    Marketing,
    Orders,
    Pages,
    Menus,
    Coupons,
    Reviews,
    Redirects,
}

impl Part {
    pub const ALL: [Self; 10] = [
        Self::Categories,
        Self::Products,
        Self::Customers,
        Self::Marketing,
        Self::Orders,
        Self::Pages,
        Self::Menus,
        Self::Coupons,
        Self::Reviews,
        Self::Redirects,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Categories => "categories",
            Self::Products => "products",
            Self::Customers => "customers",
            Self::Marketing => "marketing",
            Self::Orders => "orders",
            Self::Pages => "pages",
            Self::Menus => "menus",
            Self::Coupons => "coupons",
            Self::Reviews => "reviews",
            Self::Redirects => "redirects",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// Where a part goes on. The reader alone gives `after` a meaning: a page, a cursor, a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub part: Part,
    pub after: Option<String>,
}

/// At most 500 records. An entity is complete in one batch: variants, pages of variants and
/// rows of one order are joined before they are handed over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Batch {
    pub records: Vec<Record>,
    /// Entities that could not become a record.
    pub skipped: Vec<Note>,
    /// How many entities of the part there are, when the source says so.
    pub total: Option<u64>,
    /// `None` ends the part.
    pub next: Option<String>,
    /// The old shop asked to wait before `next`.
    pub wait_until: Option<At>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The key is wrong, expired or revoked.
    #[error("the old shop refused the key")]
    Credentials,
    /// The key works but may not read this; the missing right in the platform's words.
    #[error("the key may not read {0}")]
    Scope(String),
    /// The shop, its host or a firewall does not let us in.
    #[error("the old shop does not answer us: {0}")]
    Blocked(String),
    #[error("the old shop asks to wait")]
    RetryAt(At),
    /// The file or answer is not what the platform documents.
    #[error("{}: {}", .0.code, .0.at)]
    Invalid(Note),
    /// Nothing can be read before a person does something: the address, the key.
    #[error("{}: {}", .0.code, .0.at)]
    Stop(Note),
    #[error(transparent)]
    Other(#[from] platform::Error),
}

/// Errors of a part end that part, never silently: a failed page must not look like an empty shop.
pub trait Reader {
    /// The parts this way of reading can give. The page names the others as left behind.
    fn parts(&self) -> Vec<Part>;

    /// Whether an entity that does not come is gone there. A key may open only some of a part.
    fn sees_all(&self, _part: Part) -> bool {
        true
    }

    fn read(&self, cursor: &Cursor) -> impl Future<Output = Result<Batch, ReadError>> + Send;
}
