//! Provider webhooks. Payments (spec §10.4, A10, A11): the fake gateway's (`PAYMENTS_FAKE=1`)
//! and Stripe Connect's. Both verify the signature over the raw body before parsing. Stripe
//! events are stored before the 200 and processed by a job (`payments.provider_event`).
//! Email (WP18): SES bounce/complaint notifications via SNS, HTTP Basic authenticated and, with
//! `MAIL_EVENTS_TOPIC_ARNS` set (required in production), SNS-signature verified
//! (`commerce::marketing::sns`).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::handler::Handler;
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{MethodRouter, get, post};
use base64::Engine;
use chrono::Utc;
use commerce::marketing::deliverability::{self, Applied};
use commerce::marketing::ecomail;
use commerce::marketing::sns::SnsEnvelope;
use commerce::payments::provider::ProviderKind;
use commerce::payments::{self, FakeEvent, paypal, payu, stripe, tatrapay};
use platform::Error;
use platform::db::tenant_tx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::parse_json;

pub const FAKE_SIGNATURE_HEADER: &str = "x-fake-signature";
pub const STRIPE_SIGNATURE_HEADER: &str = "stripe-signature";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(fake_webhook))
        .routes(routes!(stripe_webhook))
        .routes(routes!(stripe_billing_webhook))
        .route(
            GITHUB,
            post(github_webhook).layer(DefaultBodyLimit::max(GITHUB_BYTES)),
        )
        .routes(routes!(payu_webhook))
        .route(TATRAPAY_RETURN, get(back_from_tatrapay))
        .route(PAYPAL, hints(paypal_hint))
        .route(ECOMAIL, hints(ecomail_hint))
        .route(BESTERON, get(besteron_message))
        .route(BESTERON_RETURN, get(back_from_besteron))
        .route(GOPAY, get(gopay_message))
        .route(GOPAY_RETURN, get(back_from_gopay))
        .routes(routes!(ses_webhook))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Received {
    pub received: bool,
    /// `false` for a redelivery of an event already stored (a no-op).
    pub new: bool,
}

