//! Stripe Connect (spec §10.4, A10, A11): direct charges on the tenant's connected account,
//! Stripe-hosted onboarding, webhook events and refunds.
//!
//! - Each attempt is one PaymentIntent created on the connected account (`Stripe-Account`)
//!   with the attempt id as idempotency key and `application_fee_amount = total ×
//!   application_fee_bps / 10000` when positive.
//! - Webhooks ([`receive`]): the `Stripe-Signature` is verified over the raw body, the event
//!   is stored in `platform.provider_events` (unique id: a redelivery is a no-op) and a job is
//!   enqueued, all before the 200. [`process_event`] then matches the event to the tenant's
//!   account, its livemode, the object stored on the attempt, currency and amount; only
//!   `payment_intent.succeeded` confirms, and nothing regresses a succeeded attempt.
//! - Local mode (no `STRIPE_SECRET_KEY`): API calls go to stripe-mock and the order page offers
//!   a simulator whose events are signed with the (test) webhook secret and fed to
//!   [`receive`], so the webhook path runs end to end.

mod account;
mod client;
mod connection;
mod events;
mod hosts;
mod simulator;

pub use account::{StripeAccount, account, refresh_account, start_onboarding};
pub use client::Stripe;
pub(super) use connection::{Connection, not_ready};
pub use events::receive;
pub(crate) use events::receive_for;
pub(super) use events::{apply, tenant_of};
pub use hosts::{ALL_HOSTS_JOB, HOSTS_JOB, hosts_job, job_for_event, register_hosts};
pub use simulator::{simulate_account, simulate_payment};

pub use super::events::{Processed, process_event};
