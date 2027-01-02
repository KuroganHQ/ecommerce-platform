//! Business modules (spec §6). No HTTP routing here: this crate must run anywhere.
//! Modules are folders (or files) inside this crate, never separate crates.
//!
//! Tenant-scoped functions take `&mut platform::db::TenantTx`, so they cannot run outside a
//! tenant transaction (spec A8).

pub mod account_codes;
pub mod adtracking;
pub mod ai;
pub mod analytics;
pub mod api_keys;
pub mod apps;
pub mod assistant;
pub mod audit;
pub mod billing;
pub mod brand;
pub mod capability;
pub mod carriers;
pub mod cart;
pub mod catalog;
pub mod checkout;
pub mod checkout_access;
pub mod checkout_identity;
pub mod closing;
pub mod company;
pub mod components;
pub mod consent;
pub mod content;
pub mod customers;
pub mod dispatch;
pub mod documents;
pub mod domain_checks;
pub mod experiments;
pub mod feeds;
pub mod first_steps;
pub mod flows;
pub mod fulfillment;
pub mod heureka;
pub mod home;
pub mod id;
pub mod idempotency;
pub mod insights;
pub mod inventory;
pub mod invoicing;
mod label_run;
pub mod link_access;
pub mod list_export;
mod list_filter;
pub mod marketing;
pub mod markets;
pub mod media;
pub mod modules;
pub mod money;
pub mod moving;
pub mod notifications;
pub mod ops;
pub mod order_access;
pub mod order_again;
pub mod order_edits;
pub mod orders;
pub mod payments;
pub mod pickup_points;
pub mod plans;
pub mod portability;
pub mod pricing;
pub mod privacy;
pub mod promotions;
pub mod recommendations;
pub mod redirects;
pub mod refunds;
pub mod reviews;
pub mod saved_views;
pub mod search;
pub mod search_console;
pub mod shipping;
pub mod staff;
pub mod staff_mail;
pub mod storefront;
pub mod tax;
pub mod tenancy;
pub mod themes;
pub mod todo;
pub mod vies;
pub mod webhooks;
pub mod withdrawals;

/// Postgres `unique_violation` (23505).
fn unique_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|d| d.code().as_deref() == Some("23505"))
}

/// Tells a JSON field that was sent as `null` (`Some(None)`) from one that was left out.
pub(crate) fn sent<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(d).map(Some)
}
