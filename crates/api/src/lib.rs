//! HTTP API (spec §8): health, readiness, OpenAPI, Swagger UI (dev only), the Admin API
//! (`/admin/v1`, staff JWT), the Storefront API (`/storefront/v1`, storefront token via the
//! edge) and the Internal API (`/internal/v1`, service token).

pub mod admin;
pub mod admin_ad_tracking;
pub mod admin_ai;
pub mod admin_analytics;
pub mod admin_api_keys;
pub mod admin_apps;
pub mod admin_assistant;
pub mod admin_billing;
pub mod admin_brand;
pub mod admin_catalog;
pub mod admin_content;
pub mod admin_customer_sign_in;
pub mod admin_domains;
pub mod admin_ecomail;
pub mod admin_email;
pub mod admin_experiments;
pub mod admin_feeds;
pub mod admin_flows;
pub mod admin_fulfillment;
pub mod admin_heureka;
pub mod admin_home;
pub mod admin_insights;
pub mod admin_inventory;
pub mod admin_look;
pub mod admin_manual_orders;
pub mod admin_marketing;
pub mod admin_media;
pub mod admin_modules;
pub mod admin_moving;
pub mod admin_orders;
pub mod admin_page_sections;
pub mod admin_payments;
pub mod admin_platform;
pub mod admin_portability;
pub mod admin_pricing;
pub mod admin_promotions;
pub mod admin_recommendations;
pub mod admin_reviews;
pub mod admin_saved_views;
pub mod admin_search;
pub mod admin_search_console;
pub mod admin_staff;
pub mod admin_storefront;
pub mod admin_theme_github;
pub mod admin_themes;
pub mod admin_todo;
pub mod admin_webhooks;
pub mod auth;
pub mod auth_service;
pub mod cli;
pub use platform::edge;
pub mod google;
pub mod internal;
pub mod jwks;
pub mod rate_limit;
pub mod seed;
pub mod signup;
pub mod storefront;
pub mod storefront_search;
pub mod webhooks;

