//! The connection to Ecomail (newsletter contacts). Everybody on the team sees its state; only
//! administrators change it, with a login under 15 minutes old (A9).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use commerce::marketing::ecomail::{self, Ecomail, EcomailCheck, EcomailState, EcomailUpdate};
use commerce::tenancy::Role;
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_ecomail, update_ecomail, disconnect_ecomail))
        .routes(routes!(check_ecomail))
        .routes(routes!(ecomail_deleted_by_hand))
}

fn may_change(staff: &TenantStaff) -> Result<(), Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()
}

fn configured(s: &AppState) -> Result<&Ecomail, Error> {
    s.ecomail
        .as_ref()
        .ok_or_else(|| Error::Unavailable("SECRETS_KEY is not configured".into()))
}

async fn state_of(s: &AppState, staff: &TenantStaff) -> Result<Json<EcomailState>, Error> {
    let admin = staff.require(Role::Admin).is_ok();
    in_tx(s, staff.tenant_id, async |tx| {
        ecomail::state(tx, s.ecomail.as_ref(), admin).await
    })
    .await
    .map(Json)
}

/// The connection, when it last worked and what failed (never the key).
#[utoipa::path(
    get,
    path = "/admin/v1/ecomail",
    tag = "marketing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = EcomailState))
)]
async fn get_ecomail(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<EcomailState>, Error> {
    state_of(&s, &staff).await
}

/// Stores the API key, the list or the switch (absent fields are kept). Ecomail is asked about a
/// key and a list before they are stored; another key or list starts the exchange anew.
#[utoipa::path(
    patch,
    path = "/admin/v1/ecomail",
    tag = "marketing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = EcomailUpdate,
    responses(
        (status = 200, body = EcomailState),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "ecomail_not_connected, ecomail_list_not_chosen, ecomail_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_ecomail_key, ecomail_key_refused, unknown_ecomail_list", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_ecomail(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<EcomailState>, Error> {
    may_change(&staff)?;
    let input: EcomailUpdate = parse_json(&body)?;
    let actor = &staff.user.user_id;
    ecomail::update(&s.db, configured(&s)?, staff.tenant_id, actor, &input).await?;
    state_of(&s, &staff).await
}

/// Forgets the key and what was settled. Nobody's subscription changes, here or at Ecomail.
/// Deletions that still wait are left to the merchant (`by_hand`).
#[utoipa::path(
    delete,
    path = "/admin/v1/ecomail",
    tag = "marketing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 204),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn disconnect_ecomail(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<StatusCode, Error> {
    may_change(&staff)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        ecomail::remove(tx, &staff.user.user_id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Asks Ecomail whether it accepts the stored key and which lists the account has.
#[utoipa::path(
    post,
    path = "/admin/v1/ecomail/check",
    tag = "marketing",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = EcomailCheck),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "ecomail_not_connected", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_ecomail(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<EcomailCheck>, Error> {
    may_change(&staff)?;
    let checked = ecomail::check(&s.db, configured(&s)?, staff.tenant_id).await?;
    Ok(Json(checked))
}

/// Takes an erased person off `by_hand`: somebody deleted the contact at Ecomail.
#[utoipa::path(
    delete,
    path = "/admin/v1/ecomail/by-hand/{id}",
    tag = "marketing",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("id" = Uuid, Path)),
    responses(
        (status = 204),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn ecomail_deleted_by_hand(
    staff: TenantStaff,
    State(s): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, Error> {
    may_change(&staff)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        ecomail::deleted_by_hand(tx, &staff.user.user_id, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
