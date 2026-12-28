use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use commerce::customers::google;
use commerce::tenancy::Role;
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_sign_in, put_sign_in))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CustomerSignIn {
    /// The platform has a Google client; without one the switch does nothing.
    pub google_available: bool,
    pub google_enabled: bool,
}

/// How customers may sign in to their accounts besides the e-mail link and a password.
#[utoipa::path(
    get,
    path = "/admin/v1/customer-sign-in",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = CustomerSignIn))
)]
async fn get_sign_in(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<CustomerSignIn>, Error> {
    let google_enabled = in_tx(&s, staff.tenant_id, google::enabled).await?;
    Ok(Json(CustomerSignIn {
        google_available: s.google.is_some(),
        google_enabled,
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CustomerSignInInput {
    pub google_enabled: bool,
}

/// Offers customers Google or stops offering it. Owner or admin.
#[utoipa::path(
    put,
    path = "/admin/v1/customer-sign-in",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = CustomerSignInInput,
    responses(
        (status = 200, body = CustomerSignIn),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_sign_in(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<CustomerSignIn>, Error> {
    staff.require(Role::Admin)?;
    let input: CustomerSignInInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        google::set_enabled(tx, actor, input.google_enabled).await
    })
    .await?;
    Ok(Json(CustomerSignIn {
        google_available: s.google.is_some(),
        google_enabled: input.google_enabled,
    }))
}