use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::body::{Bytes, HttpBody};
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state, map_request, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{BoxError, Json};
use platform::Error;
use platform::error::PROBLEM_CONTENT_TYPE;
use platform::health::{CheckStatus, Readiness};
use platform::storage::Storage;
use serde::Serialize;
use sqlx::PgPool;
use tower::ServiceBuilder;
use tower_http::cors::CorsLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::openapi::{OpenApi as OpenApiSpec, RefOr, Required};
use utoipa::{Modify, OpenApi, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use utoipa_swagger_ui::SwaggerUi;

/// Spec §8.1: request bodies are capped at 1 MB; large uploads go through presigned URLs.
pub const BODY_LIMIT_BYTES: usize = 1024 * 1024;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    /// The auth service's internal API (staff invitations); `None` when not configured.
    pub auth_service: Option<auth_service::AuthService>,
    pub http: reqwest::Client,
    /// Search-only key (A27): the API never writes to Meilisearch.
    pub meili: commerce::search::Meili,
    pub storage: Storage,
    pub staff_auth: Arc<auth::StaffAuth>,
    pub internal_token: auth::ServiceToken,
    /// The admin SPA origin, the only one CORS allows on `/admin/v1` (A9).
    pub admin_origin: HeaderValue,
    /// How public storefront URLs look (canonicals, sitemaps).
    pub public_urls: commerce::storefront::PublicUrls,
    pub edge: edge::EdgePurge,
    /// Payment gateways and the pickup-point widget (WP10).
    pub checkout: Arc<commerce::checkout::Settings>,
    /// AI helpers (WP22): Anthropic, the fake provider, or disabled.
    pub ai: commerce::ai::Ai,
    /// Webhook secrets + SSRF-safe client; `None` without `SECRETS_KEY` (webhooks answer 503).
    pub webhooks: Option<commerce::webhooks::Webhooks>,
    pub secrets: Option<platform::crypto::SecretBox>,
    /// Ad-platform forwarding (WP20); `None` without `SECRETS_KEY` (its admin routes answer 503).
    pub ads: Option<commerce::adtracking::AdTracking>,
    /// Newsletter contacts at Ecomail; `None` without `SECRETS_KEY` (its admin routes answer 503).
    pub ecomail: Option<commerce::marketing::ecomail::Ecomail>,
    /// Storefront API rate limits (§8.1).
    pub rate_limit: Arc<rate_limit::StorefrontLimiter>,
    /// Discount codes entered in the cart or checkout, on top of `rate_limit`.
    pub coupon_codes: Arc<rate_limit::StorefrontLimiter>,
    pub api_keys: Arc<rate_limit::StorefrontLimiter>,
    pub store_addresses: Arc<rate_limit::StorefrontLimiter>,
    /// The SES/SNS bounce endpoint; `None` (no `MAIL_EVENTS_SECRET`) = it answers 404.
    pub mail_events: Option<MailEvents>,
    /// WP23: preview tokens + per-tenant `ASTRO_KEY` (`THEME_SECRET`); `None` = theme builder
    /// features answer 503.
    pub themes: Option<commerce::themes::ThemeKeys>,
    /// WP23: the theme builder's service token (`THEME_BUILDER_TOKEN`, distinct from the
    /// edge's, A7); `None` = builder callbacks are refused.
    pub builder_token: Option<auth::ServiceToken>,
    pub theme_builder: Option<commerce::themes::ThemeBuilder>,
    /// Packeta/PPL (WP12); `None` in tools and tests without carrier endpoints.
    pub carriers: Option<commerce::carriers::Carriers>,
    pub vies: commerce::vies::Vies,
    pub experiments: Option<commerce::experiments::ExperimentKey>,
    pub fetch: platform::http::SafeClient,
    /// `SHOPIFY_ADMIN_URL`: where a shop that moves here from Shopify answers.
    pub shopify_url: String,
    pub same_origin_ready: bool,
    pub self_signup: Option<Arc<rate_limit::StorefrontLimiter>>,
    pub billing: Option<commerce::billing::Billing>,
    /// `None` without `SEARCH_CONSOLE_EMAIL`: the feature does not exist (404).
    pub search_console: Option<commerce::search_console::SearchConsole>,
    pub github: Option<commerce::themes::github::Github>,
    pub domains: platform::config::DomainConfig,
    /// Customers signing in with Google; `None` = nobody is offered it.
    pub google: Option<Arc<google::GoogleSignIn>>,
}

