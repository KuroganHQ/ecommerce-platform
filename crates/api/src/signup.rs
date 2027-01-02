//! Merchant self-signup (SHOP-45), on only with `SELF_SIGNUP=1`. `POST /signup` proves the email
//! with a sign-in link, answering alike for new and known addresses; a verified user without a
//! store then creates one with `POST /admin/v1/stores`.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::markets::{HOME_MARKETS, HomeMarket};
use commerce::plans::{PLANS, Plan, TRIAL_DAYS};
use commerce::staff;
use commerce::tenancy::{self, MovingFrom, NewTenant};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{parse_json, query_params};
use crate::auth::StaffUser;
use crate::storefront::customer::CLIENT_IP_HEADER;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(signup_status, signup))
        .routes(routes!(create_store))
        .routes(routes!(store_address))
}

#[derive(Serialize, ToSchema)]
pub struct SignupStatus {
    pub enabled: bool,
    /// A new shop lives at `<slug>.<shop_domain>`.
    pub shop_domain: String,
    /// Where a shop can start, and the currency and language it gets there.
    pub countries: Vec<HomeMarket>,
    /// How long a new shop is free.
    pub trial_days: i64,
    /// What it can pay for afterwards, smallest first; empty while nothing is sold here.
    pub plans: Vec<Plan>,
}

/// Whether self-signup is on, with the trial and the prices. `404` when it is off.
#[utoipa::path(
    get,
    path = "/signup",
    tag = "signup",
    responses(
        (status = 200, body = SignupStatus),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn signup_status(State(s): State<AppState>) -> Result<Json<SignupStatus>, Error> {
    s.self_signup.as_ref().ok_or(Error::NotFound)?;
    Ok(Json(SignupStatus {
        enabled: true,
        shop_domain: s.domains.shop_domain.clone(),
        countries: HOME_MARKETS.to_vec(),
        trial_days: TRIAL_DAYS,
        plans: s.billing.as_ref().map_or(Vec::new(), |_| PLANS.to_vec()),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct SignupRequest {
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct SignupAccepted {
    /// Always `true`: whether the address already had an account is not revealed.
    pub accepted: bool,
}

/// Mails a sign-in link to the address, creating the (unverified) user when new. The answer is
/// the same for every valid address. Rate-limited per client IP (`429 rate_limited`).
#[utoipa::path(
    post,
    path = "/signup",
    tag = "signup",
    request_body = SignupRequest,
    responses(
        (status = 202, body = SignupAccepted),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_email", body = platform::Problem, content_type = "application/problem+json"),
        (status = 429, description = "rate_limited", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn signup(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let limiter = s.self_signup.as_ref().ok_or(Error::NotFound)?;
    let ip = headers
        .get(CLIENT_IP_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-");
    if let Err(wait) = limiter.check("signup", ip) {
        return Ok(crate::rate_limit::rate_limited(wait));
    }
    let input: SignupRequest = parse_json(&body)?;
    let email = staff::normalize_email(&input.email)?;
    let auth = s.auth_service.as_ref().ok_or_else(|| {
        Error::Unavailable("self-signup needs the auth service (AUTH_INTERNAL_URL)".into())
    })?;
    let callback = s
        .admin_origin
        .to_str()
        .map_err(|_| Error::Internal("invalid admin origin".into()))?;
    auth.ensure_user(&email, &email).await?;
    auth.invite(&email, callback).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(SignupAccepted { accepted: true }),
    )
        .into_response())
}

#[derive(Deserialize, ToSchema)]
pub struct NewStore {
    pub name: String,
    /// The store's subdomain: 1-63 lowercase letters, digits or single inner hyphens.
    pub slug: String,
    /// The country of the business, one of `countries` in `GET /signup`. Its market, currency,
    /// price list and language are the ones the shop starts with.
    #[schema(example = "CZ")]
    pub country: String,
    /// The merchant already has a shop there; its first step is then to bring the products over.
    pub moving_from: Option<MovingFrom>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedStore {
    /// Send as `X-Tenant-Id` to act in the new store.
    pub tenant_id: Uuid,
    pub hostname: String,
}

/// Creates a store owned by the caller, like `api admin create-tenant`. One per user
/// (`409 store_limit_reached`); platform superadmins are not limited. `404` unless
/// `SELF_SIGNUP=1`.
#[utoipa::path(
    post,
    path = "/admin/v1/stores",
    tag = "signup",
    security(("staff_jwt" = [])),
    request_body = NewStore,
    responses(
        (status = 201, body = CreatedStore),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "store_limit_reached | already_exists", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_slug | reserved_slug | invalid_name | unsupported_country", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_store(
    user: StaffUser,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<(StatusCode, Json<CreatedStore>), Error> {
    s.self_signup.as_ref().ok_or(Error::NotFound)?;
    let input: NewStore = parse_json(&body)?;
    let home = HomeMarket::of(&input.country).ok_or_else(|| {
        Error::Validation {
            code: "unsupported_country",
            detail: "a shop cannot start in this country".into(),
        }
        .in_field("country")
    })?;
    let superadmin = crate::admin_platform::is_superadmin(&s.db, &user.user_id).await?;
    let created = tenancy::create_tenant(
        &s.db,
        &NewTenant {
            slug: input.slug.trim(),
            name: &input.name,
            owner_user_id: &user.user_id,
            owner_email: &user.email,
            signup_user_id: (!superadmin).then_some(user.user_id.as_str()),
            home,
            shop_domain: &s.domains.shop_domain,
            moving_from: input.moving_from,
            trial: true,
        },
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedStore {
            tenant_id: created.tenant_id,
            hostname: created.hostname,
        }),
    ))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct AddressQuery {
    /// The subdomain the shop would get.
    slug: String,
}

#[derive(Serialize, ToSchema)]
pub struct StoreAddress {
    pub free: bool,
}

/// Whether a new shop can take an address. Only for a signed-in user without a shop
/// (`409 store_limit_reached`), rate-limited per user (`429 rate_limited`). `404` unless
/// `SELF_SIGNUP=1`.
#[utoipa::path(
    get,
    path = "/admin/v1/stores/address",
    tag = "signup",
    security(("staff_jwt" = [])),
    params(AddressQuery),
    responses(
        (status = 200, body = StoreAddress),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "store_limit_reached", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_slug | reserved_slug", body = platform::Problem, content_type = "application/problem+json"),
        (status = 429, description = "rate_limited", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn store_address(
    user: StaffUser,
    State(s): State<AppState>,
    query: Result<Query<AddressQuery>, QueryRejection>,
) -> Result<Response, Error> {
    s.self_signup.as_ref().ok_or(Error::NotFound)?;
    if let Err(wait) = s.store_addresses.check(&user.user_id, "") {
        return Ok(crate::rate_limit::rate_limited(wait));
    }
    if !tenancy::memberships(&s.db, &user.user_id).await?.is_empty() {
        return Err(Error::Conflict {
            code: "store_limit_reached",
            detail: "you already have a store".into(),
        });
    }
    let q = query_params(query)?;
    let free = tenancy::address_is_free(&s.db, &q.slug, &s.domains.shop_domain).await?;
    Ok(Json(StoreAddress { free }).into_response())
}
