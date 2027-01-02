//! The store's plan (SHOP-45, SHOP-307). Everybody on the staff sees how the shop stands; paying
//! is for owners. Checkout and the portal are Stripe-hosted pages.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use commerce::billing::{self, BillingOverview, PlanChoice};
use commerce::plans::{self, PlanLimits, ShopState};
use commerce::tenancy::Role;
use platform::Error;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(shop_plan))
        .routes(routes!(overview))
        .routes(routes!(refresh))
        .routes(routes!(checkout))
        .routes(routes!(portal))
}

fn admin_origin(s: &AppState) -> Result<&str, Error> {
    s.admin_origin
        .to_str()
        .map_err(|_| Error::Internal("invalid admin origin".into()))
}

#[derive(Serialize, ToSchema)]
pub struct ShopPlan {
    pub shop: ShopState,
    /// Absent without limits.
    pub limits: Option<PlanLimits>,
}

/// How the store stands and what it may use, for everybody on the staff.
#[utoipa::path(
    get,
    path = "/admin/v1/plan",
    tag = "billing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = ShopPlan),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn shop_plan(staff: TenantStaff, State(s): State<AppState>) -> Result<Json<ShopPlan>, Error> {
    let shop = plans::state(&mut *s.db.acquire().await?, staff.tenant_id).await?;
    Ok(Json(ShopPlan {
        limits: shop.limits().copied(),
        shop,
    }))
}

/// The store's plan, its subscription, what it uses and the plans on offer.
#[utoipa::path(
    get,
    path = "/admin/v1/billing",
    tag = "billing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = BillingOverview),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn overview(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<BillingOverview>, Error> {
    staff.require(Role::Owner)?;
    Ok(Json(
        billing::overview(&s.db, s.billing.as_ref(), staff.tenant_id).await?,
    ))
}

/// Asks Stripe how the subscription stands, after a return from Checkout or the portal, and
/// answers like `GET /admin/v1/billing`.
#[utoipa::path(
    post,
    path = "/admin/v1/billing/refresh",
    tag = "billing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = BillingOverview),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn refresh(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<BillingOverview>, Error> {
    staff.require(Role::Owner)?;
    if let Some(billing) = &s.billing {
        billing::refresh(&s.db, billing, staff.tenant_id).await?;
    }
    Ok(Json(
        billing::overview(&s.db, s.billing.as_ref(), staff.tenant_id).await?,
    ))
}

#[derive(Serialize, ToSchema)]
pub struct StripeRedirect {
    /// The Stripe-hosted page to send the owner to.
    pub url: String,
}

/// A Stripe Checkout page subscribing the store to the plan (login at most 15 minutes old). During
/// the trial the first payment is taken when the trial ends.
#[utoipa::path(
    post,
    path = "/admin/v1/billing/checkout",
    tag = "billing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = PlanChoice,
    responses(
        (status = 200, body = StripeRedirect),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "subscription_exists | plan_not_needed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, description = "billing_not_configured | plans_not_synced", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn checkout(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<StripeRedirect>, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let choice: PlanChoice = parse_json(&body)?;
    let url = billing::checkout(
        &s.db,
        s.billing.as_ref(),
        staff.tenant_id,
        &staff.user.email,
        &choice,
        admin_origin(&s)?,
    )
    .await?;
    Ok(Json(StripeRedirect { url }))
}

/// The Stripe customer portal: card, invoices, plan changes and cancellation (login at most
/// 15 minutes old).
#[utoipa::path(
    post,
    path = "/admin/v1/billing/portal",
    tag = "billing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = StripeRedirect),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "no_billing_account", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, description = "billing_not_configured | plans_not_synced", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn portal(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<StripeRedirect>, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let url = billing::portal(
        &s.db,
        s.billing.as_ref(),
        staff.tenant_id,
        admin_origin(&s)?,
    )
    .await?;
    Ok(Json(StripeRedirect { url }))
}