#[derive(Clone)]
pub struct MailEvents {
    /// Digest of `MAIL_EVENTS_SECRET`, the HTTP Basic password SNS sends.
    pub secret: auth::ServiceToken,
    /// SNS signature verification (`MAIL_EVENTS_TOPIC_ARNS`); `None` = unsigned, dev only.
    pub sns: Option<Arc<commerce::marketing::sns::SnsVerifier>>,
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Commerce Platform API", version = "0.1.0"),
    components(schemas(platform::Problem, commerce::carriers::CarrierKind)),
    modifiers(&SecuritySchemes),
    tags(
        (name = "staff", description = "Admin API: tenant staff management"),
        (name = "health", description = "Liveness and readiness"),
        (name = "admin", description = "Admin API: staff JWT from the auth service + X-Tenant-Id"),
        (name = "catalog", description = "Admin API: products, categories, parameters, tax categories"),
        (name = "media", description = "Admin API: image assets (presigned uploads, variants)"),
        (name = "pricing", description = "Admin API: tax profile, price lists, variant prices, price history"),
        (name = "promotions", description = "Admin API: sales and coupons"),
        (name = "recommendations", description = "Admin API: collections, recommendation settings, why-recommended explanations"),
        (name = "inventory", description = "Admin API: stock levels and movements"),
        (name = "search", description = "Admin API: search index status and rebuilds"),
        (name = "storefront-admin", description = "Admin API: redirects and the storefront token"),
        (name = "themes", description = "Admin API: theme revisions (fork, tokens, upload, reset), previews, publish and rollback"),
        (name = "feeds", description = "Admin API: feed imports (Heureka, Google) and export feeds"),
        (name = "content", description = "Admin API: pages, blog, menus, legal entity and templates, go-live checklist"),
        (name = "home", description = "Admin API: the home page hero (draft, preview, publish, versions)"),
        (name = "brand", description = "Admin API: the shop's name and logo"),
        (name = "checkout", description = "Admin API: shipping and payment methods, orders, customers"),
        (name = "ai", description = "Admin API: AI helpers (proposals, glossary, bulk edit by prompt, usage)"),
        (name = "payments", description = "Admin API: bank accounts and statements, payment exceptions, Stripe Connect, cash on delivery"),
        (name = "fulfillment", description = "Admin API: order management, labels and shipments, invoices and credit notes, refunds, withdrawals, carrier accounts"),
        (name = "analytics", description = "Admin API: the analytics dashboard"),
        (name = "todo", description = "Admin API: what waits for staff, counted for the admin's Home"),
        (name = "webhooks-admin", description = "Admin API: outbound webhook subscriptions and deliveries"),
        (name = "api-keys", description = "Admin API: the shop's API keys for its own programs"),
        (name = "apps", description = "Admin API: the app catalog, installing an app, and publishing one"),
        (name = "ad-tracking", description = "Admin API: ad-platform forwarders (Meta, GA4, Google Ads, Sklik) and their delivery log"),
        (name = "signup", description = "Merchant self-signup (SELF_SIGNUP): sign-in link, then the first store"),
        (name = "search-console", description = "Admin API: the shop's property in Google Search Console and its searches"),
        (name = "billing", description = "Admin API: the store's subscription (Stripe Checkout and customer portal)"),
        (name = "platform", description = "Admin API for platform superadmins: the job queue and the review of apps"),
        (name = "marketing", description = "Admin API: newsletter subscribers, segments, campaigns"),
        (name = "moving", description = "Admin API: moving a whole shop here from another platform"),
        (name = "portability", description = "Admin API: CSV imports, archived orders, data exports, GDPR access and erasure"),
        (name = "email", description = "Admin API: sent emails, suppressions, email texts"),
        (name = "reviews", description = "Admin API: review moderation (publish, reject, hide) and replies"),
        (name = "experiments", description = "Admin API: A/B experiments (create, start, stop, read the readout, promote)"),
        (name = "insights", description = "Admin API: ranked findings of the nightly detectors, with optional AI hypotheses"),
        (name = "webhooks", description = "Provider webhooks: payments (signed), email bounces/complaints"),
        (name = "storefront", description = "Storefront API: page models, search, cart, checkout handoff (storefront token, via the edge)"),
        (name = "internal", description = "Internal API for platform services (service token)")
    )
)]
struct ApiDoc;

struct SecuritySchemes;

impl Modify for SecuritySchemes {
    fn modify(&self, spec: &mut OpenApiSpec) {
        let components = spec.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "staff_jwt",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some(
                        "EdDSA JWT from the auth service (`GET /api/auth/token`), aud=admin-api",
                    ))
                    .build(),
            ),
        );
        components.add_security_scheme(
            "api_key",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some(
                        "An API key of the shop (`ecp_...`). It works on the operations that name a \
                         scope here; one of the named scopes is enough, and `write` includes `read`. \
                         The key decides the shop: `X-Tenant-Id` may be left out.",
                    ))
                    .build(),
            ),
        );
        components.add_security_scheme(
            "service_token",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
        components.add_security_scheme(
            "builder_token",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some(
                        "THEME_BUILDER_TOKEN + X-Tenant-Id (theme builder only)",
                    ))
                    .build(),
            ),
        );
    }
}

