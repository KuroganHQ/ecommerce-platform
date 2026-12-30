use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use commerce::saved_views::{self, NewSavedView, SavedView, SavedViewList, SavedViewName};
use platform::Error;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, TenantHeader, create_idempotent, in_tx, parse_json, path_id,
    query_params,
};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_views, create_view))
        .routes(routes!(rename_view, delete_view))
}

#[derive(Serialize, ToSchema)]
pub struct SavedViews {
    pub items: Vec<SavedView>,
}

/// The views the caller saved for a list in this shop, oldest first. Nobody else sees them.
#[utoipa::path(
    get,
    path = "/admin/v1/saved-views",
    tag = "saved views",
    security(("staff_jwt" = [])),
    params(TenantHeader, SavedViewList),
    responses(
        (status = 200, body = SavedViews),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_views(
    staff: TenantStaff,
    State(s): State<AppState>,
    query: Result<Query<SavedViewList>, QueryRejection>,
) -> Result<Json<SavedViews>, Error> {
    let q = query_params(query)?;
    let user = &staff.user.user_id;
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        saved_views::list(tx, user, &q.list).await
    })
    .await?;
    Ok(Json(SavedViews { items }))
}

/// Saves filters as a view, at most 20 for a list. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/saved-views",
    tag = "saved views",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewSavedView,
    responses(
        (status = 201, body = SavedView),
        (status = 409, description = "view_name_taken, too_many_views, idempotency_conflict, idempotency_in_progress", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_view(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewSavedView = parse_json(&body)?;
    let user = &staff.user.user_id;
    create_idempotent(
        &s,
        staff.tenant_id,
        &headers,
        "saved_views.create",
        &(user, &input),
        async |tx| saved_views::create(tx, user, &input).await,
    )
    .await
}

#[utoipa::path(
    patch,
    path = "/admin/v1/saved-views/{id}",
    tag = "saved views",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = SavedViewName,
    responses(
        (status = 200, body = SavedView),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "view_name_taken", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn rename_view(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<SavedView>, Error> {
    let id = path_id(id)?;
    let input: SavedViewName = parse_json(&body)?;
    let user = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            saved_views::rename(tx, user, id, &input.name).await
        })
        .await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/admin/v1/saved-views/{id}",
    tag = "saved views",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_view(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let user = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        saved_views::delete(tx, user, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
