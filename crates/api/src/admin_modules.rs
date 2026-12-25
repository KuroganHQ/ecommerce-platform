use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use commerce::modules::{self, ModuleKind, ModuleState, accounts};
use commerce::payments::paypal::Left;
use commerce::tenancy::Role;
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::admin_fulfillment::carriers_of;
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_modules))
        .routes(routes!(put_module_account, disconnect_module))
        .routes(routes!(check_module))
        .routes(routes!(switch_module))
}

#[derive(Serialize, ToSchema)]
pub struct ModuleList {
    pub items: Vec<ModuleState>,
}

/// Values by field key, as the module's `fields` describe them.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleAccountInput {
    /// The `account_version` the person saw. `409 carrier_account_changed` when the module has
    /// another account by now, or none.
    #[serde(default)]
    pub account_version: Option<DateTime<Utc>>,
    pub settings: BTreeMap<String, String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleSwitch {
    pub enabled: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ModuleDisconnected {
    /// Our address may still be registered at the provider: it did not answer or refused the keys.
    pub address_left: bool,
}

fn module_for(
    staff: &TenantStaff,
    path: Result<Path<String>, PathRejection>,
) -> Result<ModuleKind, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let Path(key) = path.map_err(|_| Error::NotFound)?;
    ModuleKind::parse(&key).ok_or(Error::NotFound)
}

async fn state_of(
    s: &AppState,
    staff: &TenantStaff,
    kind: ModuleKind,
) -> Result<Json<ModuleState>, Error> {
    in_tx(s, staff.tenant_id, async |tx| {
        modules::one(tx, &s.checkout.payments, s.carriers.as_ref(), kind).await
    })
    .await
    .map(Json)
}

/// Every payment method and carrier, with the shop's state of each.
#[utoipa::path(
    get,
    path = "/admin/v1/modules",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = ModuleList))
)]
async fn list_modules(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<ModuleList>, Error> {
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        modules::list(tx, &s.checkout.payments, s.carriers.as_ref()).await
    })
    .await?;
    Ok(Json(ModuleList { items }))
}

/// Stores a module's account. Secrets are sealed and never returned; an empty one keeps the
/// stored value. Fields of one `group` go together: a group that is not sent stays as it is, and
/// one sent with its stored field emptied is removed. The new account has to be checked again.
#[utoipa::path(
    put,
    path = "/admin/v1/modules/{key}/account",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("key" = String, Path, description = "The `key` of a module with fields")),
    request_body = ModuleAccountInput,
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "carrier_account_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_carrier_account", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_module_account(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Result<Json<ModuleState>, Error> {
    let kind = module_for(&staff, path)?;
    let input: ModuleAccountInput = parse_json(&body)?;
    let c = carriers_of(&s)?;
    let actor = &staff.user.user_id;
    let left = in_tx(&s, staff.tenant_id, async |tx| {
        accounts::configure(tx, c, actor, kind, input.account_version, input.settings).await
    })
    .await?;
    forget(&s, left).await;
    state_of(&s, &staff, kind).await
}

/// Deletes a module's account and switches it off. `200` instead of `204` when the provider did
/// not take our address off its list.
#[utoipa::path(
    delete,
    path = "/admin/v1/modules/{key}/account",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("key" = String, Path, description = "The `key` of a module with fields")),
    responses(
        (status = 200, body = ModuleDisconnected),
        (status = 204),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn disconnect_module(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, Error> {
    let kind = module_for(&staff, path)?;
    let actor = &staff.user.user_id;
    let left = in_tx(&s, staff.tenant_id, async |tx| {
        let left = match &s.carriers {
            Some(c) => accounts::left_at_provider(tx, c, kind).await?,
            None => None,
        };
        accounts::remove(tx, actor, kind).await?;
        Ok(left)
    })
    .await?;
    if forget(&s, left).await {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(Json(ModuleDisconnected { address_left: true }).into_response())
}

async fn forget(s: &AppState, left: Option<Left>) -> bool {
    match (left, &s.checkout.payments.paypal) {
        (None, _) => true,
        (Some(left), Some(paypal)) => paypal.forget(&left).await,
        (Some(_), None) => false,
    }
}

/// Asks the carrier or payment provider whether it accepts the stored account and stores the
/// answer with its time.
#[utoipa::path(
    post,
    path = "/admin/v1/modules/{key}/check",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("key" = String, Path, description = "The `key` of a module with fields")),
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "carrier_not_configured, carrier_account_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_module(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<ModuleState>, Error> {
    let kind = module_for(&staff, path)?;
    let (c, payments) = (carriers_of(&s)?, &s.checkout.payments);
    accounts::check(&s.db, c, payments, staff.tenant_id, kind).await?;
    state_of(&s, &staff, kind).await
}

/// Switches a module on or off for new orders. On needs a passed check of the present account;
/// orders placed before keep their label and tracking either way.
#[utoipa::path(
    put,
    path = "/admin/v1/modules/{key}/enabled",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("key" = String, Path, description = "The `key` of a module with fields")),
    request_body = ModuleSwitch,
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "carrier_not_configured, carrier_not_checked", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn switch_module(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Result<Json<ModuleState>, Error> {
    let kind = module_for(&staff, path)?;
    let input: ModuleSwitch = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        accounts::set_enabled(tx, actor, kind, input.enabled).await
    })
    .await?;
    state_of(&s, &staff, kind).await
}