fn documented_routes() -> (Router<AppState>, OpenApiSpec) {
    let (router, mut spec) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(healthz))
        .routes(routes!(readyz))
        .merge(admin::routes())
        .merge(admin_domains::routes())
        .merge(admin_staff::routes())
        .merge(admin_catalog::routes())
        .merge(admin_media::routes())
        .merge(admin_pricing::routes())
        .merge(admin_promotions::routes())
        .merge(admin_recommendations::routes())
        .merge(admin_inventory::routes())
        .merge(admin_search::routes())
        .merge(admin_storefront::routes())
        .merge(admin_themes::routes())
        .merge(admin_theme_github::routes())
        .merge(admin_look::routes())
        .merge(admin_content::routes())
        .merge(admin_feeds::routes())
        .merge(admin_orders::routes())
        .merge(admin_manual_orders::routes())
        .merge(admin_ai::routes())
        .merge(admin_payments::routes())
        .merge(admin_fulfillment::routes())
        .merge(admin_modules::routes())
        .merge(admin_analytics::routes())
        .merge(admin_todo::routes())
        .merge(admin_saved_views::routes())
        .merge(admin_webhooks::routes())
        .merge(admin_api_keys::routes())
        .merge(admin_apps::routes())
        .merge(admin_ad_tracking::routes())
        .merge(admin_heureka::routes())
        .merge(admin_platform::routes())
        .merge(admin_marketing::routes())
        .merge(admin_ecomail::routes())
        .merge(admin_email::routes())
        .merge(admin_moving::routes())
        .merge(admin_portability::routes())
        .merge(admin_reviews::routes())
        .merge(admin_insights::routes())
        .merge(admin_experiments::routes())
        .merge(admin_home::routes())
        .merge(admin_page_sections::routes())
        .merge(admin_brand::routes())
        .merge(admin_assistant::routes())
        .merge(admin_customer_sign_in::routes())
        .merge(google::routes())
        .merge(admin_flows::routes())
        .merge(admin_billing::routes())
        .merge(admin_search_console::routes())
        .merge(signup::routes())
        .merge(storefront::routes())
        .merge(storefront_search::routes())
        .merge(internal::routes())
        .merge(webhooks::routes())
        .split_for_parts();
    leave_the_shop_to_the_key(&mut spec);
    (router, spec)
}

fn leave_the_shop_to_the_key(spec: &mut OpenApiSpec) {
    for (method, path) in auth::scopes_from_openapi(spec).into_keys() {
        let Some(item) = spec.paths.paths.get_mut(&path) else {
            continue;
        };
        let operation = match method.as_str() {
            "GET" => &mut item.get,
            "POST" => &mut item.post,
            "PUT" => &mut item.put,
            "PATCH" => &mut item.patch,
            _ => &mut item.delete,
        };
        let parameters = operation.iter_mut().filter_map(|o| o.parameters.as_mut());
        for parameter in parameters.flatten() {
            let RefOr::T(shop) = parameter else {
                continue;
            };
            if !shop.name.eq_ignore_ascii_case(auth::TENANT_HEADER) {
                continue;
            }
            shop.required = Required::False;
            shop.description = Some(
                "The shop to act in. Staff send it and must be a member. An API key does not \
                 need it: the key belongs to one shop."
                    .into(),
            );
        }
    }
}

/// The OpenAPI document, as served at `/openapi.json`.
pub fn openapi() -> OpenApiSpec {
    documented_routes().1
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Commerce Platform Storefront API",
        version = "0.1.0",
        description = "Theme-facing page models and cart (spec §8.2). Reached through the edge only."
    ),
    components(schemas(platform::Problem)),
    tags((name = "storefront", description = "Page models, cart, checkout handoff"))
)]
struct StorefrontDoc;

