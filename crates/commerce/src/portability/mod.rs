//! Data portability (spec §10.8, A28, A29): CSV imports of customers, historical orders,
//! newsletter subscribers and products ([`imports`]), the product export ([`products`]), the
//! archive of imported orders ([`archived`]) and the full tenant export ([`export`]). GDPR
//! access/erasure lives in [`crate::privacy`].

pub mod archived;
pub mod export;
mod import_customers;
mod import_orders;
pub(crate) mod import_subscribers;
pub mod imports;
pub mod product_file;
pub mod products;
pub(crate) mod shopify;
pub mod table;
pub(crate) mod woocommerce;
