use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use commerce::heureka::{self, Account, AccountInput, Accounts, Country};
use commerce::tenancy::Role;
use platform::Error;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_heureka_accounts))
        .routes(routes!(update_heureka_account))
}

#[derive(IntoParams)]
#[into_params(parameter_in = Path)]
#[allow(dead_code)]
struct CountryParam {
    country: Country,
}

/// The review questionnaires of Heureka.cz and Heureka.sk (never the keys).
#[utoipa::path(
    get,
    path = "/admin/v1/heureka",
    tag = "heureka",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = Accounts),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_heureka_accounts(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<Accounts>, Error> {
    staff.require(Role::Admin)?;
    let accounts = in_tx(&s, staff.tenant_id, async |tx| heureka::list(tx).await).await?;
    Ok(Json(accounts))
}

/// Sets the key, the market and the switch of one Heureka. Needs a login under 15 minutes old.
#[utoipa::path(
    put,
    path = "/admin/v1/heureka/{country}",
    tag = "heureka",
    security(("staff_jwt" = [])),
    params(TenantHeader, CountryParam),
    request_body = AccountInput,
    responses(
        (status = 200, body = Account),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "heureka_market_taken", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_heureka_key | heureka_key_missing | unknown_market", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_heureka_account(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<Country>, PathRejection>,
    body: Bytes,
) -> Result<Json<Account>, Error> {
    staff.require(Role::Admin)?;
    let Path(country) = path.map_err(|_| Error::NotFound)?;
    let input: AccountInput = parse_json(&body)?;
    staff.require_fresh_auth()?;
    let secrets = s
        .secrets
        .as_ref()
        .ok_or_else(|| Error::Unavailable("SECRETS_KEY is not configured".into()))?;
    let account = in_tx(&s, staff.tenant_id, async |tx| {
        heureka::configure(tx, secrets, &staff.user.user_id, country, &input).await
    })
    .await?;
    Ok(Json(account))
}