/// The storefront subset (`api openapi --storefront`), source of the SDK's generated types.
pub fn openapi_storefront() -> OpenApiSpec {
    OpenApiRouter::<AppState>::with_openapi(StorefrontDoc::openapi())
        .merge(storefront::routes())
        .merge(storefront_search::routes())
        .split_for_parts()
        .1
}

/// CORS for the admin SPA (A9): one exact origin, bearer tokens (no cookies to this API).
/// Applied to the whole router (a per-route layer would lose preflights to the 405 fallback);
/// nothing else is meant for browsers: storefront traffic goes through the edge (A4).
fn admin_cors(origin: HeaderValue) -> CorsLayer {
    CorsLayer::new()
        .allow_origin([origin])
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static(auth::TENANT_HEADER),
            HeaderName::from_static("idempotency-key"),
        ])
        .expose_headers([REQUEST_ID, admin::REPLAYED, header::CONTENT_DISPOSITION])
        .max_age(std::time::Duration::from_secs(600))
}

fn routes_built_once(docs: bool) -> Router<AppState> {
    static PLAIN: LazyLock<Router<AppState>> = LazyLock::new(|| build_routes(false));
    static WITH_DOCS: LazyLock<Router<AppState>> = LazyLock::new(|| build_routes(true));
    LazyLock::force(if docs { &WITH_DOCS } else { &PLAIN }).clone()
}

fn build_routes(docs: bool) -> Router<AppState> {
    let (router, spec) = documented_routes();
    let router = if docs {
        router.merge(SwaggerUi::new("/docs").url("/openapi.json", spec))
    } else {
        router.route(
            "/openapi.json",
            get(move || {
                let spec = spec.clone();
                async move { Json(spec) }
            }),
        )
    };

    router
        .fallback(|| async { Error::NotFound })
        .method_not_allowed_fallback(|| async { Error::MethodNotAllowed })
        .layer(
            ServiceBuilder::new()
                .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
                .layer(
                    TraceLayer::new_for_http()
                        .make_span_with(|req: &Request| {
                            let request_id = req
                                .headers()
                                .get(REQUEST_ID)
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or_default();
                            // Route templates never include order/withdrawal capabilities.
                            // Unmatched paths are attacker-controlled, so use a fixed label.
                            let route = req
                                .extensions()
                                .get::<MatchedPath>()
                                .map(MatchedPath::as_str)
                                .unwrap_or("<unmatched>");
                            tracing::info_span!(
                                "request",
                                method = %req.method(),
                                path = route,
                                request_id,
                            )
                        })
                        .on_response(DefaultOnResponse::new().level(Level::INFO)),
                )
                .layer(PropagateRequestIdLayer::new(REQUEST_ID))
                .layer(map_response(problem_for_body_limit))
                .layer(from_fn(limit_body)),
        )
}

/// The full application. `docs` mounts Swagger UI at `/docs` (dev only).
pub fn app(state: AppState, docs: bool) -> Router {
    routes_built_once(docs)
        .layer(
            ServiceBuilder::new()
                // Outermost, so invalid ids are gone before `SetRequestIdLayer` looks at them.
                .layer(map_request(drop_invalid_request_id))
                .layer(admin_cors(state.admin_origin.clone()))
                .layer(from_fn(record_latency))
                .layer(from_fn_with_state(state.clone(), rate_limit::storefront)),
        )
        .with_state(state)
}

/// `http_request_duration_seconds{method,route,status}` (route = the matched template, so
/// ids and tokens in paths never become labels).
async fn record_latency(req: Request, next: Next) -> Response {
    let started = std::time::Instant::now();
    // A fixed label set: extension methods must not mint new series.
    let method = match *req.method() {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        _ => "OTHER",
    };
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    let res = next.run(req).await;
    metrics::histogram!(
        "http_request_duration_seconds",
        "method" => method,
        "route" => route,
        "status" => res.status().as_u16().to_string(),
    )
    .record(started.elapsed().as_secs_f64());
    res
}

