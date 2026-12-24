//! The shop's domains (`/admin/v1/domains`): staff see them, owners change them.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use commerce::domain_checks;
use commerce::tenancy::{self, Role, ShopDomain};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_domains, add_domain))
        .routes(routes!(remove_domain))
        .routes(routes!(check_domain))
        .routes(routes!(make_main_domain))
}

#[derive(Serialize, ToSchema)]
pub struct DomainList {
    pub items: Vec<ShopDomain>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DomainInput {
    pub market_id: Uuid,
    #[schema(example = "www.example.cz")]
    pub hostname: String,
}

fn hostname(path: Result<Path<String>, PathRejection>) -> Result<String, Error> {
    path.map(|Path(h)| h).map_err(|_| Error::NotFound)
}

async fn shown(s: &AppState, tx: &mut TenantTx, host: &str) -> Result<Json<ShopDomain>, Error> {
    let host = tenancy::normalize_host(host)?;
    tenancy::domains(tx, &s.domains)
        .await?
        .into_iter()
        .find(|d| d.hostname == host)
        .map(Json)
        .ok_or(Error::NotFound)
}

/// Every domain of the shop with its DNS records and state.
#[utoipa::path(
    get,
    path = "/admin/v1/domains",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = DomainList),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_domains(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<DomainList>, Error> {
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::domains(tx, &s.domains).await
    })
    .await?;
    Ok(Json(DomainList { items }))
}

/// Adds a domain to a market (owner; login at most 15 minutes old). It is checked by itself
/// until it works. `409 domain_unavailable` when
/// the name cannot be connected; `422 bare_domain` when
/// the platform has no addresses for a domain without `www`.
#[utoipa::path(
    post,
    path = "/admin/v1/domains",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = DomainInput,
    responses(
        (status = 201, body = ShopDomain),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn add_domain(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<(StatusCode, Json<ShopDomain>), Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let input: DomainInput = parse_json(&body)?;
    domain_checks::admit(&s.domains, &input.hostname)?;
    let actor = &staff.user.user_id;
    let domain = in_tx(&s, staff.tenant_id, async |tx| {
        let d =
            tenancy::add_market_domain(tx, actor, input.market_id, &input.hostname, false).await?;
        shown(&s, tx, &d.hostname).await
    })
    .await?;
    Ok((StatusCode::CREATED, domain))
}

/// Checks the domain now and keeps checking it for a while (owner). `429 checked_just_now`
/// within 30 seconds of the last check.
#[utoipa::path(
    post,
    path = "/admin/v1/domains/{hostname}/check",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("hostname" = String, Path)),
    responses(
        (status = 200, body = ShopDomain),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 429, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_domain(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<ShopDomain>, Error> {
    staff.require(Role::Owner)?;
    let host = hostname(path)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        domain_checks::check_now(tx, &host).await?;
        shown(&s, tx, &host).await
    })
    .await
}

/// Makes a working domain the main one of its market (owner; login at most 15 minutes old). The
/// market's other domains redirect to it. `409 domain_not_ready` before it works.
#[utoipa::path(
    post,
    path = "/admin/v1/domains/{hostname}/main",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("hostname" = String, Path)),
    responses(
        (status = 200, body = ShopDomain),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn make_main_domain(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<ShopDomain>, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let host = hostname(path)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::make_main_domain(tx, actor, &host).await?;
        shown(&s, tx, &host).await
    })
    .await
}

/// Removes a domain (owner; login at most 15 minutes old). `409 main_domain` while it is the
/// main one and another own domain works; `409 platform_domain` for the platform's address.
#[utoipa::path(
    delete,
    path = "/admin/v1/domains/{hostname}",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("hostname" = String, Path)),
    responses(
        (status = 204),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn remove_domain(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Owner)?;
    staff.require_fresh_auth()?;
    let host = hostname(path)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        tenancy::remove_domain(tx, actor, &host).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
