use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use commerce::tenancy::Role;
use commerce::themes::{self, LookEditor, LookUsage, LookVersion, NewLook};
use platform::Error;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{IdParam, TenantHeader, in_tx, parse_json, path_id};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_look, publish_look))
        .routes(routes!(get_look_usage))
        .routes(routes!(list_look_versions))
        .routes(routes!(restore_look_version))
}

/// The live colours, fonts and corner radius, and the rules a new look must meet.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/look",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader),
    responses(
        (status = 200, body = LookEditor),
        (status = 409, description = "no_look", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_look(caller: Caller, State(s): State<AppState>) -> Result<Json<LookEditor>, Error> {
    Ok(Json(
        in_tx(&s, caller.tenant_id, themes::look_editor).await?,
    ))
}

#[derive(Serialize, ToSchema)]
pub struct LiveLookUsage {
    /// Absent when the files of the live theme cannot be read.
    pub usage: Option<LookUsage>,
}

/// Which values of the look the pages of the live theme use.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/look/usage",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = LiveLookUsage),
        (status = 409, description = "no_look", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_look_usage(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<LiveLookUsage>, Error> {
    let (artifact, look) = in_tx(&s, staff.tenant_id, themes::live_artifact_and_look).await?;
    let usage = match artifact {
        Some(artifact) => themes::look_usage(&s.storage, &artifact, &look)
            .await
            .inspect_err(|error| tracing::warn!(%error, artifact, "look usage is not known"))
            .ok(),
        None => None,
    };
    Ok(Json(LiveLookUsage { usage }))
}

/// Makes a look live without a theme build, then purges the shop's pages (Admin). A pair of
/// colours that is too hard to read is refused if one of the two changed.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/look",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewLook,
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "look_changed, theme_test_running, no_look", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_look, unreadable_look", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn publish_look(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let input: NewLook = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        themes::publish_look(tx, actor, &input).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct LookVersionList {
    pub items: Vec<LookVersion>,
}

/// The newest 50 looks. None is live while the live theme shows its own values.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/look/versions",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = LookVersionList))
)]
async fn list_look_versions(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<LookVersionList>, Error> {
    let items = in_tx(&s, staff.tenant_id, themes::look_versions).await?;
    Ok(Json(LookVersionList { items }))
}

/// Puts an earlier look live again, as a new version, then purges the shop's pages (Admin).
#[utoipa::path(
    post,
    path = "/admin/v1/themes/look/versions/{id}/restore",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "theme_test_running, no_look", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn restore_look_version(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        themes::restore_look(tx, actor, id).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(StatusCode::NO_CONTENT)
}
