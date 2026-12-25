//! Payment methods and carriers as modules: one list, and a carrier's account, connection check
//! and on/off switch. Staff see the list; changes need an admin with a fresh login (A9).

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use commerce::carriers::{self, CarrierKind};
use commerce::modules::{self, ModuleState};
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
        .routes(routes!(put_module_account))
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
    pub settings: BTreeMap<String, String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ModuleSwitch {
    pub enabled: bool,
}

fn carrier_for(
    staff: &TenantStaff,
    path: Result<Path<CarrierKind>, PathRejection>,
) -> Result<CarrierKind, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    path.map(|Path(carrier)| carrier)
        .map_err(|_| Error::NotFound)
}

async fn state_of(
    s: &AppState,
    staff: &TenantStaff,
    carrier: CarrierKind,
) -> Result<Json<ModuleState>, Error> {
    in_tx(s, staff.tenant_id, async |tx| {
        modules::carrier(tx, &s.checkout.payments, carrier).await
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
        modules::list(tx, &s.checkout.payments).await
    })
    .await?;
    Ok(Json(ModuleList { items }))
}

/// Stores a carrier's account. Secrets are sealed and never returned; an empty one keeps the
/// stored value. The new account has to be checked again.
#[utoipa::path(
    put,
    path = "/admin/v1/modules/{carrier}/account",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("carrier" = CarrierKind, Path)),
    request_body = ModuleAccountInput,
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_carrier_account", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_module_account(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<CarrierKind>, PathRejection>,
    body: Bytes,
) -> Result<Json<ModuleState>, Error> {
    let carrier = carrier_for(&staff, path)?;
    let input: ModuleAccountInput = parse_json(&body)?;
    let c = carriers_of(&s)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        carriers::configure(tx, c, actor, carrier, input.settings).await
    })
    .await?;
    state_of(&s, &staff, carrier).await
}

/// Asks the carrier whether it accepts the stored account and stores the answer with its time.
#[utoipa::path(
    post,
    path = "/admin/v1/modules/{carrier}/check",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("carrier" = CarrierKind, Path)),
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "carrier_not_configured, carrier_account_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_module(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<CarrierKind>, PathRejection>,
) -> Result<Json<ModuleState>, Error> {
    let carrier = carrier_for(&staff, path)?;
    carriers::check(&s.db, carriers_of(&s)?, staff.tenant_id, carrier).await?;
    state_of(&s, &staff, carrier).await
}

/// Switches a carrier on or off for new orders. On needs a passed check of the present account;
/// orders placed before keep their label and tracking either way.
#[utoipa::path(
    put,
    path = "/admin/v1/modules/{carrier}/enabled",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("carrier" = CarrierKind, Path)),
    request_body = ModuleSwitch,
    responses(
        (status = 200, body = ModuleState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "carrier_not_configured, carrier_not_checked", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn switch_module(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<CarrierKind>, PathRejection>,
    body: Bytes,
) -> Result<Json<ModuleState>, Error> {
    let carrier = carrier_for(&staff, path)?;
    let input: ModuleSwitch = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        carriers::set_enabled(tx, actor, carrier, input.enabled).await
    })
    .await?;
    state_of(&s, &staff, carrier).await
}