/// Stripe Connect webhook endpoint (A11). `Stripe-Signature` (HMAC-SHA256 over
/// `"<t>.<raw body>"` with the endpoint secret, 5 minutes tolerance) is verified before
/// anything else; the event is stored (deduplicated by id) and its processing enqueued before
/// the 200, so a crash afterwards loses nothing and a redelivery changes nothing. `404` when
/// Stripe is not configured.
#[utoipa::path(
    post,
    path = "/webhooks/stripe",
    tag = "webhooks",
    params(("Stripe-Signature" = String, Header)),
    request_body(content = String, content_type = "application/json", description = "A Stripe event"),
    responses(
        (status = 200, body = Received),
        (status = 401, description = "invalid_signature", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_event", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn stripe_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Received>, Error> {
    let stripe = s.checkout.payments.stripe.as_ref().ok_or(Error::NotFound)?;
    let signature = headers
        .get(STRIPE_SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or(Error::Unauthorized {
            code: "invalid_signature",
        })?;
    let new = stripe::receive(&s.db, stripe, signature, &body).await?;
    Ok(Json(Received {
        received: true,
        new,
    }))
}

/// Stripe billing webhook (SHOP-45): subscription events of the platform's own account, signed
/// with `STRIPE_BILLING_WEBHOOK_SECRET`. Stored like Connect events and processed by
/// `billing.stripe_event`. `404` when billing is not set up.
#[utoipa::path(
    post,
    path = "/webhooks/stripe/billing",
    tag = "webhooks",
    params(("Stripe-Signature" = String, Header)),
    request_body(content = String, content_type = "application/json", description = "A Stripe event"),
    responses(
        (status = 200, body = Received),
        (status = 401, description = "invalid_signature", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_event", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn stripe_billing_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Received>, Error> {
    let billing = s.billing.as_ref().ok_or(Error::NotFound)?;
    let signature = headers
        .get(STRIPE_SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or(Error::Unauthorized {
            code: "invalid_signature",
        })?;
    let new = commerce::billing::receive(&s.db, billing, signature, &body).await?;
    Ok(Json(Received {
        received: true,
        new,
    }))
}

const GITHUB: &str = "/webhooks/github";
/// GitHub sends no larger event: <https://docs.github.com/en/webhooks/webhook-events-and-payloads>
const GITHUB_BYTES: usize = 25 * 1024 * 1024;

/// What GitHub tells the platform's app. `X-Hub-Signature-256` is verified over the raw body
/// before anything is read from it. Only a push matters, and only as a hint to read the branch.
async fn github_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, Error> {
    let github = s.github.as_ref().ok_or(Error::NotFound)?;
    let header = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if !github.signed(&body, header("x-hub-signature-256")) {
        return Err(Error::Unauthorized {
            code: "invalid_signature",
        });
    }
    if header("x-github-event") == "push" {
        commerce::themes::github::pushed(&s.db, &body).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// PayU's messages about the orders of one shop in one currency (`PAYU_NOTIFY_URL`). The MD5
/// signature with the shop's second key is verified. A message about a stored payment of that shop
/// is stored before the 200, any other is dropped (`new` is false). Its processing asks PayU for
/// the order before anything is recorded. `404` without such an account.
#[utoipa::path(
    post,
    path = "/webhooks/payu/{tenant}/{currency}",
    tag = "webhooks",
    params(
        ("tenant" = Uuid, Path),
        ("currency" = String, Path),
        ("OpenPayu-Signature" = String, Header),
    ),
    request_body(content = String, content_type = "application/json", description = "A PayU notification"),
    responses(
        (status = 200, body = Received),
        (status = 401, description = "invalid_signature", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_event", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn payu_webhook(
    State(s): State<AppState>,
    path: Result<Path<(Uuid, String)>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Received>, Error> {
    let Path((tenant, currency)) = path.map_err(|_| Error::NotFound)?;
    let signature = headers.get("openpayu-signature");
    let signature = signature.and_then(|v| v.to_str().ok()).unwrap_or_default();
    let cfg = &s.checkout.payments;
    let new = payu::events::receive(&s.db, cfg, tenant, &currency, signature, &body).await?;
    Ok(Json(Received {
        received: true,
        new,
    }))
}

const TATRAPAY_RETURN: &str = "/webhooks/tatrapay/return";
const BESTERON: &str = "/webhooks/besteron";
const BESTERON_RETURN: &str = "/webhooks/besteron/return";
const GOPAY: &str = "/webhooks/gopay";
const GOPAY_RETURN: &str = "/webhooks/gopay/return";

#[derive(Deserialize)]
struct FromTheBank {
    #[serde(rename = "paymentId", default)]
    payment_id: String,
}

async fn back_from_tatrapay(
    State(s): State<AppState>,
    query: Result<Query<FromTheBank>, QueryRejection>,
) -> Result<Response, Error> {
    let payment = query.map(|Query(q)| q.payment_id).unwrap_or_default();
    back_to_the_shop(&s, ProviderKind::Tatrapay, &payment).await
}

async fn back_to_the_shop(
    s: &AppState,
    provider: ProviderKind,
    payment: &str,
) -> Result<Response, Error> {
    let shop = tatrapay::questions::came_back(&s.db, provider, payment).await?;
    let no_store = [(CACHE_CONTROL, "no-store")];
    Ok(match shop {
        Some(shop) => (no_store, Redirect::to(&shop)).into_response(),
        None => (no_store, Html(NOT_OURS)).into_response(),
    })
}

#[derive(Deserialize)]
struct FromBesteron {
    #[serde(rename = "transactionId", default)]
    transaction_id: String,
}

async fn back_from_besteron(
    State(s): State<AppState>,
    query: Result<Query<FromBesteron>, QueryRejection>,
) -> Result<Response, Error> {
    let payment = query.map(|Query(q)| q.transaction_id).unwrap_or_default();
    back_to_the_shop(&s, ProviderKind::Besteron, &payment).await
}

#[derive(Deserialize)]
struct FromGopay {
    #[serde(default)]
    id: String,
}

async fn back_from_gopay(
    State(s): State<AppState>,
    query: Result<Query<FromGopay>, QueryRejection>,
) -> Result<Response, Error> {
    let payment = query.map(|Query(q)| q.id).unwrap_or_default();
    back_to_the_shop(&s, ProviderKind::Gopay, &payment).await
}

async fn gopay_message(
    State(s): State<AppState>,
    query: Result<Query<FromGopay>, QueryRejection>,
) -> Result<StatusCode, Error> {
    let payment = query.map(|Query(q)| q.id).unwrap_or_default();
    tatrapay::questions::came_back(&s.db, ProviderKind::Gopay, &payment).await?;
    Ok(StatusCode::OK)
}

/// The message has no signature: it only makes us ask sooner, and its answer tells nothing.
async fn besteron_message(
    State(s): State<AppState>,
    query: Result<Query<FromBesteron>, QueryRejection>,
) -> Result<StatusCode, Error> {
    let payment = query.map(|Query(q)| q.transaction_id).unwrap_or_default();
    tatrapay::questions::came_back(&s.db, ProviderKind::Besteron, &payment).await?;
    Ok(StatusCode::OK)
}

const NOT_OURS: &str = "<!doctype html><html lang=\"sk\"><meta charset=\"utf-8\">\
    <meta name=\"viewport\" content=\"width=device-width\"><title>Platba</title>\
    <p>Stav objednávky nájdete v odkaze v e-maile z obchodu.</p>\
    <p lang=\"en\">You will find your order through the link in the e-mail from the shop.</p>";

const PAYPAL: &str = "/webhooks/paypal/{tenant}/{random}";
const ECOMAIL: &str = "/webhooks/ecomail/{tenant}/{secret}";
const HINT_BYTES: usize = 64 * 1024;

fn hints<H: Handler<T, AppState>, T: 'static>(hint: H) -> MethodRouter<AppState> {
    post(hint).layer(DefaultBodyLimit::max(HINT_BYTES))
}

async fn paypal_hint(
    State(s): State<AppState>,
    Path((tenant, random)): Path<(Uuid, String)>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    paypal::settle::hint(&s.db, tenant, &random, &body).await?;
    Ok(StatusCode::OK)
}

async fn ecomail_hint(
    State(s): State<AppState>,
    Path((tenant, secret)): Path<(Uuid, String)>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    ecomail::hint(&s.db, tenant, &secret, &body).await?;
    Ok(StatusCode::OK)
}

/// Verifies and applies a fake provider event. The tenant comes from the signed body; the
/// attempt must belong to it and match the amount and currency.
pub(crate) async fn fake_event(s: &AppState, signature: &str, raw: &[u8]) -> Result<(), Error> {
    let gateway = s.checkout.payments.fake.as_ref().ok_or(Error::NotFound)?;
    gateway.verify(signature, raw, Utc::now())?;
    let event: FakeEvent = parse_json(raw)?;
    let mut tx = tenant_tx(&s.db, event.tenant_id).await?;
    let attempt = payments::attempt(&mut tx, event.attempt_id).await?;
    if attempt.method != payments::MethodKind::Fake
        || attempt.amount_minor != event.amount_minor
        || attempt.currency != event.currency
    {
        return Err(Error::Validation {
            code: "event_mismatch",
            detail: "the event does not match the payment attempt".into(),
        });
    }
    payments::apply_outcome(&mut tx, attempt.id, event.outcome, "fake_gateway").await?;
    tx.commit().await?;
    Ok(())
}

/// Fake provider events (`PAYMENTS_FAKE=1` only, else `404`). Signed like outgoing webhooks
/// (§8.5): `X-Fake-Signature: t=<unix>,v1=<hex HMAC-SHA256(secret, "<t>.<raw body>")>`,
/// at most 5 minutes old. Repeated events are no-ops.
#[utoipa::path(
    post,
    path = "/webhooks/fake",
    tag = "webhooks",
    params(("X-Fake-Signature" = String, Header)),
    request_body = FakeEvent,
    responses(
        (status = 204, description = "Applied (or already applied)"),
        (status = 401, description = "invalid_signature", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "attempt_finished", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "event_mismatch", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn fake_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, Error> {
    let signature = headers
        .get(FAKE_SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or(Error::Unauthorized {
            code: "invalid_signature",
        })?;
    fake_event(&s, signature, &body).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MailEventReceived {
    /// A suppression was recorded (`false`: ignored, e.g. a transient bounce, or a
    /// subscription message for the operator).
    pub applied: bool,
}

/// The HTTP Basic password, compared as SHA-256 digests.
fn basic_password(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let encoded = v.strip_prefix("Basic ")?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let text = String::from_utf8(decoded).ok()?;
    Some(text.split_once(':')?.1.to_owned())
}

/// SES bounce and complaint notifications delivered by SNS (HTTPS subscription with HTTP Basic
/// credentials `ses:<MAIL_EVENTS_SECRET>` in the endpoint URL). With `MAIL_EVENTS_TOPIC_ARNS`
/// set, every message must come from an allowlisted topic, be fresh (one hour) and carry a valid
/// SNS signature (`SignatureVersion` 2). A permanent bounce suppresses the message's recipient
/// for every stream, a complaint for marketing; a notification already applied is not applied
/// again. Subscription messages are logged for the operator and never followed. `404` when not
/// configured.
#[utoipa::path(
    post,
    path = "/webhooks/ses",
    tag = "webhooks",
    request_body(content = String, content_type = "text/plain", description = "An SNS message (JSON) carrying an SES notification"),
    responses(
        (status = 200, body = MailEventReceived),
        (status = 401, description = "invalid_credentials or invalid_signature", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, description = "unknown_topic", body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_event or stale_event", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, description = "The SNS signing certificate could not be fetched; SNS retries", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn ses_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<MailEventReceived>, Error> {
    let mail = s.mail_events.as_ref().ok_or(Error::NotFound)?;
    let ok = basic_password(&headers)
        .is_some_and(|p| crate::auth::ServiceToken::new(&p).matches(&mail.secret));
    if !ok {
        return Err(Error::Unauthorized {
            code: "invalid_credentials",
        });
    }
    let envelope: SnsEnvelope = parse_json(&body)?;
    if let Some(verifier) = &mail.sns {
        verifier.verify(&envelope, Utc::now()).await?;
    }
    match envelope.kind.as_str() {
        "Notification" => {
            let applied = deliverability::apply_notification(&s.db, &envelope).await?;
            tracing::info!(sns = %envelope.message_id, ?applied, "email event");
            Ok(Json(MailEventReceived {
                applied: matches!(applied, Applied::Suppressed(n) if n > 0),
            }))
        }
        "SubscriptionConfirmation" | "UnsubscribeConfirmation" => {
            tracing::warn!(
                kind = %envelope.kind,
                topic = %envelope.topic_arn,
                "SNS subscription message: confirm it manually if the topic is ours"
            );
            Ok(Json(MailEventReceived { applied: false }))
        }
        _ => Err(Error::Validation {
            code: "invalid_event",
            detail: "unknown SNS message type".into(),
        }),
    }
}