/// Client-supplied request ids are echoed and logged, so only short, plain ids are kept;
/// anything else is dropped and `SetRequestIdLayer` generates a fresh UUID.
async fn drop_invalid_request_id(mut req: Request) -> Request {
    let valid = req.headers().get(&REQUEST_ID).is_none_or(|v| {
        let b = v.as_bytes();
        !b.is_empty()
            && b.len() <= 64
            && b.iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
    });
    if !valid {
        req.headers_mut().remove(&REQUEST_ID);
    }
    req
}

/// Request body limits (§8.1): 1 MB, except the theme archive, code and reference picture
/// uploads (20 MB), the theme builder's artifact and screenshot uploads and GitHub's webhook,
/// whose handlers read the body with the same cap.
pub fn body_limit(path: &str) -> usize {
    let internal_theme = path.strip_prefix("/internal/v1/themes/revisions/");
    let admin_theme = path.strip_prefix("/admin/v1/themes/revisions/");
    if admin_theme
        .is_some_and(|p| p == "upload" || p.ends_with("/code") || p.ends_with("/code/check"))
    {
        commerce::themes::archive::MAX_UPLOAD_BYTES
    } else if path == "/admin/v1/themes/ai-pictures" {
        commerce::media::encode::MAX_BYTES as usize
    } else if internal_theme.is_some_and(|p| p.ends_with("/artifact")) {
        commerce::themes::MAX_ARTIFACT_BYTES + 8 * 1024 * 1024
    } else if internal_theme.is_some_and(|p| p.contains("/screenshots/")) {
        6 * 1024 * 1024
    } else if path == "/webhooks/github" {
        webhooks::GITHUB_BYTES
    } else {
        BODY_LIMIT_BYTES
    }
}

/// Applies [`body_limit`]: a larger declared length is refused at once; the body is wrapped so
/// a longer stream fails while it is read (413 either way).
async fn limit_body(req: Request, next: Next) -> Response {
    let limit = body_limit(req.uri().path());
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > limit as u64) {
        return Error::PayloadTooLarge.into_response();
    }
    next.run(req.map(|b| axum::body::Body::new(http_body_util::Limited::new(b, limit))))
        .await
}

/// `RequestBodyLimitLayer` and axum's body extractors answer 413 in plain text; render it as
/// problem+json like every other error.
async fn problem_for_body_limit<B>(res: Response<B>) -> Response
where
    B: HttpBody<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    let is_problem = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|ct| ct == PROBLEM_CONTENT_TYPE);
    if res.status() == StatusCode::PAYLOAD_TOO_LARGE && !is_problem {
        Error::PayloadTooLarge.into_response()
    } else {
        res.into_response()
    }
}

#[derive(Serialize, ToSchema)]
pub struct Health {
    pub status: CheckStatus,
}

/// Liveness: the process serves HTTP. Never touches dependencies.
#[utoipa::path(
    get,
    path = "/healthz",
    tag = "health",
    responses((status = 200, description = "Process is alive", body = Health))
)]
async fn healthz() -> Json<Health> {
    Json(Health {
        status: CheckStatus::Ok,
    })
}

/// Readiness: database and object storage are reachable. Meilisearch is reported; when only
/// it fails the status is `degraded` and the response still 200 (spec A27).
#[utoipa::path(
    get,
    path = "/readyz",
    tag = "health",
    responses(
        (status = 200, description = "Ready (`ok`, or `degraded` without search)", body = Readiness),
        (status = 503, description = "A core dependency is unreachable", body = Readiness)
    )
)]
async fn readyz(State(s): State<AppState>) -> (StatusCode, Json<Readiness>) {
    let report = platform::health::readiness(&s.db, &s.http, s.meili.url(), &s.storage).await;
    let status = if report.is_ready() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(report))
}
