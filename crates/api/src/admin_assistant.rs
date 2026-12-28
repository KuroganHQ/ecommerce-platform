use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use commerce::assistant::{self, AssistantAccess};
use commerce::tenancy::Role;
use platform::Error;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_access, put_access))
}

/// Whether AI shopping assistants may use the shop, and the addresses they connect to.
#[utoipa::path(
    get,
    path = "/admin/v1/assistant-access",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = AssistantAccess))
)]
async fn get_access(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<AssistantAccess>, Error> {
    in_tx(&s, staff.tenant_id, async |tx| {
        assistant::access(tx, &s.public_urls).await
    })
    .await
    .map(Json)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AssistantAccessInput {
    pub enabled: bool,
}

/// Lets AI shopping assistants in or keeps them out. Owner or admin.
#[utoipa::path(
    put,
    path = "/admin/v1/assistant-access",
    tag = "storefront-admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = AssistantAccessInput,
    responses(
        (status = 200, body = AssistantAccess),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_access(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<AssistantAccess>, Error> {
    staff.require(Role::Admin)?;
    let input: AssistantAccessInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let saved = in_tx(&s, staff.tenant_id, async |tx| {
        assistant::set_enabled(tx, actor, input.enabled).await?;
        assistant::access(tx, &s.public_urls).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(Json(saved))
}
